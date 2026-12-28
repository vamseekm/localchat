use std::io::Cursor;

use attachments::{
    AttachmentError, AttachmentExtractor, AttachmentPrompt, PromptAttachment, PromptMessage,
    SandboxProjection,
};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use protocol::{
    ATTACHMENT_MAX_FILENAME_CHARS, ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES,
    ATTACHMENT_MAX_PDF_UPLOAD_BYTES, ATTACHMENT_MAX_TEXT_UPLOAD_BYTES, AttachmentKind,
    InferenceMessage, Role,
};

/// Builds a minimal valid uncompressed PDF containing one page per entry in `pages`.
fn make_pdf(pages: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");

    let mut offsets = vec![0usize];
    let page_count = pages.len();
    // Object 1: Catalog, Object 2: Pages, Object 3: Helvetica font
    // For each page i: page obj = 4 + 2*i, content obj = 5 + 2*i
    let add_obj = |body: &str, out: &mut Vec<u8>, offsets: &mut Vec<usize>| {
        let id = offsets.len();
        offsets.push(out.len());
        out.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    };

    add_obj("<< /Type /Catalog /Pages 2 0 R >>", &mut out, &mut offsets);

    let kids = (0..page_count)
        .map(|i| format!("{} 0 R", 4 + i * 2))
        .collect::<Vec<_>>()
        .join(" ");
    add_obj(
        &format!("<< /Type /Pages /Kids [{kids}] /Count {page_count} >>"),
        &mut out,
        &mut offsets,
    );
    add_obj(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &mut out,
        &mut offsets,
    );

    for (i, text) in pages.iter().enumerate() {
        let content_id = 5 + i * 2;
        add_obj(
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>"
            ),
            &mut out,
            &mut offsets,
        );
        let stream = if text.is_empty() {
            String::new()
        } else {
            let escaped = text
                .replace('\\', "\\\\")
                .replace('(', "\\(")
                .replace(')', "\\)");
            format!("BT /F1 12 Tf 72 720 Td ({escaped}) Tj ET\n")
        };
        add_obj(
            &format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()),
            &mut out,
            &mut offsets,
        );
    }

    let xref_offset = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", offsets.len()).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            offsets.len()
        )
        .as_bytes(),
    );
    out
}

#[tokio::test]
async fn extracts_text_code_markdown_json_and_csv_with_normalization() {
    let csv = AttachmentExtractor::extract(
        "C:\\Users\\demo\\Q1 Sales.csv",
        b"\xEF\xBB\xBFregion,total\r\nwest,42\r\neast,18\r\n".to_vec(),
    )
    .await
    .expect("valid CSV must extract");

    assert_eq!(csv.filename, "Q1 Sales.csv");
    assert_eq!(csv.kind, AttachmentKind::Csv);
    assert_eq!(csv.media_type, "text/csv");
    assert_eq!(csv.content_text, "region,total\nwest,42\neast,18\n");
    assert_eq!(csv.page_count, None);
    assert!(!csv.truncated);

    let rs = AttachmentExtractor::extract("src/main.rs", b"fn main() {}\n".to_vec())
        .await
        .expect("Rust file must extract");
    assert_eq!(rs.filename, "main.rs");
    assert_eq!(rs.kind, AttachmentKind::Code);

    let md = AttachmentExtractor::extract("notes.md", b"# Heading\n".to_vec())
        .await
        .expect("Markdown file must extract");
    assert_eq!(md.kind, AttachmentKind::Markdown);
    assert_eq!(md.media_type, "text/markdown");

    let json = AttachmentExtractor::extract("data.json", b"{\"ok\":true}".to_vec())
        .await
        .expect("JSON file must extract");
    assert_eq!(json.kind, AttachmentKind::Json);
    assert_eq!(json.media_type, "application/json");

    let dotfile = AttachmentExtractor::extract(".gitignore", b"target/\n".to_vec())
        .await
        .expect("known dotfile must extract");
    assert_eq!(dotfile.kind, AttachmentKind::Text);
}

#[tokio::test]
async fn rejects_unsupported_empty_binary_invalid_utf8_and_oversized_files() {
    assert!(matches!(
        AttachmentExtractor::extract("archive.exe", b"fake".to_vec()).await,
        Err(AttachmentError::UnsupportedMediaType(_))
    ));
    assert!(matches!(
        AttachmentExtractor::extract("spoofed.png", b"not-a-png-header".to_vec()).await,
        Err(AttachmentError::UnsupportedMediaType(_))
    ));
    assert!(matches!(
        AttachmentExtractor::extract("empty.txt", Vec::new()).await,
        Err(AttachmentError::InvalidInput(_))
    ));
    assert!(matches!(
        AttachmentExtractor::extract("nul.txt", b"abc\0def".to_vec()).await,
        Err(AttachmentError::UnsupportedMediaType(_))
    ));
    assert!(matches!(
        AttachmentExtractor::extract("bad.txt", vec![0xff, 0xfe, 0xfd]).await,
        Err(AttachmentError::UnsupportedMediaType(_))
    ));
    assert!(matches!(
        AttachmentExtractor::extract("huge.txt", vec![b'a'; ATTACHMENT_MAX_TEXT_UPLOAD_BYTES + 1])
            .await,
        Err(AttachmentError::PayloadTooLarge(_))
    ));
    assert!(matches!(
        AttachmentExtractor::extract("huge.pdf", vec![b'a'; ATTACHMENT_MAX_PDF_UPLOAD_BYTES + 1])
            .await,
        Err(AttachmentError::PayloadTooLarge(_))
    ));
    assert!(matches!(
        AttachmentExtractor::extract("fake.pdf", b"not a pdf at all".to_vec()).await,
        Err(AttachmentError::InvalidInput(_))
    ));

    // Long filenames are capped cleanly while preserving their extension.
    let long_name = format!("{}.csv", "a".repeat(250));
    let extracted = AttachmentExtractor::extract(&long_name, b"a,b\n1,2\n".to_vec())
        .await
        .expect("long filename should sanitize");
    assert!(extracted.filename.chars().count() <= ATTACHMENT_MAX_FILENAME_CHARS);
    assert!(extracted.filename.ends_with(".csv"));
}

#[tokio::test]
async fn extracts_valid_pdf_and_rejects_scanned_and_over_page_limit_pdfs() {
    let valid_pdf = make_pdf(&["Hello from page one", "Second page summary"]);
    let extracted = AttachmentExtractor::extract("report.pdf", valid_pdf)
        .await
        .expect("valid PDF must extract");
    assert_eq!(extracted.kind, AttachmentKind::Pdf);
    assert_eq!(extracted.media_type, "application/pdf");
    assert_eq!(extracted.page_count, Some(2));
    assert!(extracted.content_text.contains("Hello from page one"));
    assert!(extracted.content_text.contains("Second page summary"));
    assert!(!extracted.truncated);

    // Scanned PDF with empty page streams returns a clear unprocessable error.
    let blank_pdf = make_pdf(&[""]);
    let blank_err = AttachmentExtractor::extract("scan.pdf", blank_pdf)
        .await
        .expect_err("scanned PDF without selectable text must fail");
    assert!(matches!(blank_err, AttachmentError::Unprocessable(_)));
    assert!(blank_err.to_string().contains("selectable text"));

    // PDFs exceeding 200 pages are rejected.
    let many_pages: Vec<&str> = vec!["p"; 201];
    let too_many_pdf = make_pdf(&many_pages);
    let pages_err = AttachmentExtractor::extract("book.pdf", too_many_pdf)
        .await
        .expect_err("PDF over 200 pages must fail");
    assert!(matches!(pages_err, AttachmentError::InvalidInput(_)));
    assert!(pages_err.to_string().contains("200"));
}

#[test]
fn sandbox_projection_deduplicates_names_and_skips_pdfs_and_images() {
    let attachments = vec![
        PromptAttachment {
            id: "a1".to_string(),
            filename: "Q1 Sales.csv".to_string(),
            kind: AttachmentKind::Csv,
            size_bytes: 10,
            page_count: None,
            truncated: false,
            content_text: "a,b\n1,2\n".to_string(),
            content_blob: None,
        },
        PromptAttachment {
            id: "a2".to_string(),
            filename: "manual.pdf".to_string(),
            kind: AttachmentKind::Pdf,
            size_bytes: 500,
            page_count: Some(3),
            truncated: false,
            content_text: "PDF body".to_string(),
            content_blob: None,
        },
        PromptAttachment {
            id: "a-img".to_string(),
            filename: "diagram.png".to_string(),
            kind: AttachmentKind::Image,
            size_bytes: 120,
            page_count: None,
            truncated: false,
            content_text: String::new(),
            content_blob: Some(vec![0x89, 0x50, 0x4E, 0x47]),
        },
        PromptAttachment {
            id: "a3".to_string(),
            filename: "q1 sales.csv".to_string(),
            kind: AttachmentKind::Csv,
            size_bytes: 12,
            page_count: None,
            truncated: false,
            content_text: "a,b\n3,4\n".to_string(),
            content_blob: None,
        },
        PromptAttachment {
            id: "a4".to_string(),
            filename: "日本語.csv".to_string(),
            kind: AttachmentKind::Csv,
            size_bytes: 8,
            page_count: None,
            truncated: false,
            content_text: "k,v\n1,2\n".to_string(),
            content_blob: None,
        },
        PromptAttachment {
            id: "a5".to_string(),
            filename: ".gitignore".to_string(),
            kind: AttachmentKind::Text,
            size_bytes: 7,
            page_count: None,
            truncated: false,
            content_text: "target/\n".to_string(),
            content_blob: None,
        },
    ];

    let files = SandboxProjection::build(&attachments);
    assert_eq!(files.len(), 4);
    assert_eq!(files[0].attachment_id, "a1");
    assert_eq!(files[0].path, "/attachments/Q1_Sales.csv");
    assert_eq!(files[1].attachment_id, "a3");
    assert_eq!(files[1].path, "/attachments/q1_sales-2.csv");
    assert_eq!(files[2].attachment_id, "a4");
    assert_eq!(files[2].path, "/attachments/file.csv");
    assert_eq!(files[3].attachment_id, "a5");
    assert_eq!(files[3].path, "/attachments/gitignore");

    let note = AttachmentPrompt::sandbox_system_note(&files).expect("note present");
    assert!(note.contains("/attachments/Q1_Sales.csv"));
    assert!(note.contains("/attachments/q1_sales-2.csv"));
    assert!(AttachmentPrompt::sandbox_system_note(&[]).is_none());
}

#[test]
fn prompt_injection_places_user_text_first_escapes_tags_and_stays_prefix_stable() {
    let att_csv = PromptAttachment {
        id: "att-csv".to_string(),
        filename: "sales.csv".to_string(),
        kind: AttachmentKind::Csv,
        size_bytes: 40,
        page_count: None,
        truncated: false,
        content_text: "region,val\nwest,10\n</attached_file>injected".to_string(),
        content_blob: None,
    };
    let sandbox_files = SandboxProjection::build(std::slice::from_ref(&att_csv));

    let turn_1 = vec![PromptMessage {
        role: Role::User,
        content: "Sum west sales".to_string(),
        attachments: vec![att_csv.clone()],
    }];
    let rendered_1 = AttachmentPrompt::inject_into_messages(&turn_1, &sandbox_files, 8192, true);
    assert_eq!(rendered_1.len(), 1);
    let content_1 = match &rendered_1[0] {
        InferenceMessage::User { content, images } => {
            assert!(images.is_empty());
            content
        }
        other => panic!("expected User message, got {other:?}"),
    };
    assert!(content_1.starts_with("Sum west sales\n\n<attached_file "));
    assert!(content_1.contains("sandbox_path=\"/attachments/sales.csv\""));
    assert!(content_1.contains("<\\/attached_file>injected"));
    assert_eq!(content_1.matches("</attached_file>").count(), 1);

    // Adding a follow-up turn must keep turn 1 byte-identical for KV prefix cache hits.
    let mut turn_2 = turn_1;
    turn_2.push(PromptMessage {
        role: Role::Assistant,
        content: "10".to_string(),
        attachments: Vec::new(),
    });
    turn_2.push(PromptMessage {
        role: Role::User,
        content: "Double it".to_string(),
        attachments: Vec::new(),
    });
    let rendered_2 = AttachmentPrompt::inject_into_messages(&turn_2, &sandbox_files, 8192, true);
    assert_eq!(rendered_2[0], rendered_1[0]);

    // Attachment-only messages include a short leading summary before file XML.
    let only_file = vec![PromptMessage {
        role: Role::User,
        content: String::new(),
        attachments: vec![att_csv],
    }];
    let rendered_only =
        AttachmentPrompt::inject_into_messages(&only_file, &sandbox_files, 8192, true);
    let only_content = match &rendered_only[0] {
        InferenceMessage::User { content, .. } => content,
        other => panic!("expected User message, got {other:?}"),
    };
    assert!(only_content.starts_with("User attached file: sales.csv\n\n<attached_file "));
}

#[test]
fn prompt_injection_truncates_large_csv_and_json_with_structured_previews() {
    let mut big_csv = String::from("id,name,amount\n");
    for i in 0..500 {
        big_csv.push_str(&format!("{i},customer_{i},{}\n", i * 10));
    }
    let att_csv = PromptAttachment {
        id: "big-csv".to_string(),
        filename: "orders.csv".to_string(),
        kind: AttachmentKind::Csv,
        size_bytes: big_csv.len() as u64,
        page_count: None,
        truncated: false,
        content_text: big_csv,
        content_blob: None,
    };

    let mut items = Vec::new();
    for i in 0..300 {
        items.push(format!("{{\"id\":{i},\"label\":\"entry_{i}\"}}"));
    }
    let big_json = format!("[{}]", items.join(",\n"));
    let att_json = PromptAttachment {
        id: "big-json".to_string(),
        filename: "events.json".to_string(),
        kind: AttachmentKind::Json,
        size_bytes: big_json.len() as u64,
        page_count: None,
        truncated: false,
        content_text: big_json,
        content_blob: None,
    };

    let sandbox_files = SandboxProjection::build(&[att_csv.clone(), att_json.clone()]);
    let msgs = vec![PromptMessage {
        role: Role::User,
        content: "Inspect both".to_string(),
        attachments: vec![att_csv, att_json],
    }];
    let rendered = AttachmentPrompt::inject_into_messages(&msgs, &sandbox_files, 4096, true);
    let body = match &rendered[0] {
        InferenceMessage::User { content, .. } => content,
        other => panic!("expected User message, got {other:?}"),
    };

    assert!(body.contains("id,name,amount"));
    assert!(body.contains("[Truncated: showing first"));
    assert!(body.contains("/attachments/orders.csv"));
    assert!(body.contains("[JSON array with 300 items]"));
    assert!(body.contains("/attachments/events.json"));
}

fn encode_test_image(width: u32, height: u32, format: ImageFormat, with_alpha: bool) -> Vec<u8> {
    let mut img = RgbaImage::from_fn(width, height, |x, y| {
        let a = if with_alpha && x == 0 && y == 0 {
            128
        } else {
            255
        };
        Rgba([(x % 255) as u8, (y % 255) as u8, 200, a])
    });
    // Ensure a distinct color at (0, 0) so EXIF orientation rotation is observable.
    img.put_pixel(0, 0, Rgba([255, 0, 0, if with_alpha { 128 } else { 255 }]));
    let dyn_img = if with_alpha {
        DynamicImage::ImageRgba8(img)
    } else {
        DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(img).to_rgb8())
    };
    let mut out = Vec::new();
    dyn_img
        .write_to(&mut Cursor::new(&mut out), format)
        .unwrap();
    out
}

/// Inserts a minimal EXIF APP1 segment specifying TIFF orientation tag `orientation` right after
/// the JPEG SOI marker (`FF D8`).
fn inject_jpeg_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
    assert!(jpeg.starts_with(&[0xFF, 0xD8]));
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"MM"); // big-endian TIFF
    tiff.extend_from_slice(&42u16.to_be_bytes());
    tiff.extend_from_slice(&8u32.to_be_bytes()); // IFD0 offset
    tiff.extend_from_slice(&1u16.to_be_bytes()); // 1 IFD entry
    tiff.extend_from_slice(&0x0112u16.to_be_bytes()); // Orientation tag
    tiff.extend_from_slice(&3u16.to_be_bytes()); // SHORT
    tiff.extend_from_slice(&1u32.to_be_bytes()); // count = 1
    tiff.extend_from_slice(&orientation.to_be_bytes());
    tiff.extend_from_slice(&0u16.to_be_bytes()); // padding
    tiff.extend_from_slice(&0u32.to_be_bytes()); // next IFD = 0

    let mut app1 = Vec::new();
    app1.extend_from_slice(&[0xFF, 0xE1]);
    let payload_len = (2 + 6 + tiff.len()) as u16;
    app1.extend_from_slice(&payload_len.to_be_bytes());
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);

    let mut out = Vec::with_capacity(jpeg.len() + app1.len());
    out.extend_from_slice(&jpeg[..2]);
    out.extend_from_slice(&app1);
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// Builds a tiny PNG with crafted header dimensions (`width x height`) to test pre-decode header
/// dimension caps without allocating gigabytes of pixels.
fn make_png_with_header_dims(width: u32, height: u32) -> Vec<u8> {
    let mut png = encode_test_image(2, 2, ImageFormat::Png, false);
    // IHDR width and height live at offsets 16..20 and 20..24; recompute CRC32 over type+data.
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    let crc = crc32_ieee(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    png
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[tokio::test]
async fn extracts_and_normalizes_png_jpeg_webp_gif_and_rejects_invalid_images() {
    // 1. Upright PNG preserves bytes and dimensions.
    let png_bytes = encode_test_image(12, 8, ImageFormat::Png, true);
    let png = AttachmentExtractor::extract("chart.png", png_bytes.clone())
        .await
        .expect("valid PNG must extract");
    assert_eq!(png.kind, AttachmentKind::Image);
    assert_eq!(png.media_type, "image/png");
    assert_eq!(png.image_width, Some(12));
    assert_eq!(png.image_height, Some(8));
    assert_eq!(png.content_text, "");
    assert_eq!(png.content_blob.as_deref(), Some(png_bytes.as_slice()));

    // 2. Upright JPEG preserves bytes and dimensions.
    let jpg_bytes = encode_test_image(16, 10, ImageFormat::Jpeg, false);
    let jpg = AttachmentExtractor::extract("photo.jpg", jpg_bytes.clone())
        .await
        .expect("valid JPEG must extract");
    assert_eq!(jpg.kind, AttachmentKind::Image);
    assert_eq!(jpg.media_type, "image/jpeg");
    assert_eq!(jpg.image_width, Some(16));
    assert_eq!(jpg.image_height, Some(10));
    assert_eq!(jpg.content_blob.as_deref(), Some(jpg_bytes.as_slice()));

    // 3. EXIF-rotated JPEG (Orientation 6 = 90° CW) transcodes upright with swapped dimensions.
    let rotated_jpg = inject_jpeg_exif_orientation(&jpg_bytes, 6);
    let normalized = AttachmentExtractor::extract("portrait.jpeg", rotated_jpg)
        .await
        .expect("EXIF-rotated JPEG must normalize upright");
    assert_eq!(normalized.media_type, "image/jpeg");
    assert_eq!(normalized.image_width, Some(10));
    assert_eq!(normalized.image_height, Some(16));
    let decoded_norm = image::load_from_memory(normalized.content_blob.as_ref().unwrap()).unwrap();
    assert_eq!(decoded_norm.width(), 10);
    assert_eq!(decoded_norm.height(), 16);

    // 4. WebP (opaque -> JPEG, alpha -> PNG) and GIF (-> PNG) transcode to upright PNG/JPEG.
    let webp_opaque = encode_test_image(14, 10, ImageFormat::WebP, false);
    let webp_res = AttachmentExtractor::extract("snap.webp", webp_opaque)
        .await
        .expect("opaque WebP must transcode");
    assert_eq!(webp_res.media_type, "image/jpeg");
    assert_eq!(webp_res.image_width, Some(14));
    assert_eq!(webp_res.image_height, Some(10));
    assert_eq!(
        image::guess_format(webp_res.content_blob.as_ref().unwrap()).unwrap(),
        ImageFormat::Jpeg
    );

    let webp_alpha = encode_test_image(14, 10, ImageFormat::WebP, true);
    let webp_alpha_res = AttachmentExtractor::extract("overlay.webp", webp_alpha)
        .await
        .expect("alpha WebP must transcode to PNG");
    assert_eq!(webp_alpha_res.media_type, "image/png");
    assert_eq!(
        image::guess_format(webp_alpha_res.content_blob.as_ref().unwrap()).unwrap(),
        ImageFormat::Png
    );

    let gif_bytes = encode_test_image(8, 8, ImageFormat::Gif, false);
    let gif_res = AttachmentExtractor::extract("anim.gif", gif_bytes)
        .await
        .expect("GIF must transcode to PNG");
    assert_eq!(gif_res.media_type, "image/png");
    assert_eq!(gif_res.image_width, Some(8));
    assert_eq!(gif_res.image_height, Some(8));

    // 5. Rejects oversized upload (> 10 MiB), > 8192px side, > 25 MP, and corrupt/truncated PNG.
    assert!(matches!(
        AttachmentExtractor::extract(
            "huge.png",
            vec![0x89; ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES + 1]
        )
        .await,
        Err(AttachmentError::PayloadTooLarge(_))
    ));
    let wide_png = make_png_with_header_dims(8193, 10);
    assert!(matches!(
        AttachmentExtractor::extract("wide.png", wide_png).await,
        Err(AttachmentError::InvalidInput(_))
    ));
    let many_px_png = make_png_with_header_dims(6000, 6000);
    assert!(matches!(
        AttachmentExtractor::extract("huge-mp.png", many_px_png).await,
        Err(AttachmentError::InvalidInput(_))
    ));
    let truncated_png = png_bytes[..png_bytes.len() / 2].to_vec();
    assert!(matches!(
        AttachmentExtractor::extract("broken.png", truncated_png).await,
        Err(AttachmentError::Unprocessable(_))
    ));
}

#[test]
fn prompt_injection_attaches_images_for_vision_and_inserts_placeholder_for_text_only() {
    let img_att = PromptAttachment {
        id: "att-img-1".to_string(),
        filename: "diagram.png".to_string(),
        kind: AttachmentKind::Image,
        size_bytes: 512,
        page_count: None,
        truncated: false,
        content_text: String::new(),
        content_blob: Some(vec![1, 2, 3, 4]),
    };
    let csv_att = PromptAttachment {
        id: "att-csv-1".to_string(),
        filename: "metrics.csv".to_string(),
        kind: AttachmentKind::Csv,
        size_bytes: 16,
        page_count: None,
        truncated: false,
        content_text: "a,b\n1,2\n".to_string(),
        content_blob: None,
    };

    let msgs = vec![
        PromptMessage {
            role: Role::User,
            content: "Explain this diagram".to_string(),
            attachments: vec![img_att.clone(), csv_att],
        },
        PromptMessage {
            role: Role::User,
            content: String::new(),
            attachments: vec![img_att],
        },
    ];

    // Vision-enabled: attaches image bytes onto InferenceMessage::User::images without placeholder text.
    let vision_msgs = AttachmentPrompt::inject_into_messages(&msgs, &[], 8192, true);
    match &vision_msgs[0] {
        InferenceMessage::User { content, images } => {
            assert!(content.starts_with("Explain this diagram\n\n<attached_file "));
            assert!(!content.contains("Attached image omitted"));
            assert_eq!(images.len(), 1);
            assert_eq!(images[0].id, "att-img-1");
            assert_eq!(images[0].bytes, vec![1, 2, 3, 4]);
        }
        other => panic!("expected User, got {other:?}"),
    }
    match &vision_msgs[1] {
        InferenceMessage::User { content, images } => {
            assert_eq!(content, "");
            assert_eq!(images.len(), 1);
        }
        other => panic!("expected User, got {other:?}"),
    }

    // Text-only weights: omits image bitmaps and inserts short plain placeholder note.
    let text_only_msgs = AttachmentPrompt::inject_into_messages(&msgs, &[], 8192, false);
    match &text_only_msgs[0] {
        InferenceMessage::User { content, images } => {
            assert!(images.is_empty());
            assert!(content.contains(
                "[Attached image omitted: diagram.png (current weights do not support vision)]"
            ));
            assert!(content.contains("<attached_file "));
        }
        other => panic!("expected User, got {other:?}"),
    }
    match &text_only_msgs[1] {
        InferenceMessage::User { content, images } => {
            assert!(images.is_empty());
            assert_eq!(
                content,
                "[Attached image omitted: diagram.png (current weights do not support vision)]"
            );
        }
        other => panic!("expected User, got {other:?}"),
    }
}
