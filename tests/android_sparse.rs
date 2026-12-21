use cratezip::{Format, extract, extract_with_output_limit, inspect, test};
use std::fs;

const BLOCK: usize = 4096;

fn chunk(bytes: &mut Vec<u8>, kind: u16, blocks: u32, payload: &[u8]) {
    bytes.extend(kind.to_le_bytes());
    bytes.extend([0; 2]);
    bytes.extend(blocks.to_le_bytes());
    bytes.extend((16 + payload.len() as u32).to_le_bytes());
    bytes.extend([0; 4]);
    bytes.extend(payload);
}

fn fixture() -> (Vec<u8>, Vec<u8>) {
    let raw: Vec<_> = (0..BLOCK).map(|index| (index % 251) as u8).collect();
    let pattern = [0x32, 0x09, 0xf2, 0x41];
    let mut image = raw.clone();
    image.extend(pattern.repeat(BLOCK / 4));
    image.extend([0; BLOCK]);

    let mut sparse = 0xed26_ff3a_u32.to_le_bytes().to_vec();
    for field in [1_u16, 0, 32, 16] {
        sparse.extend(field.to_le_bytes());
    }
    for field in [BLOCK as u32, 3, 5, crc32fast::hash(&image)] {
        sparse.extend(field.to_le_bytes());
    }
    sparse.extend([0; 4]);
    chunk(&mut sparse, 0xcac1, 1, &raw);
    chunk(&mut sparse, 0xcac4, 0, &crc32fast::hash(&raw).to_le_bytes());
    chunk(&mut sparse, 0xcac2, 1, &pattern);
    chunk(&mut sparse, 0xcac3, 1, &[]);
    chunk(
        &mut sparse,
        0xcac4,
        0,
        &crc32fast::hash(&image).to_le_bytes(),
    );
    (sparse, image)
}

#[test]
fn expands_android_sparse_images_and_checks_output_limits() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("system.simg");
    let destination = directory.path().join("out");
    let (sparse, image) = fixture();
    fs::write(&source, sparse).unwrap();

    let listing = inspect(&source).unwrap();
    assert_eq!(listing.format, Format::AndroidSparse);
    assert_eq!(listing.entries[0].name, "system.img");
    assert_eq!(listing.entries[0].size, image.len() as u64);
    assert_eq!(test(&source).unwrap(), 1);
    assert_eq!(
        cratezip::test_with_password(&source, Some(b"fixture"))
            .unwrap_err()
            .to_string(),
        "Android sparse images do not use passwords"
    );
    assert!(
        extract_with_output_limit(&source, &destination, Default::default(), BLOCK as u64).is_err()
    );
    assert!(!destination.exists());
    assert_eq!(extract(&source, &destination).unwrap(), 1);
    assert_eq!(fs::read(destination.join("system.img")).unwrap(), image);
}

#[test]
fn rejects_truncated_chunks_and_incorrect_checksums_before_publication() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("system.simg");
    let destination = directory.path().join("out");
    let (sparse, _) = fixture();
    let mut corrupt = sparse.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    let mut wrong_image_crc = sparse.clone();
    wrong_image_crc[24] ^= 1;
    let mut short_image = sparse.clone();
    short_image[16] = 2;
    for corrupt in [
        corrupt,
        wrong_image_crc,
        short_image,
        sparse[..sparse.len() - 1].to_vec(),
    ] {
        fs::write(&source, corrupt).unwrap();
        assert!(test(&source).is_err());
        assert!(extract(&source, &destination).is_err());
        assert!(!destination.exists());
    }
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}
