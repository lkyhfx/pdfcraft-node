use crate::{MAX_INPUT, Request};
use pdfcraft_cos::{Dict, Document, Object, SaveOptions};
use std::sync::Arc;

#[test]
fn stream_pdf_handles_xref_streams_indirect_geometry_and_fails_closed_on_catalog_metadata() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-stream-unit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let mut doc = Document::new_empty();
    let pages_ref = doc
        .get(doc.root().unwrap())
        .as_dict()
        .unwrap()
        .get(b"Pages")
        .unwrap()
        .as_ref()
        .unwrap();
    let rot_ref = doc.add(Object::Int(90));
    let crop_ref = doc.add(Object::Array(vec![
        Object::Real(10.0),
        Object::Real(20.0),
        Object::Real(210.0),
        Object::Real(120.0),
    ]));
    let content = doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(
        Dict::new(),
        b"BT (Marker-Page-1) Tj ET".to_vec(),
    )));
    let mut p1 = Dict::new();
    p1.set(b"Type".to_vec(), Object::name("Page"));
    p1.set(b"Parent".to_vec(), Object::Ref(pages_ref));
    p1.set(
        b"MediaBox".to_vec(),
        Object::Array(vec![
            Object::Real(0.0),
            Object::Real(0.0),
            Object::Real(300.0),
            Object::Real(400.0),
        ]),
    );
    p1.set(b"CropBox".to_vec(), Object::Ref(crop_ref));
    p1.set(b"Rotate".to_vec(), Object::Ref(rot_ref));
    p1.set(b"Contents".to_vec(), Object::Ref(content));
    let p1_ref = doc.add(Object::Dict(p1));
    let mut pages_d = doc.get(pages_ref).as_dict().unwrap().clone();
    pages_d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(p1_ref)]));
    pages_d.set(b"Count".to_vec(), Object::Int(1));
    doc.set(pages_ref, Object::Dict(pages_d));

    let xref_path = dir.join("xref-stream.pdf");
    let raw_xref = pdfcraft_cos::write_full(
        &doc,
        &SaveOptions {
            object_streams: true,
            ..Default::default()
        },
    )
    .unwrap();
    std::fs::write(&xref_path, &raw_xref).unwrap();

    let mut spdf =
        crate::stream_pdf::StreamPdf::open(xref_path.to_str().unwrap(), MAX_INPUT).unwrap();
    assert_eq!(spdf.page_count(), 1);
    let geom = spdf.page_geometry().unwrap();
    assert_eq!(geom[0]["width"], 100.0);
    assert_eq!(geom[0]["height"], 200.0);
    assert_eq!(geom[0]["rotation"], 90);
    assert_eq!(geom[0]["orientation"], "portrait");
    spdf.check_editable(true).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stream_pdf_free_tombstone_generation_and_catalog_guards() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-stream-fix-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let base = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>\nendobj\n4 0 obj\n(old-secret)\nendobj\n";
    let mut inc = base.to_vec();
    let xref1 = inc.len();
    inc.extend_from_slice(
        format!(
            "xref\n0 5\n0000000000 65535 f \n0000000009 00000 n \n0000000058 00000 n \n0000000115 00000 n \n0000000188 00000 n \ntrailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref1}\n%%EOF\n"
        )
        .as_bytes(),
    );
    let xref2 = inc.len();
    inc.extend_from_slice(
        format!(
            "xref\n4 1\n0000000000 00001 f \ntrailer\n<< /Size 5 /Root 1 0 R /Prev {xref1} >>\nstartxref\n{xref2}\n%%EOF\n"
        )
        .as_bytes(),
    );
    let inc_path = dir.join("inc-free.pdf");
    std::fs::write(&inc_path, &inc).unwrap();
    let mut ipdf =
        crate::stream_pdf::StreamPdf::open(inc_path.to_str().unwrap(), MAX_INPUT).unwrap();
    assert!(matches!(
        ipdf.read_stored(4).unwrap(),
        crate::stream_pdf::StoredObj::Value(Object::Null)
    ));
    assert!(matches!(
        ipdf.read_stored_gen(3, Some(1)).unwrap(),
        crate::stream_pdf::StoredObj::Value(Object::Null)
    ));
    for key in [
        b"AcroForm".as_slice(),
        b"Outlines",
        b"Dests",
        b"OutputIntents",
    ] {
        let mut d = Document::open(Arc::new(inc.clone())).unwrap();
        let root = d.root().unwrap();
        let mut cat = d.get(root).as_dict().unwrap().clone();
        cat.set(key.to_vec(), Object::Dict(Dict::new()));
        d.set(root, Object::Dict(cat));
        let p = dir.join(format!("meta-{}.pdf", String::from_utf8_lossy(key)));
        std::fs::write(
            &p,
            pdfcraft_cos::write_full(&d, &SaveOptions::default()).unwrap(),
        )
        .unwrap();
        let mut mpdf = crate::stream_pdf::StreamPdf::open(p.to_str().unwrap(), MAX_INPUT).unwrap();
        assert!(
            mpdf.check_editable(false)
                .unwrap_err()
                .reason
                .contains("ERR_PDFCRAFT_UNSUPPORTED")
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stream_pdf_prunes_unused_inherited_xobjects_and_preserves_type3_and_colorspace() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-stream-res-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut sdoc = Document::new_empty();
    let spages = sdoc
        .get(sdoc.root().unwrap())
        .as_dict()
        .unwrap()
        .get(b"Pages")
        .unwrap()
        .as_ref()
        .unwrap();
    let small_im = sdoc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(
        Dict::new(),
        b"tiny".to_vec(),
    )));
    let huge_im = sdoc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(
        Dict::new(),
        vec![b'X'; 200_000],
    )));
    let mut xobjs = Dict::new();
    xobjs.set(b"Im1".to_vec(), Object::Ref(small_im));
    xobjs.set(b"Im2".to_vec(), Object::Ref(huge_im));
    let mut colors = Dict::new();
    colors.set(b"DefaultRGB".to_vec(), Object::name("DeviceRGB"));
    let mut shared_res = Dict::new();
    shared_res.set(b"XObject".to_vec(), Object::Dict(xobjs));
    shared_res.set(b"ColorSpace".to_vec(), Object::Dict(colors));
    let c1 = sdoc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(
        Dict::new(),
        b"/Im#31 Do".to_vec(),
    )));
    let mut sp1 = Dict::new();
    sp1.set(b"Type".to_vec(), Object::name("Page"));
    sp1.set(b"Parent".to_vec(), Object::Ref(spages));
    sp1.set(
        b"MediaBox".to_vec(),
        Object::Array(vec![
            Object::Int(0),
            Object::Int(0),
            Object::Int(100),
            Object::Int(100),
        ]),
    );
    sp1.set(b"Contents".to_vec(), Object::Ref(c1));
    let sp1_ref = sdoc.add(Object::Dict(sp1));
    let mut spd = sdoc.get(spages).as_dict().unwrap().clone();
    spd.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(sp1_ref)]));
    spd.set(b"Count".to_vec(), Object::Int(1));
    spd.set(b"Resources".to_vec(), Object::Dict(shared_res));
    sdoc.set(spages, Object::Dict(spd));
    let shared_path = dir.join("shared-res.pdf");
    std::fs::write(
        &shared_path,
        pdfcraft_cos::write_full(
            &sdoc,
            &SaveOptions {
                object_streams: false,
                ..Default::default()
            },
        )
        .unwrap(),
    )
    .unwrap();
    let out_pruned = dir.join("pruned-out.pdf");
    let mut shpdf =
        crate::stream_pdf::StreamPdf::open(shared_path.to_str().unwrap(), MAX_INPUT).unwrap();
    let req: Request = serde_json::from_value(serde_json::json!({
        "op": "batches", "inputs": [shared_path], "outputs": [out_pruned],
        "maxInputBytes": MAX_INPUT, "maxOutputBytes": 50_000, "maxBatchBytes": 50_000,
        "ranges": [{"start": 1, "end": 1}]
    }))
    .unwrap();
    crate::stream_extract::run_batches(&req, &mut shpdf).unwrap();
    assert!(std::fs::metadata(&out_pruned).unwrap().len() < 10_000);
    let out_text = String::from_utf8_lossy(&std::fs::read(&out_pruned).unwrap()).into_owned();
    assert!(
        out_text.contains("/DefaultRGB") && out_text.contains("/Im1") && !out_text.contains("/Im2")
    );

    assert_type3_keeps_xobject(&dir, &mut sdoc, spages);
    std::fs::remove_dir_all(dir).unwrap();
}

fn assert_type3_keeps_xobject(
    dir: &std::path::Path,
    sdoc: &mut Document,
    spages: pdfcraft_cos::ObjRef,
) {
    let mut t3_font = Dict::new();
    t3_font.set(b"Type".to_vec(), Object::name("Font"));
    t3_font.set(b"Subtype".to_vec(), Object::name("Type3"));
    let t3_ref = sdoc.add(Object::Dict(t3_font));
    let mut fonts = Dict::new();
    fonts.set(b"F3".to_vec(), Object::Ref(t3_ref));
    let mut spd2 = sdoc.get(spages).as_dict().unwrap().clone();
    let mut res2 = spd2.get(b"Resources").unwrap().as_dict().unwrap().clone();
    res2.set(b"Font".to_vec(), Object::Dict(fonts));
    spd2.set(b"Resources".to_vec(), Object::Dict(res2));
    sdoc.set(spages, Object::Dict(spd2));
    let t3_path = dir.join("type3-res.pdf");
    std::fs::write(
        &t3_path,
        pdfcraft_cos::write_full(
            sdoc,
            &SaveOptions {
                object_streams: false,
                ..Default::default()
            },
        )
        .unwrap(),
    )
    .unwrap();
    let out_t3 = dir.join("t3-out.pdf");
    let mut t3pdf =
        crate::stream_pdf::StreamPdf::open(t3_path.to_str().unwrap(), MAX_INPUT).unwrap();
    let req2: Request = serde_json::from_value(serde_json::json!({
        "op": "batches", "inputs": [t3_path], "outputs": [out_t3], "maxInputBytes": MAX_INPUT,
        "maxOutputBytes": 500_000, "maxBatchBytes": 500_000, "ranges": [{"start": 1, "end": 1}]
    }))
    .unwrap();
    crate::stream_extract::run_batches(&req2, &mut t3pdf).unwrap();
    assert!(String::from_utf8_lossy(&std::fs::read(&out_t3).unwrap()).contains("/Im2"));
}

#[test]
fn stream_pdf_page_content_only_allows_metadata_and_outlines_only() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-stream-pco-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let base = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >>\nendobj\n4 0 obj\n<< /Length 22 >>\nstream\nBT (PCO-Marker) Tj ET\nendstream\nendobj\n";
    let mut raw = base.to_vec();
    let xref = raw.len();
    raw.extend_from_slice(
        format!(
            "xref\n0 5\n0000000000 65535 f \n0000000009 00000 n \n0000000058 00000 n \n0000000115 00000 n \n0000000205 00000 n \ntrailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
        )
        .as_bytes(),
    );

    // /Metadata + /Outlines rejected by default, allowed with page_content_only=true.
    let mut doc = Document::open(Arc::new(raw.clone())).unwrap();
    let root = doc.root().unwrap();
    let mut cat = doc.get(root).as_dict().unwrap().clone();
    cat.set(b"Metadata".to_vec(), Object::Dict(Dict::new()));
    cat.set(b"Outlines".to_vec(), Object::Dict(Dict::new()));
    doc.set(root, Object::Dict(cat));
    let meta_path = dir.join("meta-outlines.pdf");
    std::fs::write(
        &meta_path,
        pdfcraft_cos::write_full(&doc, &SaveOptions::default()).unwrap(),
    )
    .unwrap();
    let mut mpdf =
        crate::stream_pdf::StreamPdf::open(meta_path.to_str().unwrap(), MAX_INPUT).unwrap();
    assert!(
        mpdf.check_editable(false)
            .unwrap_err()
            .reason
            .contains("ERR_PDFCRAFT_UNSUPPORTED")
    );
    let out_ok = dir.join("pco-ok.pdf");
    let req: Request = serde_json::from_value(serde_json::json!({
        "op": "batches", "inputs": [meta_path], "outputs": [out_ok],
        "maxInputBytes": MAX_INPUT, "maxOutputBytes": 50_000,
        "ranges": [{"start": 1, "end": 1}], "pageContentOnly": true
    }))
    .unwrap();
    crate::stream_extract::run_batches(&req, &mut mpdf).unwrap();
    assert!(String::from_utf8_lossy(&std::fs::read(&out_ok).unwrap()).contains("PCO-Marker"));

    // Page-affecting / unsupported catalog entries remain rejected even with page_content_only=true.
    for key in [
        b"AcroForm".as_slice(),
        b"OCProperties",
        b"OutputIntents",
        b"OpenAction",
        b"AA",
        b"Perms",
        b"StructTreeRoot",
    ] {
        let mut neg = Document::open(Arc::new(raw.clone())).unwrap();
        let nroot = neg.root().unwrap();
        let mut ncat = neg.get(nroot).as_dict().unwrap().clone();
        ncat.set(key.to_vec(), Object::Dict(Dict::new()));
        neg.set(nroot, Object::Dict(ncat));
        let np = dir.join(format!("neg-{}.pdf", String::from_utf8_lossy(key)));
        std::fs::write(
            &np,
            pdfcraft_cos::write_full(&neg, &SaveOptions::default()).unwrap(),
        )
        .unwrap();
        let mut npdf = crate::stream_pdf::StreamPdf::open(np.to_str().unwrap(), MAX_INPUT).unwrap();
        assert!(
            npdf.check_editable(true)
                .unwrap_err()
                .reason
                .contains("ERR_PDFCRAFT_UNSUPPORTED")
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

fn build_ocg_fixture(oc_prop: &str, ocg_dict: &str) -> Vec<u8> {
    let content = b"0 0 0 rg 10 10 10 10 re f\n/OC /LayerA BDC 30 30 50 50 re f EMC";
    let objs = [
        format!("<< /Type /Catalog /Pages 2 0 R /OCProperties {oc_prop} >>"),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] /Resources << /Properties << /LayerA 5 0 R >> >> >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".into(),
        format!("<< /Length {} >>\nstream\n{}\nendstream", content.len(), std::str::from_utf8(content).unwrap()),
        ocg_dict.into(),
    ];
    let mut s = String::from("%PDF-1.7\n");
    let mut off = vec![0usize];
    for (i, o) in objs.iter().enumerate() {
        off.push(s.len());
        s.push_str(&format!("{} 0 obj\n{o}\nendobj\n", i + 1));
    }
    let x = s.len();
    s.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", off.len()));
    for &o in &off[1..] {
        s.push_str(&format!("{o:010} 00000 n \n"));
    }
    s.push_str(&format!(
        "trailer\n<< /Root 1 0 R /Size {} >>\nstartxref\n{x}\n%%EOF\n",
        off.len()
    ));
    s.into_bytes()
}

#[test]
fn stream_pdf_preserves_supported_oc_properties_and_rejects_unsupported_oc() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-stream-ocg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ok_path = dir.join("ocg-ok.pdf");
    std::fs::write(
        &ok_path,
        build_ocg_fixture(
            "<< /OCGs [5 0 R] /D << /BaseState /ON /OFF [5 0 R] /Order [5 0 R] >> >>",
            "<< /Type /OCG /Name (Draft) >>",
        ),
    )
    .unwrap();
    let out_path = dir.join("ocg-out.pdf");
    let mut spdf =
        crate::stream_pdf::StreamPdf::open(ok_path.to_str().unwrap(), MAX_INPUT).unwrap();
    let req: Request = serde_json::from_value(serde_json::json!({
        "op": "batches", "inputs": [ok_path], "outputs": [out_path],
        "maxInputBytes": MAX_INPUT, "maxOutputBytes": 50_000,
        "ranges": [{"start": 1, "end": 1}], "pageContentOnly": true
    }))
    .unwrap();
    crate::stream_extract::run_batches(&req, &mut spdf).unwrap();
    let out_txt = String::from_utf8_lossy(&std::fs::read(&out_path).unwrap()).into_owned();
    assert!(
        out_txt.contains("/OCProperties")
            && out_txt.contains("/OFF")
            && out_txt.contains("/Type /OCG")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stream_pdf_rejects_invalid_oc_properties() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-stream-ocg-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, oc_prop, ocg_dict) in [
        (
            "as",
            "<< /OCGs [5 0 R] /D << /BaseState /ON /AS [<< /Event /View >>] >> >>",
            "<< /Type /OCG /Name (Draft) >>",
        ),
        (
            "usage",
            "<< /OCGs [5 0 R] /D << /BaseState /ON /OFF [5 0 R] >> >>",
            "<< /Type /OCG /Name (Draft) /Usage << >> >>",
        ),
        (
            "base-off",
            "<< /OCGs [5 0 R] /D << /BaseState /OFF /ON [5 0 R] >> >>",
            "<< /Type /OCG /Name (Draft) >>",
        ),
        (
            "base-unchanged",
            "<< /OCGs [5 0 R] /D << /BaseState /Unchanged /OFF [5 0 R] >> >>",
            "<< /Type /OCG /Name (Draft) >>",
        ),
        (
            "unregistered-off",
            "<< /OCGs [] /D << /BaseState /ON /OFF [5 0 R] >> >>",
            "<< /Type /OCG /Name (Draft) >>",
        ),
        (
            "dup-off",
            "<< /OCGs [5 0 R] /D << /BaseState /ON /OFF [5 0 R 5 0 R] >> >>",
            "<< /Type /OCG /Name (Draft) >>",
        ),
        (
            "conflict-on-off",
            "<< /OCGs [5 0 R] /D << /BaseState /ON /ON [5 0 R] /OFF [5 0 R] >> >>",
            "<< /Type /OCG /Name (Draft) >>",
        ),
        (
            "bad-order",
            "<< /OCGs [5 0 R] /D << /BaseState /ON /Order [(Group) [5 0 R]] >> >>",
            "<< /Type /OCG /Name (Draft) >>",
        ),
        (
            "bad-name",
            "<< /OCGs [5 0 R] /D << /BaseState /ON /Name /NotAString >> >>",
            "<< /Type /OCG /Name (Draft) >>",
        ),
        (
            "stale-gen-off",
            "<< /OCGs [5 0 R] /D << /BaseState /ON /OFF [5 1 R] >> >>",
            "<< /Type /OCG /Name (Draft) >>",
        ),
        (
            "stale-gen-catalog",
            "<< /OCGs [5 1 R] /D << /BaseState /ON /OFF [5 1 R] >> >>",
            "<< /Type /OCG /Name (Draft) >>",
        ),
    ] {
        let bp = dir.join(format!("ocg-bad-{name}.pdf"));
        std::fs::write(&bp, build_ocg_fixture(oc_prop, ocg_dict)).unwrap();
        let mut bpdf = crate::stream_pdf::StreamPdf::open(bp.to_str().unwrap(), MAX_INPUT).unwrap();
        assert!(
            bpdf.check_editable(true)
                .unwrap_err()
                .reason
                .contains("ERR_PDFCRAFT_UNSUPPORTED")
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
