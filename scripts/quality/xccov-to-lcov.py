#!/usr/bin/env python3
"""Convert the picker test's real Xcode executable line records to LCOV."""
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SOURCES = {
    "App/ArchiveWorkflow.swift": "mobile/ios/ArchiveWorkflow.swift",
    "App/CrateZipApp.swift": "mobile/ios/CrateZipApp.swift",
    "Tests/PickerTests.swift": "mobile/ios/test/PickerTests.swift",
    "Tests/WorkflowTests.swift": "mobile/ios/test/WorkflowTests.swift",
}
LINE = re.compile(r"^[ \t]*(\d+):[ \t]+(\d+)(?:[ \t]+\[)?[ \t]*$", re.MULTILINE)


def executable_lines(result, archived_path, source_lines):
    report = subprocess.check_output(
        ["xcrun", "xccov", "view", "--archive", "--file", archived_path, str(result)],
        text=True, timeout=60,
    )
    lines = [(int(number), int(hits)) for number, hits in LINE.findall(report)]
    if not lines or not all(1 <= number <= source_lines for number, _ in lines):
        raise ValueError(f"Missing or out-of-range Xcode coverage: {archived_path}")
    return lines


def records(lab):
    result = lab / "Phase6.xcresult"
    archived = subprocess.check_output(
        ["xcrun", "xccov", "view", "--archive", "--file-list", str(result)],
        text=True, timeout=60,
    )
    paths = {Path(name).resolve(): name for name in archived.splitlines()}
    for copied, source in SOURCES.items():
        path = lab / copied
        content = (ROOT / source).read_bytes()
        if path.read_bytes() != content:
            raise ValueError(f"Picker test source differs from checkout: {source}")
        lines = executable_lines(result, paths[path.resolve()], len(content.splitlines()))
        yield f"SF:{source}"
        yield from (f"DA:{number},{hits}" for number, hits in lines)
        yield "end_of_record"


if __name__ == "__main__":
    print("\n".join(records(Path(sys.argv[1]).resolve())))
