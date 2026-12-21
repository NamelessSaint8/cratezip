use std::fs;

use cratezip::{
    CreateEncryption, CreationOptions, Format, create, create_self_extractor, extract, inspect,
    test,
};

fn pe_stub(pe32_plus: bool) -> Vec<u8> {
    let mut data = vec![0; 1024];
    let pe = 128;
    let coff_end = pe + 24;
    let section = coff_end + 240;
    data[..2].copy_from_slice(b"MZ");
    data[60..64].copy_from_slice(&(pe as u32).to_le_bytes());
    data[pe..pe + 4].copy_from_slice(b"PE\0\0");
    data[pe + 6..pe + 8].copy_from_slice(&1_u16.to_le_bytes());
    data[pe + 20..pe + 22].copy_from_slice(&240_u16.to_le_bytes());
    let format: u16 = if pe32_plus { 0x20b } else { 0x10b };
    data[coff_end..coff_end + 2].copy_from_slice(&format.to_le_bytes());
    data[coff_end + 60..coff_end + 64].copy_from_slice(&512_u32.to_le_bytes());
    data[section + 16..section + 20].copy_from_slice(&512_u32.to_le_bytes());
    data[section + 20..section + 24].copy_from_slice(&512_u32.to_le_bytes());
    data
}

#[test]
fn sfx_writes_a_valid_archive_and_preserves_an_occupied_destination() {
    let dir = tempfile::tempdir().unwrap();
    let stub = dir.path().join("module.sfx");
    let payload = dir.path().join("document.txt");
    let output = dir.path().join("archive.exe");
    fs::write(&stub, pe_stub(true)).unwrap();
    fs::write(&payload, b"archive payload").unwrap();
    let options = CreationOptions::new(CreateEncryption::None, Default::default());
    assert_eq!(
        options
            .self_extractor(std::slice::from_ref(&payload), &output, &stub)
            .unwrap(),
        1
    );
    let legacy = dir.path().join("legacy.exe");
    assert_eq!(
        create_self_extractor(
            std::slice::from_ref(&payload),
            &legacy,
            &stub,
            CreateEncryption::None,
            Default::default()
        )
        .unwrap(),
        1
    );
    assert_eq!(test(&legacy).unwrap(), 1);
    let original = fs::read(&output).unwrap();
    assert!(original.starts_with(&pe_stub(true)));
    assert!(options.self_extractor(&[payload], &output, &stub).is_err());
    assert_eq!(fs::read(&output).unwrap(), original);
}

#[test]
fn sfx_writes_inside_a_source_folder_exclude_their_own_staging() {
    let temp = tempfile::tempdir().unwrap();
    let stub = temp.path().join("module.sfx");
    fs::write(&stub, pe_stub(true)).unwrap();
    let source = temp.path().join("source");
    fs::create_dir(&source).unwrap();
    let payload = b"source archive payload";
    fs::write(source.join("payload"), payload).unwrap();
    let archive = source.join("archive.exe");
    let options = CreationOptions::new(CreateEncryption::None, Default::default());
    assert_eq!(
        options
            .self_extractor(std::slice::from_ref(&source), &archive, &stub)
            .unwrap(),
        2
    );
    assert_eq!(fs::read_dir(&source).unwrap().count(), 2);
    assert_eq!(inspect(&archive).unwrap().entries.len(), 2);
    let output = temp.path().join("out");
    assert_eq!(extract(&archive, &output).unwrap(), 2);
    assert_eq!(fs::read(output.join("source/payload")).unwrap(), payload);
    assert_eq!(fs::read_dir(output.join("source")).unwrap().count(), 1);
}

#[test]
fn static_sfx_reads_pe32_and_pe32_plus_and_refuses_incomplete_overlay() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("sample.txt");
    let payload = b"static archive payload";
    fs::write(&input, payload).unwrap();
    let plain = dir.path().join("plain.7z");
    create(&[input], &plain).unwrap();
    let encoded = fs::read(&plain).unwrap();

    for pe32_plus in [false, true] {
        let archive = dir.path().join(format!("static-{pe32_plus}.exe"));
        let mut wrapper = pe_stub(pe32_plus);
        fs::write(&archive, &wrapper).unwrap();
        assert!(inspect(&archive).is_err());
        wrapper.extend_from_slice(&encoded);
        fs::write(&archive, &wrapper).unwrap();

        let info = inspect(&archive).unwrap();
        assert_eq!(info.format, Format::SevenZip);
        assert_eq!(info.packed_size, wrapper.len() as u64);
        assert_eq!(test(&archive).unwrap(), 1);
        let out = dir.path().join(format!("out-{pe32_plus}"));
        extract(&archive, &out).unwrap();
        assert_eq!(fs::read(out.join("sample.txt")).unwrap(), payload);

        wrapper.pop();
        fs::write(&archive, &wrapper).unwrap();
        let failed = dir.path().join("failed");
        assert!(extract(&archive, &failed).is_err());
        assert!(!failed.exists());
    }

    let archive = dir.path().join("other-overlay.exe");
    let mut wrapper = pe_stub(true);
    wrapper.extend_from_slice(b"unrelated data");
    wrapper.extend_from_slice(&encoded);
    fs::write(&archive, &wrapper).unwrap();
    assert!(inspect(&archive).is_err());
}

#[test]
fn short_cli_creates_sfx_and_rejects_incompatible_archive_type() {
    use std::process::Command;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("module.sfx"), pe_stub(true)).unwrap();
    fs::write(root.join("document.txt"), b"archive payload").unwrap();
    for name in ["archive", "explicit.exe"] {
        let output = Command::new(env!("CARGO_BIN_EXE_cratezip"))
            .current_dir(root)
            .args(["a", name, "-sfxmodule.sfx", "document.txt"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let archive = root.join(name).with_extension("exe");
        assert!(fs::read(&archive).unwrap().starts_with(&pe_stub(true)));
        let destination = root.join(format!("out-{name}"));
        extract(&archive, &destination).unwrap();
        assert_eq!(
            fs::read(destination.join("document.txt")).unwrap(),
            b"archive payload"
        );
    }
    let rejected = Command::new(env!("CARGO_BIN_EXE_cratezip"))
        .current_dir(root)
        .args(["a", "invalid", "-sfxmodule.sfx", "-tzip", "document.txt"])
        .output()
        .unwrap();
    assert_eq!(rejected.status.code(), Some(2));
    assert!(!root.join("invalid.exe").exists());
}
