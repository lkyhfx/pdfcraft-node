use crate::{err, invalid, io};
use napi::Result;
use pdfcraft_cos::{Dict, Lexer, Object, Stream};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

const MAX_META_DECODE: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub(crate) enum XrefLoc {
    Free,
    InUse(u64, u16),
    Compressed(u32, usize),
}

pub(crate) fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub(crate) fn rfind_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

pub(crate) fn read_at(file: &mut File, offset: u64, len: usize) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset)).map_err(io)?;
    let mut buf = vec![0u8; len];
    let n = file.read(&mut buf).map_err(io)?;
    buf.truncate(n);
    Ok(buf)
}

fn read_be_uint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b))
}

fn parse_xref_stream_entries(
    dict: &Dict,
    decoded: &[u8],
    entries: &mut HashMap<u32, XrefLoc>,
) -> Result<()> {
    let w_arr = dict
        .get(b"W")
        .and_then(Object::as_array)
        .ok_or_else(|| invalid("xref stream missing /W"))?;
    if w_arr.len() != 3 {
        return Err(invalid("xref stream /W must have 3 entries"));
    }
    let w: Vec<usize> = w_arr
        .iter()
        .map(|v| match v {
            Object::Int(n) if *n >= 0 && *n <= 8 => Ok(*n as usize),
            _ => Err(invalid("invalid /W width")),
        })
        .collect::<Result<_>>()?;
    let row_len = w[0] + w[1] + w[2];
    if row_len == 0 {
        return Err(invalid("zero-width xref stream"));
    }
    let size = match dict.get(b"Size") {
        Some(Object::Int(n)) if *n > 0 => *n as u32,
        _ => return Err(invalid("xref stream missing /Size")),
    };
    let index: Vec<u32> = match dict.get(b"Index").and_then(Object::as_array) {
        Some(arr) if arr.len() >= 2 && arr.len().is_multiple_of(2) => arr
            .iter()
            .map(|v| match v {
                Object::Int(n) if *n >= 0 => Ok(*n as u32),
                _ => Err(invalid("invalid /Index entry")),
            })
            .collect::<Result<_>>()?,
        None => vec![0, size],
        _ => return Err(invalid("invalid xref stream /Index")),
    };
    let mut pos = 0usize;
    for &[start, count] in index.as_chunks::<2>().0 {
        for i in 0..count {
            if pos + row_len > decoded.len() {
                return Err(invalid("truncated xref stream"));
            }
            let f1 = if w[0] == 0 {
                1
            } else {
                read_be_uint(&decoded[pos..pos + w[0]])
            };
            let f2 = read_be_uint(&decoded[pos + w[0]..pos + w[0] + w[1]]);
            let f3 = read_be_uint(&decoded[pos + w[0] + w[1]..pos + row_len]);
            pos += row_len;
            match f1 {
                0 => {
                    entries.entry(start + i).or_insert(XrefLoc::Free);
                }
                1 => {
                    entries
                        .entry(start + i)
                        .or_insert(XrefLoc::InUse(f2, f3 as u16));
                }
                2 => {
                    entries
                        .entry(start + i)
                        .or_insert(XrefLoc::Compressed(f2 as u32, f3 as usize));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

pub(crate) fn parse_xref_stream(
    file: &mut File,
    file_len: u64,
    offset: u64,
    entries: &mut HashMap<u32, XrefLoc>,
) -> Result<Dict> {
    if offset >= file_len {
        return Err(invalid("xref stream offset out of bounds"));
    }
    let head = read_at(file, offset, 65536)?;
    let mut lex = Lexer::new(&head, 0);
    let _n = lex.object().map_err(invalid)?;
    let _g = lex.object().map_err(invalid)?;
    if !lex.eat_keyword(b"obj") {
        return Err(invalid("expected xref stream object"));
    }
    let dict = match lex.object().map_err(invalid)? {
        Object::Dict(d) => d,
        _ => return Err(invalid("xref stream is not a dictionary")),
    };
    if dict.name(b"Type") != Some(b"XRef") {
        return Err(invalid("expected /Type /XRef"));
    }
    if !lex.eat_keyword(b"stream") {
        return Err(invalid("xref stream missing stream keyword"));
    }
    let mut p = lex.pos;
    while p < head.len() && head[p] == b' ' {
        p += 1;
    }
    if p < head.len() && head[p] == b'\r' {
        p += 1;
    }
    if p < head.len() && head[p] == b'\n' {
        p += 1;
    }
    let length = match dict.get(b"Length") {
        Some(Object::Int(n)) if *n >= 0 && (*n as usize) <= MAX_META_DECODE => *n as usize,
        _ => return Err(invalid("invalid xref stream /Length")),
    };
    let stream_off = offset + p as u64;
    if stream_off + length as u64 > file_len {
        return Err(invalid("xref stream exceeds file length"));
    }
    let raw = read_at(file, stream_off, length)?;
    let stream = Stream::from_raw(dict.clone(), raw);
    let decoded = stream.decoded_within(MAX_META_DECODE).map_err(invalid)?;
    parse_xref_stream_entries(&dict, &decoded, entries)?;
    Ok(dict)
}

pub(crate) fn parse_xref_section(
    file: &mut File,
    file_len: u64,
    offset: u64,
    entries: &mut HashMap<u32, XrefLoc>,
) -> Result<Dict> {
    if offset >= file_len {
        return Err(invalid("xref offset out of bounds"));
    }
    let first_chunk = read_at(file, offset, 65536)?;
    if first_chunk.is_empty() {
        return Err(invalid("unexpected EOF in xref"));
    }
    let trimmed = first_chunk
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|i| &first_chunk[i..])
        .unwrap_or(&[]);
    if !trimmed.starts_with(b"xref") {
        return parse_xref_stream(file, file_len, offset, entries);
    }
    let mut buf = first_chunk;
    let mut cur = offset + buf.len() as u64;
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
        if buf.len() > MAX_META_DECODE {
            return Err(invalid("xref table exceeds limit"));
        }
    };
    let text = std::str::from_utf8(&buf[..trailer_pos]).map_err(invalid)?;
    parse_ascii_xref_rows(text, entries)?;
    let mut lex = Lexer::new(&buf, trailer_pos + 7);
    let trailer = match lex.object().map_err(invalid)? {
        Object::Dict(d) => d,
        _ => return Err(invalid("trailer is not a dictionary")),
    };
    if let Some(Object::Int(stm_off)) = trailer.get(b"XRefStm")
        && *stm_off >= 0
    {
        let _ = parse_xref_stream(file, file_len, *stm_off as u64, entries)?;
    }
    Ok(trailer)
}

fn parse_ascii_xref_rows(text: &str, entries: &mut HashMap<u32, XrefLoc>) -> Result<()> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let _ = lines.next();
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
            let generation: u16 = cols
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| invalid("invalid xref generation"))?;
            match cols.next() {
                Some("n") => {
                    entries
                        .entry(start_num + i)
                        .or_insert(XrefLoc::InUse(off, generation));
                }
                Some("f") => {
                    entries.entry(start_num + i).or_insert(XrefLoc::Free);
                }
                _ => {}
            }
        }
    }
    Ok(())
}

pub(crate) fn parse_objstm(dict: &Dict, raw: Vec<u8>) -> Result<Vec<Object>> {
    if dict.name(b"Type") != Some(b"ObjStm") {
        return Err(invalid("expected /Type /ObjStm"));
    }
    let n = match dict.get(b"N") {
        Some(Object::Int(v)) if *v >= 0 => *v as usize,
        _ => return Err(invalid("ObjStm missing /N")),
    };
    let first = match dict.get(b"First") {
        Some(Object::Int(v)) if *v >= 0 => *v as usize,
        _ => return Err(invalid("ObjStm missing /First")),
    };
    let stream = Stream::from_raw(dict.clone(), raw);
    let decoded = stream.decoded_within(MAX_META_DECODE).map_err(invalid)?;
    if first > decoded.len() {
        return Err(invalid("ObjStm /First out of bounds"));
    }
    let mut lex = Lexer::new(&decoded, 0);
    let mut offsets = Vec::with_capacity(n);
    for _ in 0..n {
        let _obj_num = lex.object().map_err(invalid)?;
        let rel = match lex.object().map_err(invalid)? {
            Object::Int(v) if v >= 0 => v as usize,
            _ => return Err(invalid("invalid ObjStm offset")),
        };
        offsets.push(rel);
    }
    let mut objs = Vec::with_capacity(n);
    for rel in offsets {
        let mut olex = Lexer::new(&decoded, first + rel);
        objs.push(olex.object().map_err(invalid)?);
    }
    Ok(objs)
}

pub(crate) fn check_catalog_preserved(catalog: &Dict, page_content_only: bool) -> Result<()> {
    if catalog.contains(b"StructTreeRoot") || catalog.contains(b"Threads") {
        return Err(err(
            "UNSUPPORTED",
            "page edits cannot preserve structure trees or article threads",
        ));
    }
    if !page_content_only && catalog.contains(b"AcroForm") {
        return Err(err(
            "UNSUPPORTED",
            "streaming page extraction cannot preserve AcroForm fields",
        ));
    }
    if !page_content_only && catalog.contains(b"Outlines") {
        return Err(err(
            "UNSUPPORTED",
            "streaming page extraction cannot preserve bookmarks",
        ));
    }
    if catalog.contains(b"AF")
        || catalog.contains(b"Names")
        || catalog.contains(b"Dests")
        || catalog.contains(b"OutputIntents")
        || (!page_content_only && catalog.contains(b"Metadata"))
        || catalog.contains(b"Perms")
        || catalog.contains(b"Collection")
        || catalog.contains(b"OpenAction")
        || catalog.contains(b"AA")
    {
        return Err(err(
            "UNSUPPORTED",
            "streaming page extraction cannot preserve document-level catalog metadata",
        ));
    }
    Ok(())
}

pub(crate) fn parse_header_version(file: &mut File) -> Result<String> {
    let head = read_at(file, 0, 1024)?;
    let pos = find_bytes(&head, b"%PDF-").ok_or_else(|| invalid("PDF requires repair"))?;
    let end = (pos + 8).min(head.len());
    Ok(String::from_utf8_lossy(&head[pos + 5..end])
        .trim()
        .to_string())
}

pub(crate) fn parse_startxref(file: &mut File, file_len: u64) -> Result<u64> {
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

pub(crate) fn parse_rect(obj: &Object) -> Option<[f64; 4]> {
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

pub(crate) fn intersect_rect(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let (ax0, ax1) = (a[0].min(a[2]), a[0].max(a[2]));
    let (ay0, ay1) = (a[1].min(a[3]), a[1].max(a[3]));
    let (bx0, bx1) = (b[0].min(b[2]), b[0].max(b[2]));
    let (by0, by1) = (b[1].min(b[3]), b[1].max(b[3]));
    [ax0.max(bx0), ay0.max(by0), ax1.min(bx1), ay1.min(by1)]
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

pub(crate) fn decode_pdf_name(raw: &[u8]) -> Vec<u8> {
    let (mut out, mut i) = (Vec::with_capacity(raw.len()), 0);
    while i < raw.len() {
        if raw[i] == b'#'
            && i + 2 < raw.len()
            && let Ok(byte) =
                u8::from_str_radix(std::str::from_utf8(&raw[i + 1..i + 3]).unwrap_or(""), 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

pub(crate) fn scan_content_names(data: &[u8], out: &mut std::collections::HashSet<Vec<u8>>) {
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'/' {
            let start = i + 1;
            let mut end = start;
            while end < data.len()
                && !data[end].is_ascii_whitespace()
                && !matches!(
                    data[end],
                    b'/' | b'<' | b'>' | b'[' | b']' | b'(' | b')' | b'{' | b'}' | b'%'
                )
            {
                end += 1;
            }
            if end > start {
                out.insert(decode_pdf_name(&data[start..end]));
            }
            i = end;
        } else {
            i += 1;
        }
    }
}
