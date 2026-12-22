use anyhow::{Result, ensure};
use sha2::Digest as _;
use sha3::Digest as DigestV11;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

type Algorithm = (&'static str, fn() -> Hasher);
const DEFAULT_ALGORITHM: Algorithm = ("CRC32", || Hasher::Crc32(crc32fast::Hasher::new()));
const ALGORITHMS: &[Algorithm] = &[
    DEFAULT_ALGORITHM,
    ("CRC64", || Hasher::Crc64(CRC64.digest())),
    ("SHA256", || Hasher::Sha2(Box::new(sha2::Sha256::new()))),
    ("SHA1", || Hasher::Sha1(burnout_wim::sha1::Sha1::new())),
    ("BLAKE2sp", || Hasher::Blake2sp(Box::default())),
    ("MD5", || Hasher::DigestV11(Box::new(md5::Md5::new()))),
    ("XXH64", || Hasher::Xxh64(xxhash_rust::xxh64::Xxh64::new(0))),
    ("SHA384", || Hasher::Sha2(Box::new(sha2::Sha384::new()))),
    ("SHA512", || Hasher::Sha2(Box::new(sha2::Sha512::new()))),
    ("SHA3-256", || {
        Hasher::DigestV11(Box::new(sha3::Sha3_256::new()))
    }),
];
const CRC64: crc::Crc<u64> = crc::Crc::<u64>::new(&crc::CRC_64_XZ);

pub fn names() -> String {
    ALGORITHMS
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Clone, Copy)]
pub struct Methods(&'static [Algorithm]);

impl Default for Methods {
    fn default() -> Self {
        Self(std::slice::from_ref(&DEFAULT_ALGORITHM))
    }
}

impl Methods {
    pub fn parse(name: &str) -> Result<Self> {
        match name {
            "" => Ok(Self::default()),
            "*" => Ok(Self(ALGORITHMS)),
            name => ALGORITHMS
                .iter()
                .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
                .map(|algorithm| Self(std::slice::from_ref(algorithm)))
                .ok_or_else(|| anyhow::anyhow!("Unknown hash method")),
        }
    }
}

enum Hasher {
    Crc32(crc32fast::Hasher),
    Crc64(crc::Digest<'static, u64>),
    Sha2(Box<dyn sha2::digest::DynDigest>),
    Sha1(burnout_wim::sha1::Sha1),
    Blake2sp(Box<blake2s_simd::blake2sp::State>),
    DigestV11(Box<dyn sha3::digest::DynDigest>),
    Xxh64(xxhash_rust::xxh64::Xxh64),
}

impl Hasher {
    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Crc32(state) => state.update(bytes),
            Self::Crc64(state) => state.update(bytes),
            Self::Sha2(state) => state.update(bytes),
            Self::Sha1(state) => state.update(bytes),
            Self::Blake2sp(state) => {
                state.update(bytes);
            }
            Self::DigestV11(state) => state.update(bytes),
            Self::Xxh64(state) => state.update(bytes),
        }
    }

    fn finish(self) -> String {
        match self {
            Self::Crc32(state) => format!("{:08X}", state.finalize()),
            Self::Crc64(state) => format!("{:016X}", state.finalize()),
            Self::Sha2(state) => hex(&state.finalize()),
            Self::Sha1(state) => hex(&state.finish()),
            Self::Blake2sp(state) => hex(state.finalize().as_bytes()),
            Self::DigestV11(state) => hex(&state.finalize()),
            Self::Xxh64(state) => format!("{:016X}", state.digest()),
        }
    }
}

pub fn files(paths: &[PathBuf], methods: Methods, out: &mut impl std::io::Write) -> Result<()> {
    let mut buffer = [0; 64 * 1024];
    for path in paths {
        let hashes = hash_file(path, methods, &mut buffer)?;
        for ((name, _), hasher) in methods.0.iter().zip(hashes) {
            if methods.0.len() > 1 {
                writeln!(out, "{}  {}  {}", hasher.finish(), name, path.display())?;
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
    let mut hashers: Vec<_> = methods.0.iter().map(|(_, new)| new()).collect();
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
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0xf)]));
    }
    text
}
