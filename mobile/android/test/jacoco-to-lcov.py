#!/usr/bin/env python3
"""Convert actual JaCoCo line records, including uncovered lines, to repository LCOV."""
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
ANDROID = ROOT / "mobile/android"
PRODUCTION = {"MainActivity.java", "ArchiveJob.java", "DocumentStore.java", "MobileStreams.java"}


def convert(report):
    sources = {path.name: path for path in ANDROID.glob("*.java")}
    sources.update({path.name: path for path in (ANDROID / "test").glob("*.java")})
    records = []
    for source in ET.parse(report).iter("sourcefile"):
        name = source.attrib["name"]
        path = sources.pop(name, None)
        if path is None:
            raise ValueError(f"Unexpected or duplicate Android coverage source: {name}")
        records.extend(source_records(source, path))
    missing = PRODUCTION.intersection(sources)
    if missing:
        raise ValueError(f"Missing production coverage: {missing}")
    return "\n".join(records) + "\n"


def executable_lines(source, path):
    line_count = len(path.read_text(encoding="utf-8").splitlines())
    available = set(range(1, line_count + 1))
    lines = {}
    for line in source.findall("line"):
        number = int(line.attrib["nr"])
        if number not in available:
            raise ValueError(f"Invalid or duplicate coverage line number: {path.name}:{number}")
        available.remove(number)
        lines[number] = instruction_hit(line.attrib)
    if not lines:
        raise ValueError(f"No executable lines: {path.name}")
    return lines


def instruction_hit(attributes):
    missed, covered = (int(attributes[key]) for key in ("mi", "ci"))
    if min(missed, covered) < 0 or missed + covered == 0:
        raise ValueError("Invalid executable instruction counts")
    return int(covered > 0)


def source_records(source, path):
    lines = executable_lines(source, path)
    covered = sum(lines.values())
    if path.name in PRODUCTION and covered * 100 < 90 * len(lines):
        raise ValueError(f"{path.name} line coverage is {covered}/{len(lines)}, below 90%")
    print(f"{path.name}: {covered}/{len(lines)} executable lines", file=sys.stderr)
    return [f"SF:{path.relative_to(ROOT).as_posix()}",
            *(f"DA:{number},{hits}" for number, hits in sorted(lines.items())),
            f"LF:{len(lines)}", f"LH:{covered}", "end_of_record"]


if __name__ == "__main__":
    sys.stdout.write(convert(Path(sys.argv[1])))
