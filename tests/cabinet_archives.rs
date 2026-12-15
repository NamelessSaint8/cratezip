use seven_rust::{Format, extract, inspect, test};
use std::{
    fs,
    io::{Cursor, Write},
    process::Command,
};

fn cabinet(method: cab::CompressionType, data: &[u8]) -> Vec<u8> {
    let mut builder = cab::CabinetBuilder::new();
    let folder = builder.add_folder(method);
    folder.add_file("nested/payload.txt");
    folder.add_file("empty.txt");
    let mut output = builder.build(Cursor::new(Vec::new())).unwrap();
    output
        .next_file()
        .unwrap()
        .unwrap()
        .write_all(data)
        .unwrap();
    assert!(output.next_file().unwrap().is_some());
    output.finish().unwrap().into_inner()
}

#[test]
fn stored_and_mszip_cabinets_list_test_and_extract() {
    let dir = tempfile::tempdir().unwrap();
    let data = b"synthetic CAB payload\n".repeat(2200);
    for (index, method) in [cab::CompressionType::None, cab::CompressionType::MsZip]
        .into_iter()
        .enumerate()
    {
        let archive = dir.path().join(format!("fixture{index}.cab"));
        let out = dir.path().join(format!("out{index}"));
        fs::write(&archive, cabinet(method, &data)).unwrap();
        let info = inspect(&archive).unwrap();
        assert_eq!(info.format, Format::Cabinet);
        assert_eq!(info.entries.len(), 2);
        assert_eq!(test(&archive).unwrap(), 2);
        assert_eq!(extract(&archive, &out).unwrap(), 2);
        assert_eq!(fs::read(out.join("nested/payload.txt")).unwrap(), data);
        assert!(fs::read(out.join("empty.txt")).unwrap().is_empty());
        if let Some(reference) = std::env::var_os("CAB_REFERENCE_7ZZ") {
            let result = Command::new(reference)
                .arg("t")
                .arg(&archive)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
}

#[test]
fn truncated_cabinet_does_not_publish_any_output() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("truncated.cab");
    let out = dir.path().join("out");
    let mut bytes = cabinet(cab::CompressionType::MsZip, b"synthetic data");
    bytes.pop();
    fs::write(&archive, bytes).unwrap();
    assert!(test(&archive).is_err());
    assert!(extract(&archive, &out).is_err());
    assert!(!out.exists());
}
