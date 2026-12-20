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
LINE = re.compile(r"^\s*(\d+):\s+(\d+)(?:\s+\[)?\s*$")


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
        report = subprocess.check_output(
            ["xcrun", "xccov", "view", "--archive", "--file", paths[path.resolve()],
             str(result)], text=True, timeout=60,
        )
        lines = [
            tuple(map(int, match.groups())) for line in report.splitlines()
            if (match := LINE.fullmatch(line))
        ]
        if not lines or lines[-1][0] > len(content.splitlines()):
            raise ValueError(f"Missing or out-of-range Xcode coverage: {source}")
        yield f"SF:{source}"
        yield from (f"DA:{number},{hits}" for number, hits in lines)
        yield "end_of_record"


if __name__ == "__main__":
    print("\n".join(records(Path(sys.argv[1]).resolve())))
