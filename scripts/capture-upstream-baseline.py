#!/usr/bin/env python3
"""Capture the advertised capabilities of the pinned 7-Zip reference."""

import argparse
import csv
from itertools import takewhile
import os
import platform
import re
import subprocess
from pathlib import Path

from fixture_evidence import unique

VERSION = "26.06"
HEADERS = ("Formats:", "Codecs:", "Hashers:", "<Commands>", "<Switches>")
BANNER = re.compile(rf"^7-Zip(?: \([^)]*\))? {re.escape(VERSION)} \([^)]+\)", re.MULTILINE)
SECTION_HEADER = re.compile(r"^(" + "|".join(map(re.escape, HEADERS)) + r")\n", re.MULTILINE)
EXTENSION_TOKEN = re.compile(r"(\S+)(?:\s+\(([^)\s]+)\)(?!\S))?")


def capture(tool, *args):
    return subprocess.check_output(
        [tool, *args, "-sccUTF-8"],
        env={**os.environ, "LC_ALL": "C.UTF-8", "TZ": "UTC"},
        stdin=subprocess.DEVNULL,
        text=True,
        encoding="utf-8",
        timeout=30,
    )


def sections(text):
    # Blank lines end a table, and a new header starts the next one.
    parts = SECTION_HEADER.split("\n".join(text.splitlines()) + "\n")
    result = {}
    for header, body in zip(parts[1::2], parts[2::2]):
        result.setdefault(header, []).extend(takewhile(str.strip, body.splitlines()))
    return result


def require_match(match, error):
    if match is None:
        raise ValueError(error)
    return match


def format_fields(line):
    # 26.06 Main.cpp prints a three-column library index, then update and
    # format flags, an optional time-flags field, and two padded name fields.
    fields = require_match(
        re.fullmatch(r"([ C][.A-Za-z+]{22})(?: [wudn.]{4}\d+)?  (\S+) +(.*)", line[3:]),
        f"Unrecognized format row: {line!r}",
    )
    flags, name, _ = fields.groups()
    # Extension lists are padded to 13 columns. Beyond that width, the
    # reference emits single-character or two-digit hex signature bytes.
    # Long extensions and parenthesized additional extensions can overflow.
    extension_start = fields.start(2) + max(8, len(name)) + 1
    extensions = []
    for token in EXTENSION_TOKEN.finditer(line[3 + extension_start:]):
        extension, additional = token.groups("")
        if token.start() >= 13 and not re.fullmatch(r"[a-z][a-z0-9-]{2,}|\([^)]+\)", extension):
            break
        if extension.startswith("("):
            raise ValueError(f"Unrecognized extension: {extension!r}")
        extensions.append((extension, additional))
    return flags, name, extensions


def inventory(info, help_text):
    tables = sections(info) | sections(help_text)
    if not all(map(tables.get, HEADERS)):
        raise ValueError("The reference did not return all capability tables")

    yield from formats(tables["Formats:"])
    yield from codecs(tables["Codecs:"])

    for line in tables["Hashers:"]:
        size, identifier, name = line[3:].split()
        yield ("hasher", name, "digest", f"{identifier} {size} bytes", "7zip-i.txt")

    yield from help_rows(tables["<Commands>"], "command", "invoke")
    yield from help_rows(tables["<Switches>"], "switch", "configure", switch_fields)


def help_rows(lines, category, operation, parse_fields=tuple):
    for line in lines:
        name, details = parse_fields(line.strip().split(" : ", 1))
        yield (category, name, operation, details, "7zip-help.txt")


def switch_fields(fields):
    syntax, description = fields
    name = require_match(re.match(r"--|-[a-z]+", syntax), f"Unrecognized switch: {syntax!r}").group()
    return name, f"{syntax} : {description}"


def formats(lines):
    for line in lines:
        flags, name, extensions = format_fields(line)
        yield ("format", name, "open", flags.strip(), "7zip-i.txt")
        if flags.startswith("C"):
            yield ("format", name, "update", flags.strip(), "7zip-i.txt")
        for extension, additional in extensions:
            yield ("alias", f"{name}:{extension}", "recognize", additional, "7zip-i.txt")

def codecs(lines):
    operations = {"D": "decode", "E": "encode"}
    for line in lines:
        flags, identifier, name = line[3:].split()
        category = "filter" if "F" in flags else "codec"
        for flag in sorted(operations.keys() & set(flags)):
            yield (category, name, operations[flag], f"{identifier} {flags}", "7zip-i.txt")

def reference(tool):
    info = capture(tool, "i")
    banner = require_match(BANNER.search(info), f"Expected 7-Zip {VERSION}, got {info.strip().splitlines()[:1]}")
    help_text = capture(tool, "-h")
    if BANNER.findall(help_text)[:1] != [banner.group()]:
        raise ValueError("The info and help outputs identify different reference tools")
    return info, help_text, banner.group()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tool", required=True, help="Path to 7zz or the Windows 7z.exe")
    parser.add_argument("--output-dir", required=True, type=Path)
    args = parser.parse_args()
    try:
        info, help_text, banner = reference(args.tool)
        indexed = unique(
            inventory(info, help_text), lambda row: row[:3], "capability and operation in the reference",
        )
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"{error}\n")

    write_inventory(args.output_dir, (info, help_text, banner), sorted(indexed.values()))


def write_inventory(output_dir, reference_data, rows):
    info, help_text, banner = reference_data
    output_dir.mkdir(parents=True, exist_ok=True)
    for filename, content in (("7zip-i.txt", info), ("7zip-help.txt", help_text)):
        transcript = "\n".join(line.rstrip() for line in content.splitlines()) + "\n"
        (output_dir / filename).write_text(transcript, encoding="utf-8", newline="\n")
    with (output_dir / "inventory.tsv").open("w", encoding="utf-8", newline="") as handle:
        out = csv.writer(handle, delimiter="\t", lineterminator="\n")
        out.writerow(("case_id", "category", "capability", "operation", "reference",
                      "status", "details", "evidence"))
        reference_name = f"{banner} / {platform.system()}"
        for category, name, operation, details, evidence in rows:
            case_id = f"{category}:{name}:{operation}"
            out.writerow((case_id, category, name, operation, reference_name, "Advertised", details, evidence))
    print(f"Captured {len(rows)} advertised operations from {reference_name}")


if __name__ == "__main__":
    main()
