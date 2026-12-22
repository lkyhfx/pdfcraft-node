// Streaming OCR copies existing appearances. It cannot synthesize new ones.
use crate::{
    err,
    stream_pdf::{PageEntry, StoredObj, StreamPdf},
    stream_xref::{check_obj_guards, parse_rect},
};
use napi::Result;
use pdfcraft_cos::{Dict, ObjRef, Object};
use std::collections::{HashMap, HashSet};

fn unsupported() -> napi::Error {
    err(
        "UNSUPPORTED",
        "cannot preserve streaming AcroForm widget or normal appearance",
    )
}

fn array(pdf: &mut StreamPdf, dict: &Dict, key: &[u8]) -> Result<Vec<Object>> {
    match pdf.resolve(dict.get(key).ok_or_else(unsupported)?)? {
        Object::Array(values) => Ok(values),
        _ => Err(unsupported()),
    }
}

fn dictionary(pdf: &mut StreamPdf, obj: &Object) -> Result<Dict> {
    let value = pdf.resolve(obj)?;
    check_obj_guards(&value)?;
    match value {
        Object::Dict(d) => Ok(d),
        _ => Err(unsupported()),
    }
}

pub(crate) fn validate(pdf: &mut StreamPdf, catalog: &Dict) -> Result<()> {
    if let Some(obj) = catalog.get(b"AcroForm") {
        let form = dictionary(pdf, obj)?;
        if !matches!(
            form.get(b"NeedAppearances"),
            None | Some(Object::Bool(false))
        ) || form.contains(b"SigFlags")
            || form.contains(b"CO")
        {
            return Err(unsupported());
        }
        array(pdf, &form, b"Fields")?;
    }
    Ok(())
}

fn check_appearance(pdf: &mut StreamPdf, widget: &Dict) -> Result<()> {
    let ap = dictionary(pdf, widget.get(b"AP").ok_or_else(unsupported)?)?;
    let normal = ap.get(b"N").ok_or_else(unsupported)?;
    let stream = |pdf: &mut StreamPdf, obj: &Object| {
        let r = obj.as_ref().ok_or_else(unsupported)?;
        pdf.read_stored_gen(r.num, Some(r.generation))
    };
    let normal = match normal {
        Object::Dict(_) => StoredObj::Value(normal.clone()),
        _ => stream(pdf, normal)?,
    };
    let appearance = match normal {
        StoredObj::Value(Object::Dict(states)) => {
            let state = widget.name(b"AS").ok_or_else(unsupported)?;
            stream(pdf, states.get(state).ok_or_else(unsupported)?)?
        }
        other => other,
    };
    let StoredObj::Stream(dict, span) = appearance else {
        return Err(unsupported());
    };
    let bbox = dict
        .get(b"BBox")
        .and_then(parse_rect)
        .ok_or_else(unsupported)?;
    if dict.name(b"Subtype") != Some(b"Form")
        || span.length == 0
        || bbox[0] >= bbox[2]
        || bbox[1] >= bbox[3]
    {
        return Err(unsupported());
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Selection {
    pub catalog: Dict,
    kids: HashMap<u32, Vec<Object>>,
}

impl Selection {
    pub fn new(pdf: &mut StreamPdf, pages: &[PageEntry]) -> Result<Self> {
        let catalog = pdf.read_dict(pdf.root.num)?;
        let mut result = Self::default();
        if let Some(oc) = catalog.get(b"OCProperties") {
            result.catalog.set(b"OCProperties".to_vec(), oc.clone());
        }
        let Some(obj) = catalog.get(b"AcroForm") else {
            return Ok(result);
        };
        let mut form = dictionary(pdf, obj)?;
        let roots = array(pdf, &form, b"Fields")?;
        let mut keep = HashSet::new();
        for page in pages {
            let d = pdf.read_dict(page.obj_ref.num)?;
            if !d.contains(b"Annots") {
                continue;
            }
            for annot in array(pdf, &d, b"Annots")? {
                let widget = dictionary(pdf, &annot)?;
                if widget.name(b"Subtype").ok_or_else(unsupported)? != b"Widget" {
                    continue;
                }
                if widget.get(b"Rect").and_then(parse_rect).is_none()
                    || widget.contains(b"Kids")
                    || widget
                        .get(b"P")
                        .is_some_and(|p| p.as_ref() != Some(page.obj_ref))
                {
                    return Err(unsupported());
                }
                check_appearance(pdf, &widget)?;
                let root =
                    result.keep_path(pdf, annot.as_ref().ok_or_else(unsupported)?, widget)?;
                keep.insert(root);
            }
        }
        let fields: Vec<_> = roots
            .into_iter()
            .filter(|v| v.as_ref().is_some_and(|r| keep.remove(&r)))
            .collect();
        if !keep.is_empty() {
            return Err(unsupported());
        }
        if !fields.is_empty() {
            form.set(b"Fields".to_vec(), Object::Array(fields));
            result.catalog.set(b"AcroForm".to_vec(), Object::Dict(form));
        }
        Ok(result)
    }

    // Walk upwards only. Following the original Kids would import excluded pages via /P.
    fn keep_path(
        &mut self,
        pdf: &mut StreamPdf,
        mut child: ObjRef,
        mut field: Dict,
    ) -> Result<ObjRef> {
        let mut typed = false;
        for _ in 0..64 {
            if field.contains(b"A") || field.contains(b"AA") {
                return Err(unsupported());
            }
            if field.contains(b"FT") {
                if !matches!(field.name(b"FT"), Some(b"Tx" | b"Btn" | b"Ch")) {
                    return Err(unsupported());
                }
                typed = true;
            }
            let Some(parent) = field.get(b"Parent") else {
                return if typed { Ok(child) } else { Err(unsupported()) };
            };
            let r = parent.as_ref().ok_or_else(unsupported)?;
            field = dictionary(pdf, parent)?;
            if field.contains(b"P")
                || !array(pdf, &field, b"Kids")?
                    .iter()
                    .any(|k| k.as_ref() == Some(child))
            {
                return Err(unsupported());
            }
            let children = self.kids.entry(r.num).or_default();
            if !children.iter().any(|k| k.as_ref() == Some(child)) {
                children.push(Object::Ref(child));
            }
            child = r;
        }
        Err(unsupported())
    }

    pub fn read(&self, pdf: &mut StreamPdf, num: u32) -> Result<StoredObj> {
        let mut obj = pdf.read_stored(num)?;
        if let Some(kids) = self.kids.get(&num)
            && let StoredObj::Value(Object::Dict(d)) = &mut obj
        {
            d.set(b"Kids".to_vec(), Object::Array(kids.clone()));
        }
        Ok(obj)
    }
}
