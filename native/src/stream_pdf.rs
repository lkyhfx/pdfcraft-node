use crate::{MAX_PAGES, err, invalid, io};
use napi::Result;
use pdfcraft_cos::{Dict, Lexer, ObjRef, Object};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

const MAX_REVISIONS: usize = 64;
const MAX_TREE_DEPTH: usize = 64;

#[derive(Clone, Copy)]
pub(crate) struct StreamSpan {
    pub offset: u64,
    pub length: u64,
}

pub(crate) enum StoredObj {
    Value(Object),
    Stream(Dict, StreamSpan),
}

#[derive(Clone)]
pub(crate) struct PageEntry {
    pub obj_ref: ObjRef,
    pub media_box: [f64; 4],
    pub crop_box: Option<[f64; 4]>,
    pub rotate: i64,
    pub user_unit: f64,
    pub resources: Option<Object>,
}

#[derive(Clone, Default)]
struct Inherited {
    media_box: Option<[f64; 4]>,
    crop_box: Option<[f64; 4]>,
    rotate: i64,
    resources: Option<Object>,
}

pub(crate) struct StreamPdf {
    pub file: File,
    pub file_len: u64,
    version: String,
    pub root: ObjRef,
    entries: HashMap<u32, u64>,
    pub pages: Vec<PageEntry>,
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn rfind_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

fn read_at(file: &mut File, offset: u64, len: usize) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset)).map_err(io)?;
    let mut buf = vec![0u8; len];
    let n = file.read(&mut buf).map_err(io)?;
    buf.truncate(n);
    Ok(buf)
}

fn parse_header_version(file: &mut File) -> Result<String> {
    let head = read_at(file, 0, 1024)?;
    let pos = find_bytes(&head, b"%PDF-").ok_or_else(|| invalid("PDF requires repair"))?;
    let end = (pos + 8).min(head.len());
    Ok(String::from_utf8_lossy(&head[pos + 5..end])
        .trim()
        .to_string())
}

fn parse_startxref(file: &mut File, file_len: u64) -> Result<u64> {
    let start = file_len.saturating_sub(4096);
    let tail = read_at(file, start, (file_len - start) as usize)?;
    let pos = rfind_bytes(&tail, b"startxref").ok_or_else(|| invalid("missing startxref"))?;
    let rest = String::from_utf8_lossy(&tail[pos + 9..]);
    let token = rest
        .split_whitespace()
        .next()
        .ok_or_else(|| invalid("missing startxref offset"))?;
    token
        .parse::<u64>()
        .map_err(|_| invalid("invalid startxref offset"))
}

fn parse_xref_section(
    file: &mut File,
    file_len: u64,
    offset: u64,
    entries: &mut HashMap<u32, u64>,
) -> Result<Dict> {
    if offset >= file_len {
        return Err(invalid("xref offset out of bounds"));
    }
    let mut buf = Vec::new();
    let mut cur = offset;
    let first_chunk = read_at(file, cur, 65536)?;
    if first_chunk.is_empty() {
        return Err(invalid("unexpected EOF in xref"));
    }
    let trimmed = first_chunk
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|i| &first_chunk[i..])
        .unwrap_or(&[]);
    if !trimmed.starts_with(b"xref") {
        return Err(err("UNSUPPORTED", "xref stream requires full loader"));
    }
    buf.extend_from_slice(&first_chunk);
    cur += first_chunk.len() as u64;
    let trailer_pos = loop {
        if let Some(p) = find_bytes(&buf, b"trailer") {
            let extra = read_at(file, cur, 4096)?;
            buf.extend_from_slice(&extra);
            break p;
        }
        let chunk = read_at(file, cur, 65536)?;
        if chunk.is_empty() {
            return Err(invalid("unexpected EOF in xref"));
        }
        buf.extend_from_slice(&chunk);
        cur += chunk.len() as u64;
        if buf.len() > 32 * 1024 * 1024 {
            return Err(invalid("xref table exceeds limit"));
        }
    };
    let text = std::str::from_utf8(&buf[..trailer_pos]).map_err(invalid)?;
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next().ok_or_else(|| invalid("empty xref"))?;
    if !first.starts_with("xref") {
        return Err(err("UNSUPPORTED", "xref stream requires full loader"));
    }
    while let Some(line) = lines.next() {
        let mut parts = line.split_whitespace();
        let start_num: u32 = parts
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| invalid("invalid xref subsection"))?;
        let count: u32 = parts
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| invalid("invalid xref count"))?;
        for i in 0..count {
            let row = lines.next().ok_or_else(|| invalid("truncated xref"))?;
            let mut cols = row.split_whitespace();
            let off: u64 = cols
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| invalid("invalid xref entry"))?;
            let _gen = cols.next();
            if cols.next() == Some("n") {
                entries.entry(start_num + i).or_insert(off);
            }
        }
    }
    let mut lex = Lexer::new(&buf, trailer_pos + 7);
    match lex.object().map_err(invalid)? {
        Object::Dict(d) => Ok(d),
        _ => Err(invalid("trailer is not a dictionary")),
    }
}

fn parse_rect(obj: &Object) -> Option<[f64; 4]> {
    let arr = obj.as_array()?;
    if arr.len() != 4 {
        return None;
    }
    Some([
        arr[0].as_f64()?,
        arr[1].as_f64()?,
        arr[2].as_f64()?,
        arr[3].as_f64()?,
    ])
}

impl StreamPdf {
    pub(crate) fn open(path: &str, max_input_bytes: usize) -> Result<Self> {
        let mut file = File::open(path).map_err(io)?;
        let meta = file.metadata().map_err(io)?;
        if !meta.is_file() {
            return Err(err("IO", "input must be a regular file"));
        }
        let file_len = meta.len();
        if file_len > max_input_bytes as u64 {
            return Err(err("INPUT_TOO_LARGE", "input exceeds limit"));
        }
        let version = parse_header_version(&mut file)?;
        let mut xref_off = parse_startxref(&mut file, file_len)?;
        let mut entries = HashMap::new();
        let mut seen = HashSet::new();
        let mut root = None;
        for _ in 0..MAX_REVISIONS {
            if !seen.insert(xref_off) {
                return Err(invalid("cyclic xref Prev"));
            }
            let trailer = parse_xref_section(&mut file, file_len, xref_off, &mut entries)?;
            if trailer.contains(b"Encrypt") {
                return Err(err("PASSWORD_REQUIRED", "encrypted PDF is unsupported"));
            }
            if root.is_none() {
                root = trailer.get(b"Root").and_then(Object::as_ref);
            }
            match trailer.get(b"Prev") {
                Some(Object::Int(prev)) if *prev >= 0 => xref_off = *prev as u64,
                _ => break,
            }
        }
        let root = root.ok_or_else(|| invalid("missing Root in trailer"))?;
        let mut pdf = Self {
            file,
            file_len,
            version,
            root,
            entries,
            pages: Vec::new(),
        };
        pdf.init_catalog_and_pages()?;
        Ok(pdf)
    }

    fn init_catalog_and_pages(&mut self) -> Result<()> {
        let catalog = self.read_dict(self.root.num)?;
        if let Some(val) = catalog.get(b"Version").cloned() {
            let resolved = self.resolve(&val)?;
            let name = resolved
                .as_name()
                .ok_or_else(|| invalid("invalid catalog version"))?;
            self.version = self
                .version
                .clone()
                .max(String::from_utf8_lossy(name).into_owned());
        }
        if !matches!(
            self.version.as_str(),
            "1.0" | "1.1" | "1.2" | "1.3" | "1.4" | "1.5" | "1.6" | "1.7" | "2.0"
        ) {
            return Err(err("UNSUPPORTED", "unsupported PDF version"));
        }
        let pages_ref = catalog
            .get(b"Pages")
            .and_then(Object::as_ref)
            .ok_or_else(|| invalid("missing Pages in catalog"))?;
        let mut visited = HashSet::new();
        self.walk_pages(pages_ref, Inherited::default(), 0, &mut visited)?;
        if self.pages.is_empty() || self.pages.len() > MAX_PAGES {
            return Err(err("PAGE_RANGE", "page count must be 1..10000"));
        }
        Ok(())
    }

    fn walk_pages(
        &mut self,
        node_ref: ObjRef,
        mut inh: Inherited,
        depth: usize,
        visited: &mut HashSet<u32>,
    ) -> Result<()> {
        if depth > MAX_TREE_DEPTH || !visited.insert(node_ref.num) {
            return Err(invalid("invalid page tree"));
        }
        let dict = self.read_dict(node_ref.num)?;
        if let Some(mb) = dict.get(b"MediaBox").cloned()
            && let Some(r) = parse_rect(&self.resolve(&mb)?)
        {
            inh.media_box = Some(r);
        }
        if let Some(cb) = dict.get(b"CropBox").cloned()
            && let Some(r) = parse_rect(&self.resolve(&cb)?)
        {
            inh.crop_box = Some(r);
        }
        if let Some(Object::Int(rot)) = dict.get(b"Rotate") {
            inh.rotate = *rot;
        }
        if let Some(res) = dict.get(b"Resources").cloned() {
            inh.resources = Some(res);
        }
        match dict.name(b"Type") {
            Some(b"Pages") => {
                let kids = dict
                    .get(b"Kids")
                    .cloned()
                    .ok_or_else(|| invalid("missing Kids"))?;
                let kids_arr = match self.resolve(&kids)? {
                    Object::Array(a) => a,
                    _ => return Err(invalid("Kids is not an array")),
                };
                for kid in kids_arr {
                    let kr = kid.as_ref().ok_or_else(|| invalid("invalid Kid ref"))?;
                    self.walk_pages(kr, inh.clone(), depth + 1, visited)?;
                    if self.pages.len() > MAX_PAGES {
                        return Err(err("PAGE_RANGE", "page count must be 1..10000"));
                    }
                }
            }
            Some(b"Page") => {
                let media_box = inh
                    .media_box
                    .ok_or_else(|| invalid("page missing MediaBox"))?;
                let user_unit = dict
                    .get(b"UserUnit")
                    .and_then(Object::as_f64)
                    .unwrap_or(1.0);
                self.pages.push(PageEntry {
                    obj_ref: node_ref,
                    media_box,
                    crop_box: inh.crop_box,
                    rotate: inh.rotate.rem_euclid(360),
                    user_unit,
                    resources: inh.resources,
                });
            }
            _ => return Err(invalid("unexpected page tree node")),
        }
        Ok(())
    }

    pub(crate) fn read_stored(&mut self, num: u32) -> Result<StoredObj> {
        let offset = *self
            .entries
            .get(&num)
            .ok_or_else(|| invalid(format!("missing object {num}")))?;
        let mut size = 65536usize;
        let (obj, stream_pos) = loop {
            let buf = read_at(&mut self.file, offset, size)?;
            let mut lex = Lexer::new(&buf, 0);
            let parsed = (|| -> std::result::Result<(Object, Option<usize>), ()> {
                let _n = lex.object().map_err(|_| ())?;
                let _g = lex.object().map_err(|_| ())?;
                if !lex.eat_keyword(b"obj") {
                    return Err(());
                }
                let val = lex.object().map_err(|_| ())?;
                if lex.eat_keyword(b"stream") {
                    let mut p = lex.pos;
                    while p < buf.len() && buf[p] == b' ' {
                        p += 1;
                    }
                    if p < buf.len() && buf[p] == b'\r' {
                        p += 1;
                    }
                    if p < buf.len() && buf[p] == b'\n' {
                        p += 1;
                    }
                    Ok((val, Some(p)))
                } else if lex.eat_keyword(b"endobj") {
                    Ok((val, None))
                } else {
                    Err(())
                }
            })();
            match parsed {
                Ok(res) => break res,
                Err(()) if size < 4 * 1024 * 1024 && (offset + size as u64) < self.file_len => {
                    size *= 2;
                }
                Err(()) => return Err(invalid(format!("failed to parse object {num}"))),
            }
        };
        if let Some(rel) = stream_pos {
            let dict = match obj {
                Object::Dict(d) => d,
                _ => return Err(invalid("stream without dictionary")),
            };
            let len_obj = dict
                .get(b"Length")
                .cloned()
                .ok_or_else(|| invalid("stream missing Length"))?;
            let length = match self.resolve(&len_obj)? {
                Object::Int(n) => n,
                _ => return Err(invalid("invalid stream Length")),
            };
            if length < 0 || offset + rel as u64 + length as u64 > self.file_len {
                return Err(invalid("stream Length out of bounds"));
            }
            return Ok(StoredObj::Stream(
                dict,
                StreamSpan {
                    offset: offset + rel as u64,
                    length: length as u64,
                },
            ));
        }
        Ok(StoredObj::Value(obj))
    }

    pub(crate) fn read_dict(&mut self, num: u32) -> Result<Dict> {
        match self.read_stored(num)? {
            StoredObj::Value(Object::Dict(d)) | StoredObj::Stream(d, _) => Ok(d),
            _ => Err(invalid(format!("object {num} is not a dictionary"))),
        }
    }

    pub(crate) fn resolve(&mut self, obj: &Object) -> Result<Object> {
        if let Some(r) = obj.as_ref() {
            match self.read_stored(r.num)? {
                StoredObj::Value(v) => Ok(v),
                StoredObj::Stream(d, _) => Ok(Object::Dict(d)),
            }
        } else {
            Ok(obj.clone())
        }
    }

    pub(crate) fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub(crate) fn version(&self) -> &str {
        &self.version
    }

    pub(crate) fn page_geometry(&self) -> Result<Vec<Value>> {
        self.pages
            .iter()
            .map(|p| {
                let b = p.crop_box.unwrap_or(p.media_box);
                let mut w = (b[2] - b[0]).abs() * p.user_unit;
                let mut h = (b[3] - b[1]).abs() * p.user_unit;
                if p.rotate == 90 || p.rotate == 270 {
                    std::mem::swap(&mut w, &mut h);
                }
                if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
                    return Err(invalid("invalid page dimensions"));
                }
                let orientation = if w > h { "landscape" } else { "portrait" };
                Ok(json!({ "width": w, "height": h, "rotation": p.rotate, "orientation": orientation }))
            })
            .collect()
    }

    pub(crate) fn check_editable(&mut self, strict_metadata: bool) -> Result<()> {
        let catalog = self.read_dict(self.root.num)?;
        check_obj_guards(&Object::Dict(catalog.clone()))?;
        if catalog.contains(b"StructTreeRoot") || catalog.contains(b"Threads") {
            return Err(err(
                "UNSUPPORTED",
                "page edits cannot preserve structure trees or article threads",
            ));
        }
        if let Some(acro) = catalog.get(b"AcroForm").cloned() {
            let resolved = self.resolve(&acro)?;
            check_obj_guards(&resolved)?;
        }
        if strict_metadata {
            if catalog.contains(b"AF") {
                return Err(err(
                    "UNSUPPORTED",
                    "file page extraction cannot preserve document-level attachments",
                ));
            }
            if let Some(names) = catalog.get(b"Names").cloned()
                && let Object::Dict(nd) = self.resolve(&names)?
                && nd.contains(b"EmbeddedFiles")
            {
                return Err(err(
                    "UNSUPPORTED",
                    "file page extraction cannot preserve document-level attachments",
                ));
            }
        }
        Ok(())
    }
}

pub(crate) fn check_obj_guards(root: &Object) -> Result<()> {
    let mut pending = vec![(root, 0usize)];
    while let Some((o, depth)) = pending.pop() {
        if depth > 128 {
            return Err(invalid("object nesting exceeds limit"));
        }
        if let Some(d) = o.as_dict() {
            if d.name(b"Type") == Some(b"Sig")
                || d.contains(b"ByteRange")
                || d.name(b"FT") == Some(b"Sig")
            {
                return Err(err(
                    "UNSUPPORTED",
                    "signed PDFs and signature fields cannot be rewritten",
                ));
            }
            if d.contains(b"XFA") {
                return Err(err("UNSUPPORTED", "XFA cannot be safely rewritten"));
            }
            pending.extend(d.iter().map(|(_, v)| (v, depth + 1)));
        } else if let Object::Array(items) = o {
            pending.extend(items.iter().map(|v| (v, depth + 1)));
        }
    }
    Ok(())
}
