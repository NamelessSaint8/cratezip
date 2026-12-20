//! Shared newc/CRC fixture encoding for CPIO and initramfs acceptance tests.

pub struct Member<'a> {
    pub mode: u16,
    pub links: u16,
    pub name: &'a str,
    pub bytes: &'a [u8],
}

impl<'a> Member<'a> {
    pub fn new(mode: u16, name: &'a str, bytes: &'a [u8]) -> Self {
        Self {
            mode,
            links: 1,
            name,
            bytes,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Newc {
    pub crc: bool,
    pub inode: u64,
}

impl Newc {
    pub fn append(self, output: &mut Vec<u8>, member: Member<'_>) -> usize {
        output.extend(if self.crc { b"070702" } else { b"070701" });
        let sum = if self.crc {
            member.bytes.iter().map(|&b| u64::from(b)).sum()
        } else {
            0
        };
        for field in [
            self.inode,
            u64::from(member.mode),
            0,
            0,
            u64::from(member.links),
            0,
            member.bytes.len() as u64,
            0,
            0,
            0,
            0,
            member.name.len() as u64 + 1,
            sum,
        ] {
            output.extend(format!("{field:08x}").as_bytes());
        }
        output.extend(member.name.as_bytes());
        output.push(0);
        output.resize(output.len().next_multiple_of(4), 0);
        let payload_position = output.len();
        output.extend(member.bytes);
        output.resize(output.len().next_multiple_of(4), 0);
        payload_position
    }
}
