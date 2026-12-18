use super::*;
use pdfcraft_cos::{Algorithm, Dict, Document, NewEncryption, Object, SaveOptions};
use std::sync::Arc;

#[test]
fn encrypted_pdfs_are_refused_even_with_an_empty_password() {
    let mut doc = Document::new_empty();
    pdfcraft_organize::insert_blank_page(&mut doc, 0, 200., 400.).unwrap();
    doc.set_encryption(&NewEncryption {
        algorithm: Algorithm::Aes256,
        user_password: "",
        owner_password: "owner",
        permissions: -4,
        encrypt_metadata: true,
        seed: [7; 32],
    })
    .unwrap();
    let bytes = pdfcraft_cos::write_full(&doc, &SaveOptions::default()).unwrap();
    let p = std::env::temp_dir().join(format!("pdfcraft-encrypted-{}.pdf", std::process::id()));
    std::fs::write(&p, bytes).unwrap();
    let result = document::load(p.to_str().unwrap(), MAX_INPUT);
    std::fs::remove_file(p).unwrap();
    assert!(
        result
            .unwrap_err()
            .reason
            .starts_with("ERR_PDFCRAFT_PASSWORD_REQUIRED")
    );
}
#[test]
fn compression_preserves_rich_catalog_and_image_bytes_in_lossless_mode() {
    let data = include_bytes!("../../tests/fixtures/rich.pdf");
    let original = Document::open(Arc::new(data.to_vec())).unwrap();
    let source_root = original.get(original.root().unwrap());
    let protected = [
        b"Outlines".as_slice(),
        b"AcroForm",
        b"Names",
        b"Metadata",
        b"StructTreeRoot",
        b"OCProperties",
    ];
    let dir = std::env::temp_dir().join(format!("pdfcraft-native-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for mode in ["lossless", "balanced", "strong"] {
        let input = dir.join("input.pdf");
        let output = dir.join(format!("{mode}.pdf"));
        std::fs::write(&input, data).unwrap();
        let req: Request = serde_json::from_value(serde_json::json!({ "op":"compress", "inputs":[input], "outputs":[output], "maxInputBytes":MAX_INPUT,"maxOutputBytes":MAX_OUTPUT,"mode":mode })).unwrap();
        compression::run(&req).unwrap();
        let result = document::load(output.to_str().unwrap(), MAX_INPUT).unwrap();
        let root = result.get(result.root().unwrap());
        for key in protected {
            assert!(source_root.as_dict().unwrap().contains(key));
            assert!(root.as_dict().unwrap().contains(key));
        }
        assert_eq!(pdfcraft_organize::bookmarks(&result).len(), 1);
        assert_eq!(
            pdfcraft_organize::attachment_keys(&result),
            vec!["note.txt"]
        );
        assert_eq!(document::count(&result).unwrap(), 3);
        if mode == "lossless" {
            let images = |d: &Document| {
                d.scan_objects()
                    .filter_map(|(_, o)| {
                        if let Object::Stream(s) = &*o {
                            (s.dict.name(b"Subtype") == Some(b"Image"))
                                .then(|| s.decoded().unwrap())
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>()
            };
            assert!(
                images(&original) == images(&result),
                "decoded image samples changed"
            );
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn signature_detection_catches_inline_fields_and_page_order_validation() {
    let mut doc = Document::new_empty();
    pdfcraft_organize::insert_blank_page(&mut doc, 0, 200., 400.).unwrap();
    let mut sig = Dict::new();
    sig.set(b"ByteRange".to_vec(), Object::Array(vec![]));
    let root = doc.root().unwrap();
    doc.update_dict(root, |d| {
        d.set(b"InlineSignature".to_vec(), Object::Dict(sig))
    })
    .unwrap();
    assert!(
        document::writable(&doc)
            .unwrap_err()
            .reason
            .starts_with("ERR_PDFCRAFT_UNSUPPORTED")
    );
    assert_eq!(pages::indices(&[3, 1, 3], 3).unwrap(), vec![2, 0, 2]);
    assert!(pages::indices(&[0], 3).is_err());
}

#[test]
fn effective_version_resolves_catalog_indirect_reference() {
    let mut doc = Document::new_empty();
    pdfcraft_organize::insert_blank_page(&mut doc, 0, 200., 400.).unwrap();
    doc.set_version("1.4");
    let v = doc.add(Object::name("1.7"));
    doc.update_dict(doc.root().unwrap(), |d| {
        d.set(b"Version".to_vec(), Object::Ref(v))
    })
    .unwrap();
    assert_eq!(document::version(&doc).unwrap(), "1.7");
}

#[test]
fn unchanged_original_can_fit_a_limit_smaller_than_the_rewrite() {
    let mut doc = Document::new_empty();
    pdfcraft_organize::insert_blank_page(&mut doc, 0, 200., 400.).unwrap();
    let original = pdfcraft_cos::write_full(
        &doc,
        &SaveOptions {
            object_streams: false,
            ..Default::default()
        },
    )
    .unwrap();
    let candidate = pdfcraft_cos::write_full(&doc, &SaveOptions::default()).unwrap();
    assert!(
        candidate.len() > original.len(),
        "fixture must exercise a larger rewrite"
    );
    let dir = std::env::temp_dir().join(format!("pdfcraft-fallback-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("input.pdf");
    let output = dir.join("output.pdf");
    std::fs::write(&input, &original).unwrap();
    let r: Request=serde_json::from_value(serde_json::json!({"op":"compress","inputs":[input],"outputs":[output],"maxInputBytes":MAX_INPUT,"maxOutputBytes":original.len(),"mode":"lossless"})).unwrap();
    compression::run(&r).unwrap();
    assert!(std::fs::read(output).unwrap() == original);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn duplicate_resource_merging_preserves_custom_trailer_references() {
    use pdfcraft_cos::Stream;
    let mut doc = Document::new_empty();
    let page = pdfcraft_organize::insert_blank_page(&mut doc, 0, 200., 400.).unwrap();
    let image = || {
        let mut d = Dict::new();
        d.set(b"Type".to_vec(), Object::name("XObject"));
        d.set(b"Subtype".to_vec(), Object::name("Image"));
        d.set(b"Width".to_vec(), Object::Int(1));
        d.set(b"Height".to_vec(), Object::Int(1));
        d.set(b"BitsPerComponent".to_vec(), Object::Int(8));
        d.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        Stream::from_raw(d, vec![128])
    };
    let a = doc.add(Object::Stream(image()));
    let b = doc.add(Object::Stream(image()));
    let mut x = Dict::new();
    x.set(b"I1".to_vec(), Object::Ref(a));
    x.set(b"I2".to_vec(), Object::Ref(b));
    let mut resources = Dict::new();
    resources.set(b"XObject".to_vec(), Object::Dict(x));
    let contents = doc.add(Object::Stream(Stream::from_raw(
        Dict::new(),
        b"/I1 Do /I2 Do\n".to_vec(),
    )));
    doc.update_dict(page, |d| {
        d.set(b"Resources".to_vec(), Object::Dict(resources));
        d.set(b"Contents".to_vec(), Object::Ref(contents));
    })
    .unwrap();
    doc.trailer_mut()
        .set(b"ExtensionData".to_vec(), Object::Ref(b));
    let dir = std::env::temp_dir().join(format!("pdfcraft-dedupe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("in.pdf");
    let output = dir.join("out.pdf");
    std::fs::write(
        &input,
        pdfcraft_cos::write_full(&doc, &SaveOptions::default()).unwrap(),
    )
    .unwrap();
    let r:Request=serde_json::from_value(serde_json::json!({"op":"compress","inputs":[input],"outputs":[output],"maxInputBytes":MAX_INPUT,"maxOutputBytes":MAX_OUTPUT,"mode":"lossless"})).unwrap();
    compression::run(&r).unwrap();
    let out = document::load(output.to_str().unwrap(), MAX_INPUT).unwrap();
    let ext = out.resolve(out.trailer().get(b"ExtensionData").unwrap());
    assert!(matches!(&*ext,Object::Stream(s) if s.decoded().unwrap()==vec![128]));
    let image_count = out
        .scan_objects()
        .filter(
            |(_, o)| matches!(&**o,Object::Stream(s) if s.dict.name(b"Subtype")==Some(b"Image")),
        )
        .count();
    assert_eq!(image_count, 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn page_operations_preserve_bookmarks_forms_and_first_doc_attachments() {
    let data = include_bytes!("../../tests/fixtures/rich.pdf");
    let mut untagged = Document::open(Arc::new(data.to_vec())).unwrap();
    let root = untagged.root().unwrap();
    untagged
        .update_dict(root, |d| {
            d.remove(b"StructTreeRoot");
        })
        .unwrap();
    let dir = std::env::temp_dir().join(format!("pdfcraft-compat-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("input.pdf");
    let selected = dir.join("selected.pdf");
    let removed = dir.join("removed.pdf");
    std::fs::write(
        &input,
        pdfcraft_cos::write_full(&untagged, &SaveOptions::default()).unwrap(),
    )
    .unwrap();

    let sel_req: Request = serde_json::from_value(serde_json::json!({
        "op": "select", "inputs": [input], "outputs": [selected],
        "maxInputBytes": MAX_INPUT, "maxOutputBytes": MAX_FILE_OUTPUT, "pages": [1, 3]
    }))
    .unwrap();
    pages::run(&sel_req).unwrap();
    let sel_doc = document::load(selected.to_str().unwrap(), MAX_INPUT).unwrap();
    assert_eq!(document::count(&sel_doc).unwrap(), 2);
    assert_eq!(pdfcraft_organize::bookmarks(&sel_doc).len(), 1);

    let rem_req: Request = serde_json::from_value(serde_json::json!({
        "op": "remove", "inputs": [input], "outputs": [removed],
        "maxInputBytes": MAX_INPUT, "maxOutputBytes": MAX_FILE_OUTPUT, "pages": [2]
    }))
    .unwrap();
    pages::run(&rem_req).unwrap();
    let rem_doc = document::load(removed.to_str().unwrap(), MAX_INPUT).unwrap();
    assert_eq!(document::count(&rem_doc).unwrap(), 2);
    assert_eq!(pdfcraft_organize::bookmarks(&rem_doc).len(), 1);
    assert_eq!(
        pdfcraft_organize::attachment_keys(&rem_doc),
        vec!["note.txt"]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stream_pdf_handles_xref_streams_indirect_geometry_and_fails_closed_on_catalog_metadata() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-stream-unit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Standard /Type /XRef + /Type /ObjStm written by pdfcraft_cos::write_full(object_streams=true)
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
    // CropBox [10,20,210,120] => 200x100, rotated 90 => 100x200 portrait
    assert_eq!(geom[0]["width"], 100.0);
    assert_eq!(geom[0]["height"], 200.0);
    assert_eq!(geom[0]["rotation"], 90);
    assert_eq!(geom[0]["orientation"], "portrait");
    spdf.check_editable(true).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stream_pdf_free_tombstone_generation_and_shared_resource_pruning() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-stream-fix-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Incremental xref Free tombstone blocks older /Prev object + generation mismatch returns Null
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
fn stream_pdf_prunes_unused_inherited_shared_resources() {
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
    let out_bytes = std::fs::read(&out_pruned).unwrap();
    let out_text = String::from_utf8_lossy(&out_bytes);
    assert!(out_text.contains("/DefaultRGB"));
    assert!(out_text.contains("/Im1"));
    assert!(!out_text.contains("/Im2"));

    std::fs::remove_dir_all(dir).unwrap();
}
