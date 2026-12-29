use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

#[test]
fn pq_cli_round_trip_and_failure_without_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_cratezip"))
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap()
    };
    let public = generate_private_identity(dir.path(), &run);
    // Deterministic pseudo-random fixture so Deflate still crosses several age chunks.
    let mut state = 0xA5A5_1234u32;
    let payload = (0..300_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect::<Vec<_>>();
    fs::write(path("source.txt"), &payload).unwrap();
    cratezip::create(&[path("source.txt")], &path("input.zip")).unwrap();
    assert!(
        run(&["pq-seal", "input.zip", public.trim(), "sealed.age"])
            .status
            .success()
    );
    let envelope = fs::read(path("sealed.age")).unwrap();
    assert!(
        !run(&["pq-seal", "input.zip", public.trim(), "sealed.age"])
            .status
            .success()
    );
    assert_eq!(fs::read(path("sealed.age")).unwrap(), envelope);
    assert!(
        run(&["pq-open", "sealed.age", "identity.txt", "output.zip"])
            .status
            .success()
    );
    assert_eq!(
        fs::read(path("input.zip")).unwrap(),
        fs::read(path("output.zip")).unwrap()
    );
    assert_eq!(cratezip::test(&path("output.zip")).unwrap(), 1);
    assert!(run(&["pq-keygen", "wrong.txt"]).status.success());
    assert!(
        !run(&["pq-open", "sealed.age", "wrong.txt", "wrong.zip"])
            .status
            .success()
    );
    assert!(!path("wrong.zip").exists());
    assert!(
        !run(&["pq-open", "sealed.age", "identity.txt", "output.zip"])
            .status
            .success()
    );
    assert_eq!(
        fs::read(path("input.zip")).unwrap(),
        fs::read(path("output.zip")).unwrap()
    );

    verify_damaged_envelopes(dir.path(), &run, envelope);
}

#[test]
fn pq_rejects_invalid_credentials_and_unsupported_recipients() {
    use cratezip::pq;

    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let input = path("Archive with spaces (é).zip");
    let output = path("Sealed archive (é).age");
    let identity = path("Private identity (é).txt");
    let invalid = path("Invalid identity.txt");
    let restored = path("Restored archive (é).zip");
    fs::write(&input, b"Archive fixture bytes").unwrap();
    let recipient = pq::keygen(&identity).unwrap();
    // The classical X25519 public recipient from the upstream age CLI help.
    let classical = "age1ql3z7hjy54pw3hyww5ayyfg7zqgvc7w3j2elw8zmrj2kg5sfn9aqmcac8p";
    for invalid_recipient in ["", "age1pq1bad", classical] {
        assert!(pq::seal(&input, &output, invalid_recipient).is_err());
        assert!(!output.exists());
    }
    assert!(pq::seal(dir.path(), &output, &recipient).is_err());
    assert!(!output.exists());
    let missing = path("missing-directory/output.age");
    let error = pq::seal(&input, &missing, &recipient).unwrap_err();
    assert!(error.to_string().starts_with("Create temporary file in "));
    assert!(!missing.exists());
    pq::seal(&input, &output, &format!("  {recipient}\r\n")).unwrap();
    assert!(pq::open(&output, &restored, &invalid).is_err());
    assert!(!restored.exists());
    fs::write(&invalid, [0xff]).unwrap();
    let error = pq::open(&output, &restored, &invalid).unwrap_err();
    assert!(error.to_string().starts_with("Read private identity "));
    assert!(!restored.exists());
    for contents in [b"".as_slice(), b"invalid key", &[b'x'; 8193]] {
        fs::write(&invalid, contents).unwrap();
        assert!(pq::open(&output, &restored, &invalid).is_err());
        assert!(!restored.exists());
    }
    pq::open(&output, &restored, &identity).unwrap();
    assert_eq!(fs::read(&restored).unwrap(), fs::read(&input).unwrap());
}

#[test]
fn pq_concurrent_seal_publishes_only_one_result() {
    use cratezip::pq;
    use std::sync::Barrier;

    let dir = tempfile::tempdir().unwrap();
    let identity = dir.path().join("identity.txt");
    let recipient = pq::keygen(&identity).unwrap();
    let first = dir.path().join("first.zip");
    let second = dir.path().join("second.zip");
    let output = dir.path().join("archive.zip.age");
    let restored = dir.path().join("restored.zip");
    let files = [&first, &second];
    fs::write(&first, vec![1; 262_144]).unwrap();
    fs::write(&second, vec![2; 262_144]).unwrap();

    let start = Barrier::new(2);
    let outcomes = std::thread::scope(|scope| {
        files
            .map(|input| {
                let (start, output, recipient) = (&start, &output, &recipient);
                scope.spawn(move || {
                    start.wait();
                    pq::seal(input, output, recipient)
                })
            })
            .map(|worker| worker.join().unwrap())
    });
    let [first_result, second_result] = outcomes;
    assert_ne!(first_result.is_ok(), second_result.is_ok());
    let winner = if first_result.is_ok() {
        &first
    } else {
        &second
    };
    pq::open(&output, &restored, &identity).unwrap();
    assert_eq!(fs::read(winner).unwrap(), fs::read(restored).unwrap());
}

fn generate_private_identity(root: &Path, run: impl Fn(&[&str]) -> Output) -> String {
    let path = |name: &str| root.join(name);
    let key = run(&["pq-keygen", "identity.txt"]);
    assert!(key.status.success());
    let public = String::from_utf8(key.stdout).unwrap();
    assert!(public.starts_with("age1pq1"));
    assert!(!public.contains("SECRET"));
    let original_key = fs::read(path("identity.txt")).unwrap();
    let duplicate = run(&["pq-keygen", "identity.txt"]);
    assert!(!duplicate.status.success());
    assert!(duplicate.stdout.is_empty());
    assert!(fs::read(path("identity.txt")).unwrap() == original_key);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(path("identity.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    public
}

fn verify_damaged_envelopes(root: &Path, run: impl Fn(&[&str]) -> Output, envelope: Vec<u8>) {
    let path = |name: &str| root.join(name);
    assert!(envelope.len() > 3 * 65_536);
    fs::write(path("truncated.age"), &envelope[..envelope.len() - 1]).unwrap();
    let mut tampered = envelope;
    let last = tampered.last_mut().unwrap();
    *last ^= 0x80;
    fs::write(path("tampered.age"), tampered).unwrap();
    for damaged in ["truncated.age", "tampered.age", "input.zip"] {
        assert!(
            !run(&["pq-open", damaged, "identity.txt", "damaged.zip"])
                .status
                .success()
        );
        assert!(!path("damaged.zip").exists());
    }
}
