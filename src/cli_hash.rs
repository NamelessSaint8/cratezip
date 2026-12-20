use anyhow::{Result, ensure};
use sha2::Digest as _;
use sha3::Digest as DigestV11;
use std::{
    fmt::Write as _,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

pub const NAMES: &[&str] = &[
    "CRC32", "CRC64", "SHA256", "SHA1", "BLAKE2sp", "MD5", "XXH64", "SHA384", "SHA512", "SHA3-256",
];
const CRC64: crc::Crc<u64> = crc::Crc::<u64>::new(&crc::CRC_64_XZ);

#[derive(Clone, Copy, Default)]
pub enum Methods {
    #[default]
    Crc32,
    One(usize),
    All,
}

impl Methods {
    pub fn parse(name: &str) -> Result<Self> {
        match name {
            "" => Ok(Self::Crc32),
            "*" => Ok(Self::All),
            name => NAMES
                .iter()
                .position(|candidate| candidate.eq_ignore_ascii_case(name))
                .map(Self::One)
                .ok_or_else(|| anyhow::anyhow!("Unknown hash method")),
        }
    }

    fn indexes(self) -> std::ops::Range<usize> {
        match self {
            Self::Crc32 => 0..1,
            Self::All => 0..NAMES.len(),
            Self::One(index) => index..index + 1,
        }
    }
}

enum Hasher {
    Crc32(crc32fast::Hasher),
    Crc64(crc::Digest<'static, u64>),
    Sha256(sha2::Sha256),
    Sha1(burnout_wim::sha1::Sha1),
    Blake2sp(Box<blake2s_simd::blake2sp::State>),
    Md5(md5::Md5),
    Xxh64(xxhash_rust::xxh64::Xxh64),
    Sha384(sha2::Sha384),
    Sha512(sha2::Sha512),
    Sha3(sha3::Sha3_256),
}

impl Hasher {
    fn new(index: usize) -> Self {
        match index {
            0 => Self::Crc32(crc32fast::Hasher::new()),
            1 => Self::Crc64(CRC64.digest()),
            2 => Self::Sha256(sha2::Sha256::new()),
            3 => Self::Sha1(burnout_wim::sha1::Sha1::new()),
            4 => Self::Blake2sp(Box::default()),
            5 => Self::Md5(md5::Md5::new()),
            6 => Self::Xxh64(xxhash_rust::xxh64::Xxh64::new(0)),
            7 => Self::Sha384(sha2::Sha384::new()),
            8 => Self::Sha512(sha2::Sha512::new()),
            9 => Self::Sha3(sha3::Sha3_256::new()),
            _ => unreachable!("hash indices come from the supported method list"),
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Crc32(state) => state.update(bytes),
            Self::Crc64(state) => state.update(bytes),
            Self::Sha256(state) => state.update(bytes),
            Self::Sha1(state) => state.update(bytes),
            Self::Blake2sp(state) => {
                state.update(bytes);
            }
            Self::Md5(state) => state.update(bytes),
            Self::Xxh64(state) => state.update(bytes),
            Self::Sha384(state) => state.update(bytes),
            Self::Sha512(state) => state.update(bytes),
            Self::Sha3(state) => state.update(bytes),
        }
    }

    fn finish(self) -> String {
        match self {
            Self::Crc32(state) => format!("{:08X}", state.finalize()),
            Self::Crc64(state) => format!("{:016X}", state.finalize()),
            Self::Sha256(state) => hex(&state.finalize()),
            Self::Sha1(state) => hex(&state.finish()),
            Self::Blake2sp(state) => hex(state.finalize().as_bytes()),
            Self::Md5(state) => hex(&state.finalize()),
            Self::Xxh64(state) => format!("{:016X}", state.digest()),
            Self::Sha384(state) => hex(&state.finalize()),
            Self::Sha512(state) => hex(&state.finalize()),
            Self::Sha3(state) => hex(&state.finalize()),
        }
    }
}

pub fn files(paths: &[PathBuf], methods: Methods, out: &mut impl std::io::Write) -> Result<()> {
    let mut buffer = [0; 64 * 1024];
    for path in paths {
        let hashes = hash_file(path, methods, &mut buffer)?;
        for (index, hasher) in methods.indexes().zip(hashes) {
            if matches!(methods, Methods::All) {
                writeln!(
                    out,
                    "{}  {}  {}",
                    hasher.finish(),
                    NAMES[index],
                    path.display()
                )?;
            } else {
                writeln!(out, "{}  {}", hasher.finish(), path.display())?;
            }
        }
    }
    Ok(())
}

fn hash_file(path: &Path, methods: Methods, buffer: &mut [u8]) -> Result<Vec<Hasher>> {
    let mut file = File::open(path)?;
    ensure!(file.metadata()?.is_file(), "Choose a regular file to hash");
    let mut hashers: Vec<_> = methods.indexes().map(Hasher::new).collect();
    loop {
        let count = file.read(buffer)?;
        if count == 0 {
            break;
        }
        for hasher in &mut hashers {
            hasher.update(&buffer[..count]);
        }
    }
    Ok(hashers)
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(text, "{byte:02x}").expect("writing to a String cannot fail");
    }
    text
}
