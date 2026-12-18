use crate::{
    MAX_FILE_OUTPUTS, PageRange, Request, err, invalid, io,
    stream_pdf::{PageEntry, StoredObj, StreamPdf},
    stream_xref::{check_obj_guards, read_at, scan_content_names},
};
use napi::Result;
use pdfcraft_cos::{Dict, ObjRef, Object, Stream, serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;

struct LimitedWriter<W> {
    inner: W,
    written: usize,
    limit: usize,
    exceeded: bool,
}

impl<W: Write> LimitedWriter<W> {
    fn new(inner: W, limit: usize) -> Self {
        Self {
            inner,
            written: 0,
            limit,
            exceeded: false,
        }
    }

    fn write_bytes(&mut self, data: &[u8]) -> Result<()> {
        if self.written.saturating_add(data.len()) > self.limit {
            self.exceeded = true;
            return Ok(());
        }
        self.inner.write_all(data).map_err(io)?;
        self.written += data.len();
        Ok(())
    }

    fn copy_from(&mut self, src: &mut File, offset: u64, length: u64) -> Result<()> {
        if self.written as u64 + length > self.limit as u64 {
            self.exceeded = true;
            return Ok(());
        }
        src.seek(SeekFrom::Start(offset)).map_err(io)?;
        let mut remaining = length;
        let mut buf = [0u8; 65536];
        while remaining > 0 {
            let chunk = (remaining as usize).min(buf.len());
            let n = src.read(&mut buf[..chunk]).map_err(io)?;
            if n == 0 {
                return Err(invalid("unexpected EOF copying stream"));
            }
            self.inner.write_all(&buf[..n]).map_err(io)?;
            self.written += n;
            remaining -= n as u64;
        }
        Ok(())
    }
}

fn collect_refs(obj: &Object, queue: &mut VecDeque<u32>, seen: &mut HashSet<u32>) {
    let mut stack = vec![obj];
    while let Some(cur) = stack.pop() {
        match cur {
            Object::Ref(r) => {
                if seen.insert(r.num) {
                    queue.push_back(r.num);
                }
            }
            Object::Array(items) => stack.extend(items.iter()),
            Object::Dict(d) => {
                for (k, v) in d.iter() {
                    if k.as_slice() != b"Parent" {
                        stack.push(v);
                    }
                }
            }
            _ => {}
        }
    }
}

fn rewrite_refs(obj: &Object, map: &HashMap<u32, u32>) -> Object {
    match obj {
        Object::Ref(r) => map
            .get(&r.num)
            .map(|&n| Object::Ref(ObjRef::new(n, 0)))
            .unwrap_or(Object::Null),
        Object::Array(items) => Object::Array(items.iter().map(|v| rewrite_refs(v, map)).collect()),
        Object::Dict(d) => {
            let mut out = Dict::new();
            for (k, v) in d.iter() {
                out.set(k.clone(), rewrite_refs(v, map));
            }
            Object::Dict(out)
        }
        other => other.clone(),
    }
}

fn prepare_page_dict(mut dict: Dict, entry: &PageEntry, map: &HashMap<u32, u32>) -> Object {
    dict.set(b"Parent".to_vec(), Object::Ref(ObjRef::new(2, 0)));
    if !dict.contains(b"MediaBox") {
        let mb = entry.media_box;
        dict.set(
            b"MediaBox".to_vec(),
            Object::Array(mb.iter().map(|&v| Object::Real(v)).collect()),
        );
    }
    if !dict.contains(b"CropBox")
        && let Some(cb) = entry.crop_box
    {
        dict.set(
            b"CropBox".to_vec(),
            Object::Array(cb.iter().map(|&v| Object::Real(v)).collect()),
        );
    }
    if !dict.contains(b"Rotate") && entry.rotate != 0 {
        dict.set(b"Rotate".to_vec(), Object::Int(entry.rotate));
    }
    if !dict.contains(b"Resources")
        && let Some(ref res) = entry.resources
    {
        dict.set(b"Resources".to_vec(), res.clone());
    }
    rewrite_refs(&Object::Dict(dict), map)
}

fn collect_page_used_names(pdf: &mut StreamPdf, page_num: u32) -> Result<Option<HashSet<Vec<u8>>>> {
    const MAX_SCAN: u64 = 8 * 1024 * 1024;
    let dict = pdf.read_dict(page_num)?;
    let Some(contents) = dict.get(b"Contents").cloned() else {
        return Ok(Some(HashSet::new()));
    };
    let refs: Vec<ObjRef> = match contents {
        Object::Ref(r) => match pdf.read_stored_gen(r.num, Some(r.generation))? {
            StoredObj::Value(Object::Array(arr)) => {
                arr.into_iter().filter_map(|o| o.as_ref()).collect()
            }
            StoredObj::Stream(_, _) => vec![r],
            _ => return Ok(None),
        },
        Object::Array(arr) => arr.into_iter().filter_map(|o| o.as_ref()).collect(),
        _ => return Ok(None),
    };
    let mut names = HashSet::new();
    for r in refs {
        let StoredObj::Stream(sdict, span) = pdf.read_stored_gen(r.num, Some(r.generation))? else {
            return Ok(None);
        };
        if span.length > MAX_SCAN {
            return Ok(None);
        }
        let raw = read_at(&mut pdf.file, span.offset, span.length as usize)?;
        let decoded = if sdict.contains(b"Filter") {
            match Stream::from_raw(sdict, raw).decoded_within(MAX_SCAN as usize) {
                Ok(d) => d,
                Err(_) => return Ok(None),
            }
        } else {
            raw
        };
        scan_content_names(&decoded, &mut names);
    }
    Ok(Some(names))
}

fn has_nested_xobject_user(pdf: &mut StreamPdf, res_dict: &Dict) -> Result<bool> {
    if res_dict.contains(b"Pattern") {
        return Ok(true);
    }
    if let Some(fonts_obj) = res_dict.get(b"Font")
        && let Object::Dict(fonts) = pdf.resolve(fonts_obj)?
    {
        for (_, fv) in fonts.iter() {
            if let Object::Dict(fd) = pdf.resolve(fv)?
                && fd.name(b"Subtype") == Some(b"Type3")
            {
                return Ok(true);
            }
        }
    }
    if let Some(xobjs_obj) = res_dict.get(b"XObject")
        && let Object::Dict(xobjs) = pdf.resolve(xobjs_obj)?
    {
        for (_, xv) in xobjs.iter() {
            if let Object::Dict(xd) = pdf.resolve(xv)?
                && xd.name(b"Subtype") == Some(b"Form")
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn prune_inherited_resources(
    pdf: &mut StreamPdf,
    page_num: u32,
    res_obj: &Object,
) -> Result<Object> {
    let resolved = pdf.resolve(res_obj)?;
    let Object::Dict(res_dict) = resolved else {
        return Ok(res_obj.clone());
    };
    if has_nested_xobject_user(pdf, &res_dict)? {
        return Ok(res_obj.clone());
    }
    let Some(used) = collect_page_used_names(pdf, page_num)? else {
        return Ok(res_obj.clone());
    };
    let mut pruned = Dict::new();
    for (k, v) in res_dict.iter() {
        // Only prune unused non-Form XObjects when no Type3 font / Pattern / Form can reference them.
        if k.as_slice() == b"XObject"
            && let Object::Dict(sub) = pdf.resolve(v)?
        {
            let mut filtered = Dict::new();
            for (rk, rv) in sub.iter() {
                if used.contains(rk) {
                    filtered.set(rk.clone(), rv.clone());
                }
            }
            if !filtered.is_empty() {
                pruned.set(k.clone(), Object::Dict(filtered));
            }
        } else {
            pruned.set(k.clone(), v.clone());
        }
    }
    Ok(Object::Dict(pruned))
}

fn collect_reachable(
    pdf: &mut StreamPdf,
    selected: &mut [PageEntry],
    oc_props: Option<&Object>,
) -> Result<(Vec<u32>, HashMap<u32, u32>)> {
    let mut order = Vec::new();
    let mut seen = HashSet::new();
    let mut queue = VecDeque::new();
    if let Some(oc) = oc_props {
        collect_refs(oc, &mut queue, &mut seen);
    }
    for p in selected.iter_mut() {
        if seen.insert(p.obj_ref.num) {
            queue.push_back(p.obj_ref.num);
        }
        let page_dict = pdf.read_dict(p.obj_ref.num)?;
        if !page_dict.contains(b"Resources")
            && let Some(ref res) = p.resources
        {
            let pruned = prune_inherited_resources(pdf, p.obj_ref.num, res)?;
            collect_refs(&pruned, &mut queue, &mut seen);
            p.resources = Some(pruned);
        }
    }
    while let Some(num) = queue.pop_front() {
        order.push(num);
        match pdf.read_stored(num)? {
            StoredObj::Value(v) => {
                check_obj_guards(&v)?;
                collect_refs(&v, &mut queue, &mut seen);
            }
            StoredObj::Stream(d, _) => {
                let obj = Object::Dict(d);
                check_obj_guards(&obj)?;
                collect_refs(&obj, &mut queue, &mut seen);
            }
        }
    }
    let mut map = HashMap::with_capacity(order.len());
    for (idx, &old_num) in order.iter().enumerate() {
        map.insert(old_num, 3 + idx as u32);
    }
    Ok((order, map))
}

fn write_objects(
    pdf: &mut StreamPdf,
    w: &mut LimitedWriter<BufWriter<File>>,
    order: &[u32],
    page_entries: &HashMap<u32, &PageEntry>,
    map: &HashMap<u32, u32>,
    offsets: &mut [usize],
) -> Result<()> {
    let mut scratch = Vec::new();
    for (idx, &old_num) in order.iter().enumerate() {
        if w.exceeded {
            break;
        }
        let new_num = 3 + idx;
        offsets[new_num] = w.written;
        w.write_bytes(format!("{new_num} 0 obj\n").as_bytes())?;
        match pdf.read_stored(old_num)? {
            StoredObj::Value(val) => {
                let rewritten =
                    if let (Some(pe), Object::Dict(d)) = (page_entries.get(&old_num), &val) {
                        prepare_page_dict(d.clone(), pe, map)
                    } else {
                        rewrite_refs(&val, map)
                    };
                scratch.clear();
                serialize(&rewritten, &mut scratch);
                w.write_bytes(&scratch)?;
                w.write_bytes(b"\nendobj\n")?;
            }
            StoredObj::Stream(mut dict, span) => {
                dict.set(b"Length".to_vec(), Object::Int(span.length as i64));
                let rewritten = rewrite_refs(&Object::Dict(dict), map);
                scratch.clear();
                serialize(&rewritten, &mut scratch);
                w.write_bytes(&scratch)?;
                w.write_bytes(b"\nstream\n")?;
                w.copy_from(&mut pdf.file, span.offset, span.length)?;
                w.write_bytes(b"\nendstream\nendobj\n")?;
            }
        }
    }
    Ok(())
}

fn write_range_to_file(
    pdf: &mut StreamPdf,
    start: u32,
    end: u32,
    out_path: &str,
    limit: usize,
) -> Result<Option<usize>> {
    let mut selected: Vec<PageEntry> = pdf.pages[start as usize - 1..end as usize].to_vec();
    let oc_props = pdf.read_dict(pdf.root.num)?.get(b"OCProperties").cloned();
    let (order, map) = collect_reachable(pdf, &mut selected, oc_props.as_ref())?;
    let page_entries: HashMap<u32, &PageEntry> =
        selected.iter().map(|p| (p.obj_ref.num, p)).collect();

    let file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(out_path)
        .map_err(io)?;
    let mut w = LimitedWriter::new(BufWriter::with_capacity(65536, file), limit);
    let mut offsets = vec![0usize; 3 + order.len()];

    w.write_bytes(
        format!(
            "%PDF-{}\n%\u{00e2}\u{00e3}\u{00cf}\u{00d3}\n",
            pdf.version()
        )
        .as_bytes(),
    )?;
    offsets[1] = w.written;
    if let Some(oc) = oc_props {
        let mut cat = Dict::new();
        cat.set(b"Type".to_vec(), Object::name("Catalog"));
        cat.set(b"Pages".to_vec(), Object::Ref(ObjRef::new(2, 0)));
        cat.set(b"OCProperties".to_vec(), rewrite_refs(&oc, &map));
        let mut cat_bytes = Vec::new();
        serialize(&Object::Dict(cat), &mut cat_bytes);
        w.write_bytes(b"1 0 obj\n")?;
        w.write_bytes(&cat_bytes)?;
        w.write_bytes(b"\nendobj\n")?;
    } else {
        w.write_bytes(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n")?;
    }

    let kids: Vec<String> = selected
        .iter()
        .map(|p| format!("{} 0 R", map[&p.obj_ref.num]))
        .collect();
    offsets[2] = w.written;
    w.write_bytes(
        format!(
            "2 0 obj\n<< /Type /Pages /Kids [{}] /Count {} >>\nendobj\n",
            kids.join(" "),
            selected.len()
        )
        .as_bytes(),
    )?;

    write_objects(pdf, &mut w, &order, &page_entries, &map, &mut offsets)?;

    let xref_off = w.written;
    w.write_bytes(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes())?;
    for &off in &offsets[1..] {
        w.write_bytes(format!("{off:010} 00000 n \n").as_bytes())?;
    }
    w.write_bytes(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n",
            offsets.len()
        )
        .as_bytes(),
    )?;

    if w.exceeded {
        drop(w);
        let _ = std::fs::remove_file(out_path);
        return Ok(None);
    }
    let file = w.inner.into_inner().map_err(|e| io(e.into_error()))?;
    file.sync_all().map_err(io)?;
    let check = StreamPdf::open(out_path, w.written)?;
    if check.page_count() != selected.len() {
        let _ = std::fs::remove_file(out_path);
        return Err(invalid("output page count mismatch"));
    }
    Ok(Some(w.written))
}

fn write_batch_bisect(
    r: &Request,
    pdf: &mut StreamPdf,
    start: u32,
    end: u32,
    manifest: &mut Vec<Value>,
    total: &mut usize,
) -> Result<()> {
    if manifest.len() >= r.outputs.len() {
        return Err(err(
            "OUTPUT_TOO_LARGE",
            "batch count exceeds configured output limit",
        ));
    }
    let max_batch = r.max_batch_bytes.unwrap_or(r.max_output_bytes);
    let remaining = r.max_output_bytes.saturating_sub(*total);
    let i = manifest.len();
    let out_path = r
        .outputs
        .get(i)
        .ok_or_else(|| err("INVALID_ARGUMENT", "missing output path"))?;

    if let Some(written) = write_range_to_file(pdf, start, end, out_path, max_batch)? {
        if written > remaining {
            let _ = std::fs::remove_file(out_path);
            return Err(err("OUTPUT_TOO_LARGE", "aggregate output exceeds limit"));
        }
        *total += written;
        manifest.push(json!({
            "index": i,
            "start": start,
            "end": end,
            "pageCount": end - start + 1,
            "bytes": written
        }));
        return Ok(());
    }
    if start == end {
        return Err(err("OUTPUT_TOO_LARGE", "single page exceeds maxBatchBytes"));
    }
    let mid = start + (end - start) / 2;
    write_batch_bisect(r, pdf, start, mid, manifest, total)?;
    write_batch_bisect(r, pdf, mid + 1, end, manifest, total)
}

pub(crate) fn run_batches(r: &Request, pdf: &mut StreamPdf) -> Result<String> {
    pdf.check_editable(r.page_content_only)?;
    if r.ranges.is_empty() || r.ranges.len() > MAX_FILE_OUTPUTS {
        return Err(err("PAGE_RANGE", "provide 1..1000 ranges"));
    }
    let cap = r.max_range_pages.unwrap_or(128);
    if cap == 0
        || cap > 128
        || r.max_batch_bytes
            .is_some_and(|b| b == 0 || b > r.max_output_bytes)
    {
        return Err(err("INVALID_ARGUMENT", "invalid batch limits"));
    }
    let n = pdf.page_count();
    let mut manifest = Vec::new();
    let mut total = 0usize;
    for rr in &r.ranges {
        validate_range(rr, n)?;
        let mut start = rr.start;
        while start <= rr.end {
            let end = (start + cap - 1).min(rr.end);
            write_batch_bisect(r, pdf, start, end, &mut manifest, &mut total)?;
            start = end + 1;
        }
    }
    Ok(Value::Array(manifest).to_string())
}

fn validate_range(rr: &PageRange, n: usize) -> Result<()> {
    if rr.start == 0 || rr.end < rr.start || rr.end as usize > n {
        return Err(err("PAGE_RANGE", "invalid inclusive page range"));
    }
    Ok(())
}
