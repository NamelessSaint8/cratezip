"""Exercise the JaCoCo converter against a genuine Android instrumentation report."""
import os
from pathlib import Path
import runpy
import tempfile
import unittest
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
REPORT = os.environ.get("CRATEZIP_JACOCO_REPORT")


@unittest.skipUnless(REPORT, "requires the real Android instrumentation report")
class AndroidCoverageTests(unittest.TestCase):
    def setUp(self):
        self.tree = ET.parse(REPORT)
        self.converter = runpy.run_path(str(ROOT / "mobile/android/test/jacoco-to-lcov.py"))
        folder = tempfile.TemporaryDirectory(prefix="cratezip-jacoco-")
        self.addCleanup(folder.cleanup)
        self.report = Path(folder.name) / "report.xml"

    def source(self):
        return next(node for node in self.tree.iter("sourcefile") if node.attrib["name"] == "MainActivity.java")

    def rejected(self, message):
        self.tree.write(self.report)
        with self.assertRaisesRegex(ValueError, message):
            self.converter["convert"](self.report)

    def test_unrecognized_source_fails(self):
        self.source().set("name", "Unknown.java")
        self.rejected("Unexpected or duplicate Android coverage source")

    def test_missing_production_source_fails(self):
        parent = next(node for node in self.tree.iter("package") if self.source() in node)
        parent.remove(self.source())
        self.rejected("Missing production coverage")

    def test_out_of_range_line_fails(self):
        self.source().find("line").set("nr", "0")
        self.rejected("Invalid or duplicate coverage line number")

    def test_missing_executable_lines_fail(self):
        source = self.source()
        for line in source.findall("line"):
            source.remove(line)
        self.rejected("No executable lines")

    def test_invalid_instruction_counts_fail(self):
        self.source().find("line").set("mi", "-1")
        self.rejected("Invalid executable instruction counts")

    def test_insufficient_critical_coverage_fails(self):
        for line in self.source().findall("line"):
            line.set("ci", "0")
            line.set("mi", "1")
        self.rejected("MainActivity.java line coverage is .* below 90%")
