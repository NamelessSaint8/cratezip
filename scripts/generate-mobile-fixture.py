#!/usr/bin/env python3
"""Create the deterministic split archives for the mobile picker tests."""

import argparse
import hashlib
import io
import json
import zipfile
from pathlib import Path


def make_zip(files):
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w", compression=zipfile.ZIP_STORED) as archive:
        for name, data in files.items():
            archive.writestr(zipfile.ZipInfo(name), data)
    return stream.getvalue()


def split(folder, stem, data, parts=(1, 2, 3)):
    span = (len(data) + 2) // 3
    for index in parts:
        (folder / f"{stem}.zip.{index:03}").write_bytes(data[(index - 1) * span : index * span])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    root = parser.parse_args().output
    root.mkdir()
    contents = {
        "folder/hello.txt": b"CrateZip mobile test fixture.\n" * 24,
        "empty.txt": b"",
    }
    archive = make_zip(contents)
    complete = root / "complete"
    complete.mkdir()
    split(complete, "mobile", archive)
    split(complete, "neighbor", make_zip({"other.txt": b"Different archive."}))

    missing = root / "missing-middle"
    missing.mkdir()
    split(missing, "mobile", archive, (1, 3))
    (root / "create").mkdir()
    (root / "create" / "hello.txt").write_bytes(contents["folder/hello.txt"])
    (root / "destination").mkdir()
    manifest = {
        name: {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        for name, data in contents.items()
    }
    (root / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")


if __name__ == "__main__":
    main()
