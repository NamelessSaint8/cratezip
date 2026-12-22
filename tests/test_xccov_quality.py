"""Exercise converter rejection paths using the genuine simulator XCResult."""
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
LAB = os.environ.get("CRATEZIP_XCCOV_LAB")


@unittest.skipUnless(LAB, "requires the real iPad simulator coverage result")
class XcodeCoverageTests(unittest.TestCase):
    def setUp(self):
        self.lab = Path(LAB).resolve()
        self.converter = runpy.run_path(str(ROOT / "scripts/quality/xccov-to-lcov.py"))
        self.result = self.lab / "Phase6.xcresult"

    def test_rejects_source_that_differs_from_the_real_result(self):
        with tempfile.TemporaryDirectory(prefix="cratezip-xccov-") as work:
            copied = Path(work)
            (copied / "Phase6.xcresult").symlink_to(self.result, target_is_directory=True)
            (copied / "App").mkdir()
            (copied / "App/ArchiveWorkflow.swift").write_text("changed source fixture\n")
            with self.assertRaisesRegex(ValueError, "Picker test source differs from checkout"):
                list(self.converter["records"](copied))

    def test_rejects_executable_lines_outside_the_source(self):
        available = subprocess.check_output(
            ["xcrun", "xccov", "view", "--archive", "--file-list", str(self.result)],
            text=True, timeout=60,
        )
        archived = next(name for name in available.splitlines() if name.endswith("/ArchiveWorkflow.swift"))
        with self.assertRaisesRegex(ValueError, "out-of-range Xcode coverage"):
            self.converter["executable_lines"](self.result, archived, 0)
