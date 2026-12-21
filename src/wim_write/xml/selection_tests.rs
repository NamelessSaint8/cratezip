use super::*;

fn stats(files: usize) -> ImageStats {
    ImageStats {
        files,
        dirs: 1,
        bytes: 4,
        hard_link_bytes: 0,
    }
}

#[test]
fn retained_images_preserve_xml_event_order_and_append_new_images() {
    let xml = r#"<WIM><IMAGE INDEX="3" CUSTOM="kept"><FILECOUNT>9</FILECOUNT></IMAGE><IMAGE INDEX="2"><NAME>removed</NAME></IMAGE><IMAGE INDEX="1"><NAME>first</NAME><FILECOUNT>9</FILECOUNT></IMAGE></WIM>"#;
    let retained = [(Some(1), stats(1)), (Some(3), stats(3))];
    let expected = r#"<WIM><IMAGE INDEX="2" CUSTOM="kept"><FILECOUNT>3</FILECOUNT></IMAGE><IMAGE INDEX="1"><NAME>first</NAME><FILECOUNT>1</FILECOUNT></IMAGE></WIM>"#;
    assert_eq!(update_xml(xml, 0, &retained).unwrap(), expected);

    let appended = [(Some(1), stats(1)), (Some(3), stats(3)), (None, stats(7))];
    let updated = update_xml(xml, 0, &appended).unwrap();
    let new_image = updated
        .strip_prefix(expected.strip_suffix("</WIM>").unwrap())
        .unwrap();
    assert!(new_image.starts_with(
        r#"<IMAGE INDEX="3"><NAME>3</NAME><DIRCOUNT>1</DIRCOUNT><FILECOUNT>7</FILECOUNT>"#
    ));
    assert!(new_image.ends_with("</IMAGE></WIM>"));
}

#[test]
fn missing_and_duplicate_removed_images_keep_their_diagnostics() {
    let retained = [(Some(1), stats(1))];
    let repeated = r#"<WIM><IMAGE INDEX="2"><NAME>removed</NAME></IMAGE><IMAGE INDEX="2"><NAME>duplicate</NAME></IMAGE></WIM>"#;
    assert_eq!(
        update_xml(repeated, 0, &retained).unwrap_err().to_string(),
        "Duplicate WIM XML image index"
    );
    let missing = r#"<WIM><IMAGE INDEX="2"><NAME>removed</NAME></IMAGE></WIM>"#;
    assert_eq!(
        update_xml(missing, 0, &retained).unwrap_err().to_string(),
        "Incomplete WIM XML"
    );
}
