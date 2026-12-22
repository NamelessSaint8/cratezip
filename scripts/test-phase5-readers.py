#!/usr/bin/env python3
"""Compare CrateZip reader fixes with the 7-Zip 26.06 Phase 5 corpus."""

import argparse
import mmap
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

from fixture_evidence import sha256

FIXTURES = (
    "bench.simg",
    "ordinary.wim",
    "xpress.wim",
    "lzx.wim",
    "solid.esd",
    "split.swm",
    "split2.swm",
    "lzma-solid.exe",
    "bzip2-solid.exe",
    "deflate.exe",
    "Deflate64.7z",
)


def run(command):
    return subprocess.run(
        command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        errors="replace", check=False,
    )


def checked(command):
    result = run(command)
    if result.returncode:
        raise RuntimeError(f"{command[0]} exited {result.returncode}\n{result.stdout}")
    return result.stdout


def manifest(directory):
    directories = set()
    files = {}
    for member in directory.rglob("*"):
        name = member.relative_to(directory).as_posix()
        if member.is_dir():
            directories.add(name)
        else:
            files[name] = sha256(member)
    return directories, files


def expect_rejection(candidate, source, destination):
    result = run([candidate, "extract", source, destination])
    if result.returncode == 0 or destination.exists():
        raise RuntimeError(f"{source.name} produced published output\n{result.stdout}")
    if list(destination.parent.glob(".seven-extract-*")):
        raise RuntimeError(f"{source.name} left staging output")
    print(f"Rejected {source.name}: {result.stdout.splitlines()[0]}", flush=True)


def compare(candidate, reference, fixtures, work):
    for name in FIXTURES:
        source = fixtures / name
        actual = work / f"cratezip-{name}"
        expected = work / f"reference-{name}"
        print(f"{name} {sha256(source)}", flush=True)
        print(checked([candidate, "list", source]).rstrip(), flush=True)
        print(checked([candidate, "test", source]).rstrip(), flush=True)
        print(checked([candidate, "extract", source, actual]).rstrip(), flush=True)
        if name == "split2.swm":
            expected = work / "reference-split.swm"
        else:
            checked([reference, "x", "-y", f"-o{expected}", source])
        directories, files = manifest(actual)
        if not files or (directories, files) != manifest(expected):
            raise RuntimeError(f"Directory or SHA-256 mismatch for {name}")
        for name, digest in sorted(files.items()):
            print(f"{digest}  {name}", flush=True)


def check_failures(candidate, fixtures, work):
    missing = work / "missing-part"
    missing.mkdir()
    shutil.copyfile(fixtures / "split.swm", missing / "split.swm")
    expect_rejection(candidate, missing / "split.swm", work / "out-missing")

    damage_cases = (
        ("split2.swm", missing / "split2.swm", "wrong-set", 0x18),
        ("bench.simg", work / "damaged-sparse.simg", "sparse", -1),
        ("lzma-solid.exe", work / "damaged-nsis-crc.exe", "nsis-crc", -1),
        ("Deflate64.7z", work / "damaged-deflate64.7z", "deflate64", 33),
        ("solid.esd", work / "truncated-solid.esd", "truncated-solid.esd", None),
        ("bzip2-solid.exe", work / "truncated-bzip2-solid.exe", "truncated-bzip2-solid.exe", None),
    )
    for name, source, label, offset in damage_cases:
        shutil.copyfile(fixtures / name, source)
        if offset is None:
            os.truncate(source, max(0, source.stat().st_size - 32))
        else:
            with source.open("r+b") as output, mmap.mmap(output.fileno(), 0) as data:
                data[offset] ^= 1
                data.flush()
        expect_rejection(candidate, source, work / f"out-{label}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path, help="CrateZip CLI executable")
    parser.add_argument("reference", type=Path, help="7-Zip 26.06 CLI executable")
    parser.add_argument("fixtures", type=Path, help="Directory containing the Phase 5 fixture set")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="cratezip-phase5-") as scratch:
        work = Path(scratch)
        candidate = args.candidate.resolve(strict=True)
        reference = args.reference.resolve(strict=True)
        fixtures = args.fixtures.resolve(strict=True)
        compare(candidate, reference, fixtures, work)
        check_failures(candidate, fixtures, work)
    print("All fixture listings, payload hashes, and rejection checks passed.")


if __name__ == "__main__":
    main()
