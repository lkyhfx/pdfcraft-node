use crate::{
    MAX_PAGES, err, invalid, io,
    stream_xref::{
        XrefLoc, check_catalog_preserved, check_obj_guards, find_bytes, parse_objstm,
        parse_xref_section, read_at, rfind_bytes,
    },
};
use napi::Result;
use pdfcraft_cos::{Dict, Lexer, ObjRef, Object};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::File;

const MAX_REVISIONS: usize = 64;
const MAX_TREE_DEPTH: usize = 64;
const MAX_OBJSTM_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CACHED_OBJSTMS: usize = 2;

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
    entries: HashMap<u32, XrefLoc>,
    objstm_cache: Vec<(u32, Vec<Object>)>,
    pub pages: Vec<PageEntry>,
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

fn intersect_rect(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let (ax0, ax1) = (a[0].min(a[2]), a[0].max(a[2]));
    let (ay0, ay1) = (a[1].min(a[3]), a[1].max(a[3]));
    let (bx0, bx1) = (b[0].min(b[2]), b[0].max(b[2]));
    let (by0, by1) = (b[1].min(b[3]), b[1].max(b[3]));
    [ax0.max(bx0), ay0.max(by0), ax1.min(bx1), ay1.min(by1)]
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
            objstm_cache: Vec::new(),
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
        if let Some(rot_obj) = dict.get(b"Rotate").cloned()
            && let Object::Int(rot) = self.resolve(&rot_obj)?
        {
            inh.rotate = rot;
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
                let user_unit = match dict.get(b"UserUnit").cloned() {
                    Some(u) => self.resolve(&u)?.as_f64().unwrap_or(1.0),
                    None => 1.0,
                };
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

    fn read_in_use(&mut self, num: u32, offset: u64) -> Result<StoredObj> {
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

    pub(crate) fn read_stored(&mut self, num: u32) -> Result<StoredObj> {
        self.read_stored_gen(num, None)
    }

    pub(crate) fn read_stored_gen(
        &mut self,
        num: u32,
        expected_gen: Option<u16>,
    ) -> Result<StoredObj> {
        let loc = match self.entries.get(&num).copied() {
            Some(l) => l,
            None => return Ok(StoredObj::Value(Object::Null)),
        };
        match loc {
            XrefLoc::Free => Ok(StoredObj::Value(Object::Null)),
            XrefLoc::InUse(offset, generation) => {
                if expected_gen.is_some_and(|g| g != generation) {
                    return Ok(StoredObj::Value(Object::Null));
                }
                self.read_in_use(num, offset)
            }
            XrefLoc::Compressed(stm_num, idx) => {
                if expected_gen.is_some_and(|g| g != 0) {
                    return Ok(StoredObj::Value(Object::Null));
                }
                if let Some(pos) = self.objstm_cache.iter().position(|(k, _)| *k == stm_num) {
                    let entry = self.objstm_cache.remove(pos);
                    self.objstm_cache.push(entry);
                } else {
                    let (dict, span) = match self.read_stored(stm_num)? {
                        StoredObj::Stream(d, s) => (d, s),
                        _ => return Err(invalid("ObjStm is not a stream")),
                    };
                    if span.length > MAX_OBJSTM_BYTES {
                        return Err(invalid("ObjStm exceeds limit"));
                    }
                    let raw = read_at(&mut self.file, span.offset, span.length as usize)?;
                    let objs = parse_objstm(&dict, raw)?;
                    if self.objstm_cache.len() >= MAX_CACHED_OBJSTMS {
                        self.objstm_cache.remove(0);
                    }
                    self.objstm_cache.push((stm_num, objs));
                }
                let obj = self
                    .objstm_cache
                    .last()
                    .and_then(|(_, v)| v.get(idx))
                    .cloned()
                    .ok_or_else(|| invalid("ObjStm index out of bounds"))?;
                Ok(StoredObj::Value(obj))
            }
        }
    }

    pub(crate) fn read_dict(&mut self, num: u32) -> Result<Dict> {
        match self.read_stored(num)? {
            StoredObj::Value(Object::Dict(d)) | StoredObj::Stream(d, _) => Ok(d),
            _ => Err(invalid(format!("object {num} is not a dictionary"))),
        }
    }

    pub(crate) fn resolve(&mut self, obj: &Object) -> Result<Object> {
        if let Some(r) = obj.as_ref() {
            match self.read_stored_gen(r.num, Some(r.generation))? {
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
                let b = p
                    .crop_box
                    .map(|c| intersect_rect(p.media_box, c))
                    .unwrap_or(p.media_box);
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

    pub(crate) fn check_editable(&mut self, page_content_only: bool) -> Result<()> {
        let catalog = self.read_dict(self.root.num)?;
        check_obj_guards(&Object::Dict(catalog.clone()))?;
        if let Some(oc) = catalog.get(b"OCProperties") {
            validate_oc_properties(self, oc)?;
        }
        check_catalog_preserved(&catalog, page_content_only)
    }
}

fn validate_ocg_ref_list(pdf: &mut StreamPdf, obj: &Object) -> Result<()> {
    let Object::Array(items) = pdf.resolve(obj)? else {
        return Err(err("UNSUPPORTED", "unsupported OCProperties list"));
    };
    for item in items {
        let Some(r) = item.as_ref() else {
            return Err(err("UNSUPPORTED", "OCG entry must be an indirect ref"));
        };
        let d = pdf.read_dict(r.num)?;
        let ok = d
            .iter()
            .all(|(k, _)| matches!(k.as_slice(), b"Type" | b"Name"));
        if d.name(b"Type") != Some(b"OCG") || !ok {
            return Err(err("UNSUPPORTED", "unsupported OCG dictionary"));
        }
    }
    Ok(())
}

fn validate_oc_default(pdf: &mut StreamPdf, obj: &Object) -> Result<()> {
    let Object::Dict(d) = pdf.resolve(obj)? else {
        return Err(err("UNSUPPORTED", "OCProperties /D must be a dictionary"));
    };
    for (k, v) in d.iter() {
        match k.as_slice() {
            b"Name" | b"Creator" | b"Order" => {}
            b"BaseState"
                if matches!(
                    pdf.resolve(v)?.as_name(),
                    Some(b"ON" | b"OFF" | b"Unchanged")
                ) => {}
            b"ON" | b"OFF" => validate_ocg_ref_list(pdf, v)?,
            b"ListMode" if pdf.resolve(v)?.as_name() == Some(b"AllPages") => {}
            _ => return Err(err("UNSUPPORTED", "unsupported OCProperties /D entry")),
        }
    }
    Ok(())
}

fn validate_oc_properties(pdf: &mut StreamPdf, obj: &Object) -> Result<()> {
    let Object::Dict(oc) = pdf.resolve(obj)? else {
        return Err(err("UNSUPPORTED", "OCProperties must be a dictionary"));
    };
    for (k, v) in oc.iter() {
        match k.as_slice() {
            b"OCGs" => validate_ocg_ref_list(pdf, v)?,
            b"D" => validate_oc_default(pdf, v)?,
            b"Configs" if matches!(pdf.resolve(v)?, Object::Array(a) if a.is_empty()) => {}
            _ => return Err(err("UNSUPPORTED", "unsupported OCProperties entry")),
        }
    }
    if !oc.contains(b"OCGs") || !oc.contains(b"D") {
        return Err(err("UNSUPPORTED", "OCProperties requires /OCGs and /D"));
    }
    Ok(())
}
