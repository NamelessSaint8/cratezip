#!/usr/bin/env python3
"""Replay the CrateZip hybrid envelope workflow against the pinned Go age CLI."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile


REFERENCE_VERSION = "v1.3.1"
STANZA = "mlkem768x25519"


def run(label, executable, *arguments, success=True):
    result = subprocess.run(
        [executable, *arguments], capture_output=True, text=True, timeout=120,
    )
    if (result.returncode == 0) != success:
        raise RuntimeError(f"{label} returned exit status {result.returncode}")
    return result.stdout.strip()


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify_envelope(inspect, envelope):
    metadata = json.loads(run("Inspect envelope", inspect, "--json", envelope))
    recipients = [kind for kind in metadata["stanza_types"] if not kind.endswith("-grease")]
    if recipients != [STANZA] or metadata["postquantum"] != "yes":
        raise RuntimeError("Expected exactly one hybrid ML-KEM-768 + X25519 stanza")


def make_source(source):
    with zipfile.ZipFile(source, "w", compression=zipfile.ZIP_STORED) as archive:
        with archive.open("payload.bin", "w") as entry:
            for index in range(96):
                entry.write(hashlib.shake_256(f"CrateZip Phase 7 block {index}".encode()).digest(1 << 20))
    return digest(source)


def backup_identity(cli, directory):
    original = directory / "cratezip-identity.txt"
    recipient = run("Generate CrateZip identity", cli, "pq-keygen", original)
    if not recipient.startswith("age1pq1"):
        raise RuntimeError("CrateZip did not generate a hybrid public recipient")
    if os.name != "nt" and original.stat().st_mode & 0o777 != 0o600:
        raise RuntimeError("The CrateZip identity is accessible to another user")
    backup_dir = directory / "backup"
    backup_dir.mkdir(mode=0o700)
    backup = backup_dir / original.name
    shutil.copy2(original, backup)
    original.unlink()

    return recipient, backup


def verify_rejected_restores(cli, age_sealed, go_key, backup, cratezip_output, expected):
    directory = cratezip_output.parent
    refused = directory / "refused.zip"
    run("Reject incorrect identity", cli, "pq-open", age_sealed, go_key, refused, success=False)
    truncated = directory / "truncated.age"
    shutil.copyfile(age_sealed, truncated)
    with truncated.open("r+b") as stream:
        stream.truncate(truncated.stat().st_size - 1)
    run("Reject truncated envelope", cli, "pq-open", truncated, backup, refused, success=False)
    run("Reject occupied destination", cli, "pq-open", age_sealed, backup, cratezip_output, success=False)
    remains = any((refused.exists(), digest(cratezip_output) != expected, list(directory.glob(".cratezip-age-*"))))
    if remains:
        raise RuntimeError("Restore failure left unexpected output")

def replay(cli, tools):
    suffix = ".exe" if os.name == "nt" else ""
    age, keygen, inspect = (tools / f"{tool}{suffix}" for tool in ("age", "age-keygen", "age-inspect"))
    for tool in (age, keygen, inspect):
        if run("Check reference version", tool, "--version") != REFERENCE_VERSION:
            raise RuntimeError(f"Expected {tool.name} {REFERENCE_VERSION}")

    with tempfile.TemporaryDirectory(prefix="cratezip-age-") as scratch:
        directory = Path(scratch)
        source = directory / "input.zip"
        expected = make_source(source)
        recipient, backup = backup_identity(cli, directory)

        go_key = directory / "upstream-identity.txt"
        run("Generate upstream identity", keygen, "-pq", "-o", go_key)
        go_recipient = run("Read upstream public recipient", keygen, "-y", go_key)

        cratezip_sealed = directory / "from-cratezip.age"
        run("CrateZip seals to upstream identity", cli, "pq-seal", source, go_recipient, cratezip_sealed)
        verify_envelope(inspect, cratezip_sealed)
        age_output = directory / "upstream-restored.zip"
        run("Upstream restores the CrateZip envelope", age, "-d", "-i", go_key, "-o", age_output, cratezip_sealed)

        age_sealed = directory / "from-upstream.age"
        run("Upstream seals to CrateZip identity", age, "-r", recipient, "-o", age_sealed, source)
        verify_envelope(inspect, age_sealed)
        cratezip_output = directory / "cratezip-restored.zip"
        run("CrateZip restores using the backed-up identity", cli, "pq-open", age_sealed, backup, cratezip_output)

        for result in (age_output, cratezip_output):
            if digest(result) != expected:
                raise RuntimeError(f"Payload mismatch for {result.name}")

        verify_rejected_restores(cli, age_sealed, go_key, backup, cratezip_output, expected)

        print(f"Go age {REFERENCE_VERSION} and CrateZip verified both directions.")
        print(f"Verified one {STANZA} stanza in each envelope.")
        print(f"ZIP size {source.stat().st_size} bytes, SHA-256 {expected} in both restored copies.")
        print("Restored with the copied backup after removing the generated original identity.")
        print("Wrong identity, truncated input and occupied destination left no new output or staging file.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cratezip", type=Path, help="Path to the CrateZip command-line executable")
    parser.add_argument("age_tools", type=Path, help="Directory containing age, age-keygen and age-inspect v1.3.1")
    args = parser.parse_args()
    replay(args.cratezip.resolve(), args.age_tools.resolve())
