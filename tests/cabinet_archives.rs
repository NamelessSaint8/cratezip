use cratezip::{Format, extract, inspect, test};
use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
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
        assert_eq!(
            cratezip::test_with_password(&archive, Some(b"fixture"))
                .unwrap_err()
                .to_string(),
            "CAB does not use passwords"
        );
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

#[test]
fn invalid_cabinet_folder_reference_and_checksum_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("invalid.cab");
    let output = dir.path().join("out");
    let original = cabinet(cab::CompressionType::None, b"synthetic checksummed payload");
    let table = u32::from_le_bytes(original[16..20].try_into().unwrap()) as usize;
    let block = u32::from_le_bytes(original[36..40].try_into().unwrap()) as usize;
    let mut invalid_folder = original.clone();
    invalid_folder[table + 8..table + 10].copy_from_slice(&1u16.to_le_bytes());
    fs::write(&archive, invalid_folder).unwrap();
    assert!(format!("{:#}", test(&archive).unwrap_err()).contains("Invalid CAB folder index"));
    assert!(extract(&archive, &output).is_err());
    assert!(!output.exists());

    let mut invalid_checksum = original;
    assert_ne!(&invalid_checksum[block..block + 4], &[0; 4]);
    invalid_checksum[block + 8] ^= 1;
    fs::write(&archive, invalid_checksum).unwrap();
    assert!(format!("{:#}", test(&archive).unwrap_err()).contains("CAB block checksum mismatch"));
    assert!(extract(&archive, &output).is_err());
    assert!(!output.exists());
}

#[test]
fn invalid_cabinet_tables_and_frames_leave_no_output() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("invalid.cab");
    let output = dir.path().join("out");
    let payload = b"stored fixture";
    let original = cabinet(cab::CompressionType::None, payload);
    let table = u32::from_le_bytes(original[16..20].try_into().unwrap()) as usize;
    let block = u32::from_le_bytes(original[36..40].try_into().unwrap()) as usize;
    for (offset, value, message) in [
        (
            16,
            0_u32.to_le_bytes().to_vec(),
            "Invalid CAB file table offset",
        ),
        (
            28,
            3_u16.to_le_bytes().to_vec(),
            "Truncated CAB member table",
        ),
        (36, 0_u32.to_le_bytes().to_vec(), "Invalid CAB data offset"),
        (
            40,
            100_u16.to_le_bytes().to_vec(),
            "Overlapping or truncated CAB blocks",
        ),
        (
            42,
            0x1a03_u16.to_le_bytes().to_vec(),
            "Unsupported CAB compression method 0x1a03",
        ),
        (
            table + 14,
            0x10_u16.to_le_bytes().to_vec(),
            "CAB directory records are unsupported",
        ),
        (block - 1, vec![b'x'], "CAB name is too long or truncated"),
        (
            block + 4,
            0_u16.to_le_bytes().to_vec(),
            "Invalid CAB block size",
        ),
        (
            block + 6,
            (payload.len() as u16 + 1).to_le_bytes().to_vec(),
            "Invalid stored CAB block size",
        ),
    ] {
        let mut bytes = original.clone();
        bytes[offset..offset + value.len()].copy_from_slice(&value);
        fs::write(&archive, bytes).unwrap();
        let error = extract(&archive, &output).unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
        assert!(!output.exists());
    }
}

#[test]
fn mszip_rejects_a_frame_with_a_mismatched_decoded_length() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("invalid.cab");
    let output = dir.path().join("out");
    let payload = b"MSZIP fixture";
    let mut bytes = cabinet(cab::CompressionType::MsZip, payload);
    let block = u32::from_le_bytes(bytes[36..40].try_into().unwrap()) as usize;
    bytes[block..block + 4].fill(0); // The optional checksum is absent in this fixture.
    bytes[block + 6..block + 8].copy_from_slice(&(payload.len() as u16 + 1).to_le_bytes());
    fs::write(&archive, bytes).unwrap();
    let error = extract(&archive, &output).unwrap_err();
    assert!(
        format!("{error:#}").contains("Invalid MSZIP frame"),
        "{error:#}"
    );
    assert!(!output.exists());
}

#[test]
fn cabinet_members_can_share_a_folder_range() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("shared.cab");
    let output = dir.path().join("out");
    let payload = b"shared cabinet bytes";
    let mut bytes = cabinet(cab::CompressionType::None, payload);
    let table = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
    let second = table + 16 + b"nested/payload.txt\0".len();
    bytes[second..second + 4].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes[second + 4..second + 8].fill(0);
    fs::write(&archive, bytes).unwrap();
    assert_eq!(extract(&archive, &output).unwrap(), 2);
    for member in ["nested/payload.txt", "empty.txt"] {
        assert_eq!(fs::read(output.join(member)).unwrap(), payload);
    }
}

#[test]
fn quantum_cabinet_keeps_history_across_frames() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("quantum.cab");
    let output = dir.path().join("output");
    // Generated from deterministic bytes with ms-cabinet 0.1.5, window 18,
    // level 7. Independently tested and extracted with 7-Zip 26.06.
    fs::write(
        &archive,
        include_bytes!("fixtures/cab-quantum-multiframe.cab"),
    )
    .unwrap();
    assert_eq!(test(&archive).unwrap(), 2);
    assert_eq!(extract(&archive, &output).unwrap(), 2);
    let expected: Vec<u8> = (0..122911_u32)
        .map(|i| (i ^ (i / 211) ^ (i / 9029)) as u8)
        .collect();
    assert_eq!(
        fs::read(output.join("first.bin")).unwrap(),
        &expected[..42000]
    );
    assert_eq!(
        fs::read(output.join("second.bin")).unwrap(),
        &expected[42000..]
    );
}

#[test]
fn split_mszip_frame_opens_from_either_volume() {
    let lab = tempfile::tempdir().unwrap();
    let data = b"split MSZIP cabinet".repeat(700);
    let original = cabinet(cab::CompressionType::MsZip, &data);
    let folder = u32::from_le_bytes(original[36..40].try_into().unwrap()) as usize;
    let packed = &original[folder + 8..];
    let split = packed.len() / 2;
    let reserved = b"cab";
    let make_part = |index: u16, fragment: &[u8], plain: u16, name: &[u8]| {
        let mut part = original[..36].to_vec();
        part[28..30].copy_from_slice(&1u16.to_le_bytes());
        part[30..32].copy_from_slice(&((2 - index) | 4).to_le_bytes());
        part[32..34].copy_from_slice(&42u16.to_le_bytes());
        part[34..36].copy_from_slice(&index.to_le_bytes());
        part.extend_from_slice(&[0, 0, 0, reserved.len() as u8]);
        part.extend_from_slice(name);
        part.extend_from_slice(b"\0Disk\0");
        let folder_at = part.len();
        part.extend_from_slice(&original[36..44]);
        let table = part.len() as u32;
        part[16..20].copy_from_slice(&table.to_le_bytes());
        let mut member = original[44..60].to_vec();
        member[8..10].copy_from_slice(&(0xfffe - index).to_le_bytes());
        part.extend(member);
        part.extend_from_slice(b"nested/payload.txt\0");
        let data_at = part.len() as u32;
        part[folder_at..folder_at + 4].copy_from_slice(&data_at.to_le_bytes());
        part.extend_from_slice(&[0; 4]);
        part.extend_from_slice(&(fragment.len() as u16).to_le_bytes());
        part.extend_from_slice(&plain.to_le_bytes());
        part.extend_from_slice(reserved);
        part.extend_from_slice(fragment);
        let length = part.len() as u32;
        part[8..12].copy_from_slice(&length.to_le_bytes());
        part
    };
    let first = lab.path().join("first.cab");
    let second = lab.path().join("second.cab");
    fs::write(&first, make_part(0, &packed[..split], 0, b"second.cab")).unwrap();
    fs::write(
        &second,
        make_part(1, &packed[split..], data.len() as u16, b"first.cab"),
    )
    .unwrap();

    for (index, part) in [&first, &second].into_iter().enumerate() {
        assert_eq!(inspect(part).unwrap().volumes, 2);
        let output = lab.path().join(format!("out{index}"));
        assert_eq!(extract(part, &output).unwrap(), 1);
        assert_eq!(fs::read(output.join("nested/payload.txt")).unwrap(), data);
    }
    let missing = lab.path().join("missing-part-output");
    verify_split_cabinet_rejections(&first, &second, &missing);
}

fn verify_split_cabinet_rejections(first: &Path, neighbor: &Path, output: &Path) {
    let original = fs::read(neighbor).unwrap();
    let table = u32::from_le_bytes(original[16..20].try_into().unwrap()) as usize;
    for (offset, replacement, message) in [
        (
            32,
            43_u16,
            "CAB neighbor does not belong to the selected set",
        ),
        (
            table - 2,
            0,
            "CAB folder compression changed between volumes",
        ),
        (table + 8, 0, "CAB folder continuation does not match"),
    ] {
        let mut bytes = original.clone();
        bytes[offset..offset + 2].copy_from_slice(&replacement.to_le_bytes());
        fs::write(neighbor, bytes).unwrap();
        let error = extract(first, output).unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
        assert!(!output.exists());
    }
    fs::remove_file(neighbor).unwrap();
    let error = extract(first, output).unwrap_err();
    assert!(
        format!("{error:#}").contains("Missing CAB volume"),
        "{error:#}"
    );
    assert!(!output.exists());
    fs::create_dir(neighbor).unwrap();
    let error = extract(first, output).unwrap_err();
    assert!(
        format!("{error:#}").contains("Invalid or ambiguous CAB volume"),
        "{error:#}"
    );
    assert!(!output.exists());
}
