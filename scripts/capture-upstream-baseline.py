#!/usr/bin/env python3
"""Capture the advertised capabilities of the pinned 7-Zip reference."""

import argparse
import csv
import os
import platform
import re
import subprocess
from pathlib import Path

VERSION = "26.06"
HEADERS = ("Formats:", "Codecs:", "Hashers:", "<Commands>", "<Switches>")
BANNER = re.compile(r"^7-Zip(?: \([^)]*\))? (\d+\.\d+) \(([^)]+)\)", re.MULTILINE)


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
    section = None
    result = {}
    for line in text.splitlines():
        if line in HEADERS:
            section = result.setdefault(line, [])
        elif not line.strip():
            section = None
        elif section is not None:
            section.append(line)
    return result


def format_fields(line):
    # 26.06 Main.cpp prints a three-column library index, then update and
    # format flags, an optional time-flags field, and two padded name fields.
    fields = re.fullmatch(
        r"([ C][.A-Za-z+]{22})(?: [wudn.]{4}\d+)?  (\S+) +(.*)", line[3:]
    )
    if fields is None:
        raise ValueError(f"Unrecognized format row: {line!r}")
    flags, name, _ = fields.groups()
    # Extension lists are padded to 13 columns. Beyond that width, the
    # reference emits single-character or two-digit hex signature bytes.
    # Long extensions and parenthesized additional extensions can overflow.
    extension_start = fields.start(2) + max(8, len(name)) + 1
    extensions = []
    for token in re.finditer(r"\S+", line[3 + extension_start:]):
        value = token.group()
        if token.start() >= 13 and not re.fullmatch(r"[a-z][a-z0-9-]{2,}|\([^)]+\)", value):
            break
        if value.startswith("("):
            extension, _ = extensions[-1]
            extensions[-1] = (extension, value[1:-1])
        else:
            extensions.append((value, ""))
    return flags, name, extensions


def inventory(info, help_text):
    tables = sections(info) | sections(help_text)
    if any(not tables.get(section) for section in HEADERS):
        raise ValueError("The reference did not return all capability tables")

    yield from formats(tables["Formats:"])
    yield from codecs(tables["Codecs:"])

    for line in tables["Hashers:"]:
        size, identifier, name = line[3:].split()
        yield ("hasher", name, "digest", f"{identifier} {size} bytes", "7zip-i.txt")

    for line in tables["<Commands>"]:
        name, description = line.strip().split(" : ", 1)
        yield ("command", name, "invoke", description, "7zip-help.txt")

    for line in tables["<Switches>"]:
        syntax, description = line.strip().split(" : ", 1)
        yield ("switch", switch_name(syntax), "configure", f"{syntax} : {description}", "7zip-help.txt")


def switch_name(syntax):
    name = re.match(r"--|-[a-z]+", syntax)
    if name is None:
        raise ValueError(f"Unrecognized switch: {syntax!r}")
    return name.group()


def formats(lines):
    for line in lines:
        flags, name, extensions = format_fields(line)
        yield ("format", name, "open", flags.strip(), "7zip-i.txt")
        if flags.startswith("C"):
            yield ("format", name, "update", flags.strip(), "7zip-i.txt")
        for extension, additional in extensions:
            yield ("alias", f"{name}:{extension}", "recognize", additional, "7zip-i.txt")

def codecs(lines):
    for line in lines:
        flags, identifier, name = line[3:].split()
        category = "filter" if "F" in flags else "codec"
        operations = [operation for flag, operation in (("D", "decode"), ("E", "encode")) if flag in flags]
        yield from ((category, name, operation, f"{identifier} {flags}", "7zip-i.txt") for operation in operations)

def reference(tool):
    info = capture(tool, "i")
    banner = BANNER.search(info)
    if not banner or banner[1] != VERSION:
        raise ValueError(f"Expected 7-Zip {VERSION}, got {info.strip().splitlines()[:1]}")
    help_text = capture(tool, "-h")
    help_banner = BANNER.search(help_text)
    if not help_banner or help_banner.group() != banner.group():
        raise ValueError("The info and help outputs identify different reference tools")
    return info, help_text, banner.group()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tool", required=True, help="Path to 7zz or the Windows 7z.exe")
    parser.add_argument("--output-dir", required=True, type=Path)
    args = parser.parse_args()
    try:
        reference_data = reference(args.tool)
        info, help_text, _ = reference_data
        rows = sorted(inventory(info, help_text))
        keys = [row[:3] for row in rows]
        if len(set(keys)) != len(keys):
            raise ValueError("Duplicate capability and operation in the reference")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"{error}\n")

    write_inventory(args.output_dir, reference_data, rows)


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
