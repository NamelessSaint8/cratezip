use cratezip::{
    CreateEncryption, CreationOptions, NumberedDestination, extract_with_password, inspect,
};
use std::{fs, path::Path, process::Command};

#[test]
fn creates_complete_numbered_sets_and_can_open_later_volumes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let bytes = payload(8192);
    let source = root.join("source");
    fs::write(&source, &bytes).unwrap();
    for (name, hide_names) in [("input.7z", true), ("input.zip", false)] {
        let output = root.join(format!("{name}.parts"));
        let pass = b"synthetic volume pass";
        let encryption = CreateEncryption::Password {
            password: pass,
            hide_names,
        };
        let destination = NumberedDestination {
            volume_folder: &output,
            archive_name: name,
            bytes_per_volume: 1500,
        };
        let options = CreationOptions::new(encryption, Default::default());
        let (count, volumes) = destination
            .create(std::slice::from_ref(&source), options)
            .unwrap();
        assert_eq!(count, 1);
        assert!(volumes > 2);
        assert_eq!(fs::read_dir(&output).unwrap().count(), volumes);
        assert!(
            destination
                .create(std::slice::from_ref(&source), options)
                .is_err()
        );
        if let Ok(tool) = std::env::var("CRATEZIP_REFERENCE_7ZZ") {
            let first = output.join(format!("{name}.001"));
            let result = Command::new(tool)
                .args(["t", "-psynthetic volume pass"])
                .arg(first)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        let later = output.join(format!("{name}.002"));
        assert_eq!(inspect(&later).unwrap().volumes, volumes);
        let extracted = root.join(format!("{name}-out"));
        assert!(extract_with_password(&later, &extracted, Some(b"wrong")).is_err());
        assert!(!extracted.exists());
        extract_with_password(&later, &extracted, Some(pass)).unwrap();
        assert_eq!(fs::read(extracted.join("source")).unwrap(), bytes);
    }
    let missing = root.join("not-created");
    let destination = NumberedDestination {
        volume_folder: &missing,
        archive_name: "any.7z",
        bytes_per_volume: 1,
    };
    assert!(
        destination
            .create(
                &[source],
                CreationOptions::new(CreateEncryption::None, Default::default())
            )
            .is_err()
    );
    assert!(!missing.exists());
}

#[test]
fn rejects_numbered_outputs_with_invalid_archive_names() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    fs::write(&source, b"volume fixture").unwrap();
    let output = temp.path().join("volumes");
    for name in [
        "nested/file.zip",
        "nested\\file.zip",
        "../file.zip",
        "/file.zip",
        "file.zip/",
        ".",
        "",
    ] {
        let destination = NumberedDestination {
            volume_folder: &output,
            archive_name: name,
            bytes_per_volume: 1024,
        };
        let options = CreationOptions::new(CreateEncryption::None, Default::default());
        assert!(
            destination
                .create(std::slice::from_ref(&source), options)
                .is_err(),
            "{name:?}"
        );
        assert!(!output.exists());
    }
    let unsupported = NumberedDestination {
        volume_folder: &output,
        archive_name: "archive.tar",
        bytes_per_volume: 1024,
    };
    let options = CreationOptions::new(CreateEncryption::None, Default::default());
    let error = unsupported.create(&[source], options).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Numbered split creation supports .7z and .zip"
    );
    assert!(!output.exists());
}

#[test]
fn excessive_volume_count_leaves_the_source_and_destination_intact() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.bin");
    let bytes = 4096 * 1024 + 1;
    let file = fs::File::create(&source).unwrap();
    file.set_len(bytes).unwrap();
    drop(file);
    let output = temp.path().join("volumes");
    let options = CreationOptions::new(
        CreateEncryption::None,
        cratezip::ArchiveWriteOptions {
            level: Some(0),
            ..Default::default()
        },
    );
    let destination = NumberedDestination {
        volume_folder: &output,
        archive_name: "archive.zip",
        bytes_per_volume: 1024,
    };
    let error = destination
        .create(std::slice::from_ref(&source), options)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Choose a larger volume size; at most 4096 volumes are supported"
    );
    assert!(!output.exists());
    assert_eq!(fs::metadata(&source).unwrap().len(), bytes);
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn failed_numbered_publication_discards_staged_volumes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("source");
    let bytes = payload(2048);
    fs::write(&source, &bytes).unwrap();
    let folder = root.join("volumes/.");
    let error = cratezip::create_numbered(
        std::slice::from_ref(&source),
        &folder,
        "archive.zip",
        1024,
        CreateEncryption::None,
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("Save volumes to {}", folder.display())
    );
    assert_eq!(fs::read(source).unwrap(), bytes);
    assert!(!root.join("volumes").exists());
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
}

#[test]
fn cli_accepts_a_private_password_for_numbered_writes() {
    use std::io::Write;
    use std::process::Stdio;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("source.txt"), b"private fixture").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_cratezip"))
        .current_dir(root)
        .args([
            "create-split",
            "--password-stdin",
            "--encrypt-names",
            "parts",
            "output.7z",
            "1024",
            "source.txt",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"fixture password\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let first = root.join("parts/output.7z.001");
    assert!(inspect(&first).unwrap().entries.is_empty());
    assert_eq!(
        cratezip::test_with_password(&first, Some(b"fixture password")).unwrap(),
        1
    );
}

#[path = "support/phase2.rs"]
mod phase2;

use phase2::*;

#[test]
#[ignore = "Requires pinned 7-Zip 26.06"]
fn phase2_numbered_oracle_acceptance() {
    let tool = reference_tool();
    cli_identity();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let content = payload(4096);
    fs::write(root.join("payload.bin"), &content).unwrap();
    let mut receipt = String::new();

    for (format, password) in [("7z", UNICODE_PASSWORD), ("zip", ASCII_PASSWORD)] {
        let case = NumberedOracle {
            root,
            tool: &tool,
            format,
            password,
            archive: format!("numbered.{format}"),
            content: &content,
        };
        let (local_dir, reference_dir) = case.create_sets();
        for (local, folder) in [(true, &local_dir), (false, &reference_dir)] {
            case.verify_set(local, folder, &mut receipt);
        }
        assert_eq!(fs::read(root.join("payload.bin")).unwrap(), content);
    }
    record(&receipt);
}

struct NumberedOracle<'a> {
    root: &'a Path,
    tool: &'a Path,
    format: &'a str,
    password: &'a str,
    archive: String,
    content: &'a [u8],
}

impl NumberedOracle<'_> {
    fn create_sets(&self) -> (String, String) {
        let format = self.format;
        let format_arg = format!("-t{format}");
        let password_arg = format!("-p{}", self.password);
        let encryption_arg = if format == "7z" {
            "-mhe=on"
        } else {
            "-mem=AES256"
        };
        let reference_dir = format!("upstream-{format}");
        fs::create_dir(self.root.join(&reference_dir)).unwrap();
        let reference_archive = format!("{reference_dir}/{}", self.archive);
        pass(
            &run(
                self.tool,
                self.root,
                &[
                    "a",
                    &format_arg,
                    "-mx=0",
                    "-v1500b",
                    encryption_arg,
                    &password_arg,
                    &reference_archive,
                    "payload.bin",
                ],
                None,
            ),
            "reference numbered creation",
        );
        let local_dir = format!("cratezip-{format}");
        let mut args = vec!["create-split", "--password-stdin"];
        if format == "7z" {
            args.push("--encrypt-names");
        }
        args.extend([local_dir.as_str(), &self.archive, "1500", "payload.bin"]);
        pass(
            &cli(self.root, &args, Some(self.password)),
            "CrateZip numbered creation",
        );
        (local_dir, reference_dir)
    }

    fn verify_set(&self, local: bool, folder: &str, receipt: &mut String) {
        let producer = if local { "cratezip" } else { "7zip" };
        let count = fs::read_dir(self.root.join(folder)).unwrap().count();
        assert!(count >= 3);
        let parts: Vec<_> = (1..=count)
            .map(|n| format!("{folder}/{}.{n:03}", self.archive))
            .collect();
        let before = self.part_hashes(&parts);
        let id = format!("VOL-NUMBERED-{}-{producer}", self.format);
        if local {
            self.verify_local_set(&id, &parts, receipt);
        } else {
            self.verify_reference_set(&id, &parts, receipt);
        }
        for failure in [Damage::Missing, Damage::Truncated, Damage::Occupied] {
            let failure_id = format!("{id}-{}", failure.name());
            self.verify_failure((&failure_id, failure), &parts, receipt);
        }
        assert_eq!(self.part_hashes(&parts), before);
    }

    fn part_hashes(&self, parts: &[String]) -> Vec<String> {
        parts
            .iter()
            .map(|part| file_hash(&self.root.join(part)))
            .collect()
    }

    fn verify_local_set(&self, id: &str, parts: &[String], receipt: &mut String) {
        let count = parts.len();
        let password_arg = format!("-p{}", self.password);
        let destination = format!("-o{id}-out");
        pass(
            &run(self.tool, self.root, &["t", &password_arg, &parts[0]], None),
            id,
        );
        pass(
            &run(
                self.tool,
                self.root,
                &["x", &password_arg, &destination, &parts[0]],
                None,
            ),
            id,
        );
        assert_eq!(
            fs::read(self.root.join(format!("{id}-out/payload.bin"))).unwrap(),
            self.content
        );
        self.record_part(id, (1, count), receipt);
    }

    fn verify_reference_set(&self, id: &str, parts: &[String], receipt: &mut String) {
        let count = parts.len();
        for (index, part) in parts.iter().enumerate() {
            let n = index + 1;
            let listed = cli(
                self.root,
                &["list", "--password-stdin", part],
                Some(self.password),
            );
            pass(&listed, id);
            assert!(has_text(&listed, &format!("{count} volume(s)")));
            pass(
                &cli(
                    self.root,
                    &["test", "--password-stdin", part],
                    Some(self.password),
                ),
                id,
            );
            let output = format!("{id}-{n}-out");
            pass(
                &cli(
                    self.root,
                    &["extract", "--password-stdin", part, &output],
                    Some(self.password),
                ),
                id,
            );
            assert_eq!(
                fs::read(self.root.join(output).join("payload.bin")).unwrap(),
                self.content
            );
            self.record_part(id, (n, count), receipt);
        }
    }

    fn record_part(&self, id: &str, part: (usize, usize), receipt: &mut String) {
        let (number, count) = part;
        receipt.push_str(&format!(
            "case_id={id} status=pass selected_part={number:03} parts={count} exit_status=0 payload_sha256={}\n",
            digest(self.content),
        ));
    }

    fn verify_failure(&self, case: (&str, Damage), parts: &[String], receipt: &mut String) {
        let (id, failure) = case;
        self.create_damaged_set(id, failure, parts);
        let destination = format!("{id}-out");
        let sentinel = self.root.join(&destination).join("sentinel");
        if failure == Damage::Occupied {
            fs::create_dir(self.root.join(&destination)).unwrap();
            fs::write(&sentinel, b"keep this destination").unwrap();
        }
        let selected = format!("{id}/{}.001", self.archive);
        let result = cli(
            self.root,
            &["extract", "--password-stdin", &selected, &destination],
            Some(self.password),
        );
        assert!(!result.status.success(), "{id}");
        assert!(!has_text(&result, "Extracted "));
        if failure == Damage::Occupied {
            assert_eq!(fs::read(sentinel).unwrap(), b"keep this destination");
            assert_eq!(
                fs::read_dir(self.root.join(&destination)).unwrap().count(),
                1
            );
        } else {
            assert!(!self.root.join(&destination).exists());
        }
        no_staging(self.root);
        receipt.push_str(&format!(
            "case_id={id} status=pass exit_status={} no_output_published=true\n",
            result.status.code().unwrap()
        ));
    }

    fn create_damaged_set(&self, folder: &str, failure: Damage, parts: &[String]) {
        fs::create_dir(self.root.join(folder)).unwrap();
        for (i, original) in parts.iter().enumerate() {
            if failure == Damage::Missing && i == 1 {
                continue;
            }
            let mut data = fs::read(self.root.join(original)).unwrap();
            if failure == Damage::Truncated && i == parts.len() - 1 {
                data.pop().unwrap();
            }
            fs::write(
                self.root
                    .join(format!("{folder}/{}.{:03}", self.archive, i + 1)),
                data,
            )
            .unwrap();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Damage {
    Missing,
    Truncated,
    Occupied,
}

impl Damage {
    fn name(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Truncated => "truncated",
            Self::Occupied => "occupied",
        }
    }
}
