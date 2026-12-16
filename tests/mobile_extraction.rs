use seven_rust::{create, extract_with_output_limit};

#[test]
fn output_limit_is_shared_across_members_and_failure_leaves_no_staging() {
    let lab = tempfile::tempdir().unwrap();
    let first = lab.path().join("first.txt");
    let second = lab.path().join("second.txt");
    std::fs::write(&first, b"abc").unwrap();
    std::fs::write(&second, b"defg").unwrap();
    let archive = lab.path().join("fixture.zip");
    create(&[first, second], &archive).unwrap();

    let rejected = lab.path().join("rejected");
    let error = extract_with_output_limit(&archive, &rejected, Default::default(), 6).unwrap_err();
    assert!(format!("{error:#}").contains("output size limit"));
    assert!(!rejected.exists());
    assert!(lab.path().read_dir().unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".seven-extract-")
    }));

    let accepted = lab.path().join("accepted");
    let report = extract_with_output_limit(&archive, &accepted, Default::default(), 7).unwrap();
    assert_eq!(report.entries, 2);
    assert_eq!(std::fs::read(accepted.join("first.txt")).unwrap(), b"abc");
    assert_eq!(std::fs::read(accepted.join("second.txt")).unwrap(), b"defg");
}

#[test]
fn bounded_extraction_rejects_directory_trees_beyond_the_depth_limit() {
    use std::io::Write;
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path().join("deep.zip");
    let file = std::fs::File::create(&path).unwrap();
    let mut archive = zip::ZipWriter::new(file);
    let member = "nested/".repeat(64) + "file.txt";
    archive
        .start_file(member, zip::write::SimpleFileOptions::default())
        .unwrap();
    archive.write_all(b"content").unwrap();
    archive.finish().unwrap();

    let output = lab.path().join("failed");
    let error = extract_with_output_limit(&path, &output, Default::default(), 1024).unwrap_err();
    assert!(format!("{error:#}").contains("directory depth limit"));
    assert!(!output.exists());
}
