#!/usr/bin/env python3
"""Generate the independent fixtures for the installed archive replay."""
import argparse
from functools import partial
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
            else file_metadata(path)
        )
        rows.append(f"{name}\t{details}")
    return "\n".join(rows)


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def file_metadata(path):
    return f"file\t{path.stat().st_size}\t{sha256(path)}"


def zip_archive(sources, archive):
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as output:
        for item in sorted(sources.rglob("*")):
            output.write(item, item.relative_to(sources))


def tar_archive(tree, mode, archive):
    with tarfile.open(archive, mode) as output:
        output.add(tree, arcname=tree.name)


def gzip_archive(source, archive):
    with source.open("rb") as payload, gzip.open(archive, "wb") as output:
        shutil.copyfileobj(payload, output)


def seven_archive(seven, source, archive, *options):
    subprocess.run(
        [seven, "a", *options, str(archive), source.name],
        cwd=source.parent,
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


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
    source = tree / "first.txt"
    rar = Path(__file__).resolve().parent.parent / "tests/fixtures/rar/solid.rar"
    # The Phase 3 UnRAR oracle verified the payloads from this fixture.
    rar_manifest = (
        "one.txt\tfile\t3500\t51e182dafd8e6167891ed8076b1a182a473d9b0082c5b28f83f33aeead63508b\n"
        "two.txt\tfile\t3520\t1d1863a1aefdcb5feb3ff9da93e9b883857d25c63a6c5540e7004071316c512a"
    )
    fixtures = (
        ("ZIP", "fixture.zip", expected, partial(zip_archive, sources)),
        ("7Z", "fixture.7z", expected, partial(seven_archive, seven, tree)),
        ("TAR", "fixture.tar", expected, partial(tar_archive, tree, "w")),
        ("TARGZ", "fixture.tar.gz", expected, partial(tar_archive, tree, "w:gz")),
        ("GZIP", "first.txt.gz", f"{source.name}\t{file_metadata(source)}", partial(gzip_archive, source)),
        ("RAR5-SOLID", "solid.rar", rar_manifest, partial(shutil.copyfile, rar)),
    )
    for name, filename, members, create in fixtures:
        case = corpus / name
        case.mkdir()
        archive = case / filename
        create(archive)
        record(case, filename, members, [archive])


def scale(case, seven, mib, scratch):
    case.mkdir()
    payload = scratch / "payload.bin"
    with payload.open("wb") as output:
        for block in range(mib):
            seed = block.to_bytes(8, "little")
            output.write(hashlib.shake_256(seed).digest(1024 * 1024))
    seven_archive(seven, payload, case / "Cutover Scale.7z", "-t7z", "-m0=Copy", "-mhe=on", "-v64m", "-pPhaseFourSynthetic")
    record(
        case,
        "Cutover Scale.7z.002",
        f"payload.bin\t{file_metadata(payload)}",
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
