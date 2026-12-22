use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::time::Instant;

use burnout_layout::bcd::{store_bytes, BcdDrive, Device, Firmware};
use burnout_layout::gpt::{gpt, GptPartition, BASIC_DATA, EFI_SYSTEM};
use burnout_layout::ntfs::{format, NtfsOptions, CLUSTER};
use burnout_layout::{copy_to_fat32, format_fat32, Fat32Options, MemorySource};
use burnout_wim::{Arch, Edition, Metadata};

use super::{err, TreeLayout, WimSource};

const SECTOR: u64 = 512;
const MIB: u64 = 1024 * 1024;
const ESP_START: u64 = 2048;
const ESP_SECTORS: u64 = 300 * 2048;
const TIME: u64 = 134_070_000_000_000_000;

pub(super) struct DiskImage<'a> {
    path: &'a str,
    bytes: u64,
    start: u64,
    partition: u64,
    boot: Option<BootIds>,
}

impl<'a> DiskImage<'a> {
    pub(super) fn new(path: &'a str, gib: u64, edition: usize) -> Result<Self, String> {
        let start_mib = std::env::var("WIM_NTFS_START_MIB")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(1);
        let start = start_mib
            .checked_mul(2048)
            .ok_or("partition start is too large")?;
        let bytes = gib
            .checked_mul(1024 * MIB)
            .ok_or("disk size is too large")?;
        // The last MiB stays free for the GPT backup.
        let reserved = start_mib
            .checked_add(1)
            .and_then(|mib| mib.checked_mul(MIB))
            .ok_or("partition start is too large")?;
        let partition = bytes
            .checked_sub(reserved)
            .filter(|&bytes| bytes > 0)
            .ok_or("disk leaves no room for NTFS")?;
        let to_go = std::env::var("WIM_NTFS_TO_GO").is_ok();
        if to_go && start < ESP_START + ESP_SECTORS {
            return Err("WIM_NTFS_START_MIB leaves no room for the EFI partition".into());
        }
        u32::try_from(start).map_err(|_| "NTFS start does not fit its boot sector")?;
        if !to_go {
            u32::try_from(partition / SECTOR).map_err(|_| "partition does not fit MBR")?;
        }
        Ok(Self {
            path,
            bytes,
            start,
            partition,
            boot: to_go.then(|| BootIds::new(&format!("{path}/{edition}"))),
        })
    }

    pub(super) fn write_ntfs(
        &self,
        layout: &TreeLayout,
        input: &mut WimSource<impl Read + Seek>,
        timer: Instant,
    ) -> Result<u64, String> {
        let formatted = format(
            self.partition,
            self.start as u32,
            &NtfsOptions {
                sector_bytes: SECTOR as u32,
                label: "WINDOWS".into(),
                serial: 0x5EED_0000_B0B0_0001,
                time: TIME,
            },
            &layout.files,
            layout.security,
        )?;
        println!(
            "laid out in {:.1} s, {} clusters used",
            timer.elapsed().as_secs_f64(),
            formatted.first_free_cluster
        );
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(self.path)
            .map_err(err)?;
        file.set_len(self.bytes).map_err(err)?;
        let mut out = BufWriter::with_capacity(8 << 20, file);
        self.write_mbr(&mut out)?;
        let base = self.start * SECTOR;
        for (at, bytes) in &formatted.writes {
            write_at(&mut out, base + at, bytes)?;
        }
        let mut written = 0u64;
        for fill in &layout.fills {
            let run = match fill.stream {
                None => formatted.placements[fill.file],
                Some(stream) => formatted.stream_placements[fill.file][stream],
            }
            .ok_or("a stream with bytes has no run")?;
            out.seek(SeekFrom::Start(base + run.lcn.unwrap() * CLUSTER))
                .map_err(err)?;
            written += input.copy(&fill.hash, &mut out)?;
        }
        out.flush().map_err(err)?;
        Ok(written)
    }

    fn write_mbr(&self, out: &mut impl Write) -> Result<(), String> {
        let mut mbr = [0; 512];
        mbr[450] = 0x07;
        mbr[454..458].copy_from_slice(&(self.start as u32).to_le_bytes());
        mbr[458..462].copy_from_slice(&((self.partition / SECTOR) as u32).to_le_bytes());
        mbr[510..512].copy_from_slice(&[0x55, 0xAA]);
        out.write_all(&mbr).map_err(err)
    }

    pub(super) fn write_efi(
        &self,
        edition: &Edition,
        tree: &Metadata,
        input: &mut WimSource<impl Read + Seek>,
    ) -> Result<(), String> {
        let Some(ids) = &self.boot else { return Ok(()) };
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.path)
            .map_err(err)?;
        self.write_gpt(&mut file, ids)?;
        let (mut boot, count) = boot_files(edition, tree, input)?;
        boot.add_file("EFI/Microsoft/Boot/BCD", ids.store(edition)?)
            .map_err(err)?;
        let target = burnout_core::FileTarget::new(file, SECTOR as u32).map_err(err)?;
        let mut esp = burnout_core::Window::new(target, ESP_START * SECTOR, ESP_SECTORS * SECTOR)
            .map_err(err)?;
        format_fat32(
            &mut esp,
            &Fat32Options {
                label: "SYSTEM".into(),
                serial: u32::from_le_bytes(ids.disk[..4].try_into().unwrap()),
                first_sector: ESP_START as u32,
            },
        )
        .map_err(err)?;
        copy_to_fat32(&mut esp, &boot).map_err(err)?;
        println!("to go: a GPT, and {count} boot files and the BCD store on the EFI partition");
        Ok(())
    }

    fn write_gpt(&self, file: &mut File, ids: &BootIds) -> Result<(), String> {
        let table = gpt(
            self.bytes / SECTOR,
            SECTOR as u32,
            ids.disk,
            &[
                GptPartition {
                    kind: EFI_SYSTEM,
                    id: ids.esp,
                    first: ESP_START,
                    last: ESP_START + ESP_SECTORS - 1,
                    name: "EFI system partition".into(),
                },
                GptPartition {
                    kind: BASIC_DATA,
                    id: ids.windows,
                    first: self.start,
                    last: self.start + self.partition / SECTOR - 1,
                    name: "Windows".into(),
                },
            ],
        )?;
        write_at(file, 0, &table.head)?;
        write_at(file, table.tail_sector * SECTOR, &table.tail)?;
        file.flush().map_err(err)
    }
}

fn write_at(out: &mut (impl Write + Seek), at: u64, bytes: &[u8]) -> Result<(), String> {
    out.seek(SeekFrom::Start(at)).map_err(err)?;
    out.write_all(bytes).map_err(err)
}

struct BootIds {
    disk: [u8; 16],
    esp: [u8; 16],
    windows: [u8; 16],
    loader: [u8; 16],
    resume: [u8; 16],
}

impl BootIds {
    fn new(seed: &str) -> Self {
        let guid = |n: u8| {
            let digest = burnout_core::sha256(format!("{seed}/{n}").as_bytes());
            let mut guid: [u8; 16] = digest.as_bytes()[..16].try_into().unwrap();
            // Version 4 and RFC 4122 variant.
            guid[7] = (guid[7] & 0x0F) | 0x40;
            guid[8] = (guid[8] & 0x3F) | 0x80;
            guid
        };
        Self {
            disk: guid(1),
            esp: guid(2),
            windows: guid(3),
            loader: guid(4),
            resume: guid(5),
        }
    }

    fn store(&self, edition: &Edition) -> Result<Vec<u8>, String> {
        store_bytes(
            &BcdDrive {
                firmware: Firmware::Uefi,
                system: Device::Gpt {
                    disk: self.disk,
                    partition: self.esp,
                },
                windows: Device::Gpt {
                    disk: self.disk,
                    partition: self.windows,
                },
                loader: self.loader,
                resume: self.resume,
                description: edition.shown_name().to_string(),
                locale: if edition.default_language.is_empty() {
                    "en-US".to_string()
                } else {
                    edition.default_language.clone()
                },
            },
            TIME,
        )
    }
}

fn boot_files(
    edition: &Edition,
    tree: &Metadata,
    input: &mut WimSource<impl Read + Seek>,
) -> Result<(MemorySource, usize), String> {
    let firmware = if edition.arch == Some(Arch::Arm64) {
        "EFI/Boot/BOOTAA64.EFI"
    } else {
        "EFI/Boot/BOOTX64.EFI"
    };
    let mut boot = MemorySource::new();
    let mut count = 0;
    for entry in &tree.entries {
        let lower = entry.path.to_ascii_lowercase();
        let Some(dest) = boot_path(&lower, &entry.path) else {
            continue;
        };
        if entry.is_directory() {
            boot.add_dir(&dest).map_err(err)?;
            continue;
        }
        let bytes = input.bytes(
            entry.data_hash(),
            "a boot file names no stream",
            ESP_SECTORS * SECTOR,
        )?;
        if lower == "windows/boot/efi/bootmgfw.efi" {
            boot.add_file(firmware, bytes.clone()).map_err(err)?;
        }
        boot.add_file(&dest, bytes).map_err(err)?;
        count += 1;
    }
    Ok((boot, count))
}

fn boot_path(lower: &str, original: &str) -> Option<String> {
    for (source, dest) in [
        ("windows/boot/efi/", "EFI/Microsoft/Boot/"),
        ("windows/boot/fonts/", "EFI/Microsoft/Boot/Fonts/"),
    ] {
        if lower.starts_with(source) {
            return Some(format!("{dest}{}", &original[source.len()..]));
        }
    }
    None
}
