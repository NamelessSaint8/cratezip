#!/usr/bin/env python3
"""Generate the independent fixtures for the installed archive replay."""
import argparse
import gzip
import hashlib
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import zipfile


def manifest(root):
    rows = []
    for path in sorted(root.rglob("*")):
        name = path.relative_to(root).as_posix()
        details = (
            "directory"
            if path.is_dir()
            else f"file\t{path.stat().st_size}\t{sha256(path)}"
        )
        rows.append(f"{name}\t{details}")
    return "\n".join(rows)


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def record(case, archive, expected, volumes):
    (case / "manifest.txt").write_text(expected + "\n", encoding="utf-8")
    (case / "sha256.txt").write_text(
        "".join(f"{sha256(volume)}  {volume.name}\n" for volume in volumes),
        encoding="utf-8",
    )
    (case / "entry.txt").write_text(archive, encoding="utf-8")


def everyday(corpus, seven, scratch):
    sources = scratch / "sources"
    tree = sources / "tree"
    (tree / "empty-dir").mkdir(parents=True)
    (tree / "empty").touch()
    (tree / "first.txt").write_bytes(b"cutover fixture\n" * 43)
    (tree / "second.bin").write_bytes(bytes(range(256)) * 17)
    expected = manifest(sources)
    for name, filename in [
        ("ZIP", "fixture.zip"),
        ("7Z", "fixture.7z"),
        ("TAR", "fixture.tar"),
        ("TARGZ", "fixture.tar.gz"),
        ("GZIP", "first.txt.gz"),
        ("RAR5-SOLID", "solid.rar"),
    ]:
        case = corpus / name
        case.mkdir()
        archive = case / filename
        members = expected
        if name == "ZIP":
            with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as output:
                for item in sorted(sources.rglob("*")):
                    output.write(item, item.relative_to(sources))
        elif name == "7Z":
            subprocess.run(
                [seven, "a", str(archive), tree.name],
                cwd=sources,
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
        elif name in ("TAR", "TARGZ"):
            with tarfile.open(archive, "w:gz" if name == "TARGZ" else "w") as output:
                output.add(tree, arcname=tree.name)
        elif name == "GZIP":
            source = tree / "first.txt"
            with gzip.open(archive, "wb") as output:
                output.write(source.read_bytes())
            members = f"{source.name}\tfile\t{source.stat().st_size}\t{sha256(source)}"
        else:
            fixture = Path(__file__).resolve().parent.parent / "tests/fixtures/rar/solid.rar"
            shutil.copyfile(fixture, archive)
            # The Phase 3 UnRAR oracle verified the payloads from this fixture.
            members = (
                "one.txt\tfile\t3500\t51e182dafd8e6167891ed8076b1a182a473d9b0082c5b28f83f33aeead63508b\n"
                "two.txt\tfile\t3520\t1d1863a1aefdcb5feb3ff9da93e9b883857d25c63a6c5540e7004071316c512a"
            )
        record(case, filename, members, [archive])


def scale(case, seven, mib, scratch):
    case.mkdir()
    payload = scratch / "payload.bin"
    with payload.open("wb") as output:
        for block in range(mib):
            seed = block.to_bytes(8, "little")
            output.write(hashlib.shake_256(seed).digest(1024 * 1024))
    subprocess.run(
        [
            seven, "a", "-t7z", "-m0=Copy", "-mhe=on", "-v64m",
            "-pPhaseFourSynthetic", str(case / "Cutover Scale.7z"), payload.name,
        ],
        cwd=scratch,
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    record(
        case,
        "Cutover Scale.7z.002",
        f"payload.bin\tfile\t{payload.stat().st_size}\t{sha256(payload)}",
        sorted(case.glob("Cutover Scale.7z.*")),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("corpus", type=Path, help="new directory for the fixture corpus")
    parser.add_argument("--seven-zip", default="7zz")
    parser.add_argument("--mib", default=256, type=int)
    args = parser.parse_args()
    if args.mib <= 64:
        parser.error("choose more than 64 MiB so the fixture has a second volume")
    seven = shutil.which(args.seven_zip)
    if seven is None:
        parser.error("provide the path to the 7-Zip command-line executable")
    corpus = args.corpus.resolve()
    with tempfile.TemporaryDirectory() as scratch:
        corpus.mkdir()
        everyday(corpus, seven, Path(scratch))
        scale(corpus / "SCALE", seven, args.mib, Path(scratch))


if __name__ == "__main__":
    main()
