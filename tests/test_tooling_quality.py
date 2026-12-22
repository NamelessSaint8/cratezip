"""Exercise the repository's Python tools against real files and reference CLIs."""
import contextlib
import csv
import importlib.util
import io
import json
import os
from pathlib import Path
import runpy
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
import zipfile
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
BASELINE = ROOT / ".planning/phases/01-compatibility-baseline/evidence"
SEVEN = os.environ.get("CRATEZIP_REFERENCE_7ZZ", "7zz")
CLI = Path(os.environ.get("CRATEZIP_TEST_CLI", ROOT / "target/debug/cratezip"))
AGE_TOOLS = Path(os.environ.get("CRATEZIP_AGE_TOOLS", ROOT / "target/age-tools"))


def load_script(relative):
    path = ROOT / relative
    spec = importlib.util.spec_from_file_location(path.stem, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    with patch.object(sys, "path", [str(path.parent), *sys.path]):
        spec.loader.exec_module(module)
    return module


def rows(path):
    with path.open(encoding="utf-8", newline="") as source:
        return list(csv.DictReader(source, delimiter="\t"))


def invoke(relative, *args):
    script = ROOT / relative
    output = io.StringIO()
    with (
        patch.object(sys, "argv", [str(script), *map(str, args)]),
        patch.object(sys, "path", [str(script.parent), *sys.path]),
        contextlib.redirect_stdout(output),
    ):
        runpy.run_path(str(script), run_name="__main__")
    return output.getvalue()


class IsolatedFiles(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="cratezip-tooling-")
        self.addCleanup(folder.cleanup)
        self.work = Path(folder.name)

    def rejected(self, script, *args):
        error = io.StringIO()
        with self.assertRaises(SystemExit) as failure, contextlib.redirect_stderr(error):
            invoke(script, *args)
        self.assertNotEqual(failure.exception.code, 0)
        return error.getvalue()


class InstallerTests(IsolatedFiles):
    def setUp(self):
        super().setUp()
        self.bundle = self.work / "bundle"
        self.bundle.mkdir()
        self.source = self.bundle / "install.py"
        shutil.copyfile(ROOT / "packaging/install-linux.py", self.source)
        self.data = self.work / "data with $% 'quotes'"
        self.app = self.data / "seven"
        self.scripts = self.data / "nautilus/scripts"
        self.gui = self.app / "bin/cratezip-gui"
        self.installer = load_script("packaging/install-linux.py")
        self.env = patch.dict(os.environ, XDG_DATA_HOME=str(self.data))
        self.env.start()
        self.addCleanup(self.env.stop)

    def bundle_payloads(self):
        (self.bundle / "bin").mkdir()
        (self.bundle / "CrateZip.png").write_bytes(b"icon fixture")
        for name in ("cratezip", "cratezip-gui"):
            (self.bundle / "bin" / name).write_bytes(name.encode())

    def installer_main(self, source, *args):
        # Execute the checkout's exact installer with the packaged copy's location.
        # Its real filesystem writes are isolated by XDG_DATA_HOME.
        self.assertEqual(source.read_bytes(), (ROOT / "packaging/install-linux.py").read_bytes())
        with patch.object(self.installer, "__file__", str(source)), patch.object(sys, "argv", [str(source), *args]):
            self.installer.main()

    def test_install_and_uninstall_preserve_legacy_user_files(self):
        self.bundle_payloads()
        legacy_gui = self.app / "bin/seven-gui"
        legacy_gui.parent.mkdir(parents=True)
        legacy_gui.write_text("legacy GUI")
        (self.app / "bin/seven-rust").write_text("legacy CLI")
        (self.app / "uninstall.py").write_text("legacy marker")
        self.scripts.mkdir(parents=True)
        old = self.scripts / "Seven - Open archive"
        old.write_text(f'#!/bin/sh\nexec {shlex.quote(str(legacy_gui))} open "$@"\n')
        custom = self.scripts / "Seven - Extract here"
        custom.write_text("custom user script")
        self.installer_main(self.source)
        self.assertFalse(old.exists())
        self.assertFalse(legacy_gui.exists())
        self.assertEqual(custom.read_text(), "custom user script")
        for name in ("cratezip", "cratezip-gui"):
            installed = self.app / "bin" / name
            self.assertEqual(installed.read_bytes(), name.encode())
            self.assertEqual(stat.S_IMODE(installed.stat().st_mode), 0o755)
        launcher = self.data / "applications/local.seven.rust.desktop"
        self.assertIn(f"Exec={self.installer.desktop_argument(self.gui)}\n", launcher.read_text())
        self.assertEqual(stat.S_IMODE(launcher.stat().st_mode), 0o644)
        self.installer_main(self.app / "uninstall.py", "--uninstall")
        self.assertFalse(self.app.exists())
        self.assertFalse(launcher.exists())
        self.assertEqual(custom.read_text(), "custom user script")

    def test_install_preserves_symlinks_and_unowned_files(self):
        self.bundle_payloads()
        self.scripts.mkdir(parents=True)
        outside = self.work / "outside"
        outside.write_text("unowned data")
        link = self.scripts / "Seven - Extract here"
        link.symlink_to(outside)
        self.installer_main(self.source)
        user_file = self.app / "bin/user-tool"
        user_file.write_text("do not remove")
        self.installer_main(self.app / "uninstall.py", "--uninstall")
        self.assertTrue(link.is_symlink())
        self.assertEqual(outside.read_text(), "unowned data")
        self.assertEqual(user_file.read_text(), "do not remove")

    def test_missing_bundle_and_invalid_data_root_fail_without_writes(self):
        with self.assertRaises(SystemExit):
            self.installer_main(self.source)
        self.assertFalse(self.data.exists())
        with patch.dict(os.environ, XDG_DATA_HOME="relative"):
            error = self.rejected("packaging/install-linux.py")
        self.assertIn("absolute path", error)
        self.assertFalse(self.data.exists())

    def test_failed_atomic_file_replacement_cleans_staging(self):
        directory = self.work / "directory"
        directory.mkdir()
        with self.assertRaises(OSError):
            self.installer.put(directory, io.BytesIO(b"file"), 0o644)
        self.assertCountEqual(self.work.iterdir(), [self.bundle, directory])

    def test_interrupted_source_stream_preserves_installed_file(self):
        class InterruptedInput(io.BytesIO):
            def read(self, size=-1):
                chunk = super().read(size)
                if not chunk:
                    raise OSError("Interrupted installer input")
                return chunk

        installed = self.work / "installed.bin"
        installed.write_bytes(b"original payload")
        with self.assertRaisesRegex(OSError, "Interrupted installer input"):
            self.installer.put(installed, InterruptedInput(b"partial new data"), 0o755)
        self.assertEqual(installed.read_bytes(), b"original payload")
        self.assertCountEqual(self.work.iterdir(), [self.bundle, installed])


class ReferenceTests(IsolatedFiles):
    def test_pinned_platform_transcripts_reproduce_inventory_rows(self):
        capture = load_script("scripts/capture-upstream-baseline.py")
        fields = ("category", "capability", "operation", "details", "evidence")
        for platform, count in (("macos-arm64", 330), ("windows-arm64", 334)):
            with self.subTest(platform=platform):
                folder = BASELINE / platform
                actual = sorted(capture.inventory((folder / "7zip-i.txt").read_text(), (folder / "7zip-help.txt").read_text()))
                expected = sorted(tuple(row[key] for key in fields) for row in rows(folder / "inventory.tsv"))
                self.assertEqual(len(actual), count)
                self.assertEqual(actual, expected)
        with self.assertRaisesRegex(ValueError, "capability tables"):
            list(capture.inventory("Formats:\n", ""))
        with self.assertRaisesRegex(ValueError, "Unrecognized format row"):
            capture.format_fields("invalid row")
        with self.assertRaisesRegex(ValueError, "Unrecognized switch"):
            list(capture.help_rows(["invalid syntax : description"], "switch", "configure", capture.switch_fields))
        for category, operation, parse_fields in (("command", "invoke", tuple),
                                                   ("switch", "configure", capture.switch_fields)):
            with self.assertRaisesRegex(ValueError, "not enough values to unpack"):
                list(capture.help_rows(["missing delimiter"], category, operation, parse_fields))
        lines = (BASELINE / "macos-arm64/7zip-i.txt").read_text().splitlines()
        swf = next(line for line in lines if "SWFc" in line)
        self.assertEqual(capture.format_fields(swf)[2], [("swf", "~.swf")])
        with self.assertRaisesRegex(ValueError, "Unrecognized extension"):
            capture.format_fields(swf.replace("swf (~.swf)", "(~.swf) swf"))

    def test_reference_capture_uses_pinned_real_cli(self):
        script = "scripts/capture-upstream-baseline.py"
        first, second = self.work / "first", self.work / "second"
        for output in (first, second):
            self.assertIn("advertised operations", invoke(script, "--tool", SEVEN, "--output-dir", output))
        self.assertEqual((first / "inventory.tsv").read_bytes(), (second / "inventory.tsv").read_bytes())
        records = rows(first / "inventory.tsv")
        self.assertTrue(all("26.06 " in row["reference"] for row in records))
        self.assertIn("format:7z:open", {row["case_id"] for row in records})
        failed = self.work / "failed"
        self.assertIn("No such file", self.rejected(script, "--tool", self.work / "absent", "--output-dir", failed))
        self.assertFalse(failed.exists())

    def transcript_tool(self, info, help_text):
        # Start a real executable that emits recorded (or deliberately invalid)
        # transcript fixtures, just as the upstream CLI does.
        (self.work / "info.txt").write_text(info)
        (self.work / "help.txt").write_text(help_text)
        tool = self.work / "fixture-tool"
        tool.write_text('#!/bin/sh\ncase "$1" in i) cat "${0%/*}/info.txt" ;; -h) cat "${0%/*}/help.txt" ;; *) exit 1 ;; esac\n')
        tool.chmod(0o755)
        return tool

    def test_capture_rejects_mismatched_and_duplicate_transcripts(self):
        folder = BASELINE / "macos-arm64"
        info = (folder / "7zip-i.txt").read_text()
        help_text = (folder / "7zip-help.txt").read_text()
        script = "scripts/capture-upstream-baseline.py"
        output = self.work / "rejected"
        tool = self.transcript_tool(info, help_text.replace("26.06", "26.05"))
        self.assertIn("different reference tools", self.rejected(script, "--tool", tool, "--output-dir", output))
        tool = self.transcript_tool(info, help_text + "\n" + help_text)
        self.assertIn("Duplicate capability", self.rejected(script, "--tool", tool, "--output-dir", output))
        self.assertFalse(output.exists())


class MatrixTests(IsolatedFiles):
    def setUp(self):
        super().setUp()
        self.receipts = self.work / "receipts.tsv"
        self.output = self.work / "matrix.tsv"
        (self.work / "fixture.txt").write_text("Synthetic receipt fixture, no production claim.")
        self.valid = "macos-arm64\talias:7z:7z:recognize\tverified\tfixture.txt\tfixture coverage"
        self.script = "scripts/phase5-compatibility.py"

    def write_receipts(self, *records):
        header = "platform\tcase_id\tcratezip_status\tcratezip_evidence\tcoverage\n"
        self.receipts.write_text(header + "\n".join(records) + "\n")

    def test_matrix_joins_pinned_cases_with_evidence(self):
        self.write_receipts(self.valid)
        output = invoke(self.script, BASELINE, self.receipts, self.output)
        self.assertEqual(output, "macos-arm64 330 cases {'unverified': 329, 'verified': 1}\n"
                                 "windows-arm64 334 cases {'unverified': 334}\n")
        matrix = rows(self.output)
        self.assertEqual(len(matrix), 664)
        verified = [row for row in matrix if row["cratezip_status"] == "verified"]
        self.assertEqual(len(verified), 1)
        self.assertEqual(verified[0]["cratezip_evidence"], "fixture.txt")

    def test_matrix_rejects_duplicate_unknown_and_incomplete_receipts(self):
        invalid = (
            ((self.valid, self.valid), "Duplicate case"),
            ((self.valid.replace("alias:7z:7z:recognize", "unknown"),), "Receipt case missing"),
            ((self.valid.replace("fixture.txt", "missing.txt"),), "Incomplete receipt"),
            ((self.valid.replace("verified", "invented"),), "Incomplete receipt"),
        )
        for records, message in invalid:
            with self.subTest(message=message):
                self.write_receipts(*records)
                with self.assertRaisesRegex(ValueError, message):
                    invoke(self.script, BASELINE, self.receipts, self.output)
                self.assertFalse(self.output.exists())

    def test_matrix_rejects_different_pinned_reference(self):
        folder = self.work / "baseline/macos-arm64"
        folder.mkdir(parents=True)
        original = BASELINE / "macos-arm64/inventory.tsv"
        (folder / "inventory.tsv").write_text(original.read_text().replace("26.06 ", "26.05 ", 1))
        self.write_receipts(self.valid)
        with self.assertRaisesRegex(ValueError, "pinned 7-Zip 26.06"):
            invoke(self.script, folder.parent, self.receipts, self.output)


class LanguageReportTests(IsolatedFiles):
    def test_real_pinned_analyzers_write_report_and_report_target_failures(self):
        script = "scripts/quality/measure-languages.py"
        report = self.work / "languages.json"
        errors = io.StringIO()
        with contextlib.redirect_stderr(errors):
            try:
                invoke(script, "--report", report, "--targets")
            except SystemExit as failure:
                self.assertEqual(failure.code, 1)
        measured = json.loads(report.read_text())
        self.assertEqual(set(measured), {"Java", "Python", "JavaScript", "FAR Rust", "Swift"})
        for profile in measured.values():
            self.assertGreater(profile["functions"], 0)
        checks = load_script(script)
        policy = json.loads((ROOT / "scripts/quality/policy.json").read_text())
        expected = [*checks.target_failures(measured, policy["objectives"]),
                    *checks.regression_failures(measured, policy["languageRatchet"]["profiles"])]
        self.assertEqual(errors.getvalue().splitlines(), expected)


    def test_language_diagnostics_keep_check_and_platform_order(self):
        checks = load_script("scripts/quality/measure-languages.py")
        reference = {"analyzer": "pinned", "functions": 20, "decisionPoints": 19,
                     "maxCC": 9, "above15": 0, "meanMI": 22.0, "ploc": 100, "lloc": 60}
        profile = {"analyzer": "other", "functions": 19, "decisionPoints": 40,
                   "maxCC": 16, "above15": 1, "meanMI": 19.0, "ploc": 101, "lloc": 61}
        profiles = {"Python": profile, "Java": profile}
        references = {"Python": reference, "Java": reference}
        objectives = {"meanCyclomaticBelow": 3, "maxCyclomatic": 15, "meanMaintainability": 20}
        self.assertEqual(list(checks.target_failures(profiles, objectives)), [
            f"{language}: {reason} target unmet" for language in profiles for reason in
            ("mean complexity", "maximum complexity", "maintainability")
        ])
        self.assertEqual(list(checks.regression_failures(profiles, references)), [
            f"{language}: {reason}" for language in profiles for reason in
            ("analyzer changed", "exact mean complexity increased", "maintainability regressed",
             "decisionPoints increased", "maxCC increased", "above15 increased", "ploc increased", "lloc increased")
        ])


class ArchiveFixtureTests(IsolatedFiles):
    def test_cutover_corpus_replays_through_existing_cli_acceptance(self):
        corpus = self.work / "cutover"
        script = "scripts/generate-cutover-fixture.py"
        invoke(script, corpus, "--seven-zip", SEVEN, "--mib", 65)
        env = {**os.environ, "CRATEZIP_CUTOVER_CLI": str(CLI), "CRATEZIP_CUTOVER_FIXTURES": str(corpus)}
        subprocess.run(["cargo", "test", "--locked", "--no-default-features", "--test", "desktop_cutover", "installed_archive_replay", "--", "--ignored"], cwd=ROOT, env=env, check=True)
        self.assertIn("second volume", self.rejected(script, self.work / "too-small", "--mib", 64))
        self.assertIn("7-Zip command-line executable", self.rejected(script, self.work / "no-tool", "--seven-zip", self.work / "absent", "--mib", 65))
        self.assertFalse((self.work / "too-small").exists())
        self.assertFalse((self.work / "no-tool").exists())

    def test_mobile_split_fixture_contains_expected_bytes_and_rejects_missing_part(self):
        fixture = self.work / "mobile"
        invoke("scripts/generate-mobile-fixture.py", fixture)
        complete = fixture / "complete"
        source = complete / "mobile.zip.001"
        destination = self.work / "extracted"
        subprocess.run([CLI, "extract", source, destination], check=True, capture_output=True)
        self.assertEqual((destination / "folder/hello.txt").read_bytes(), (fixture / "create/hello.txt").read_bytes())
        self.assertEqual((destination / "empty.txt").read_bytes(), b"")
        reader = load_script("scripts/test-phase5-readers.py")
        directories, files = reader.manifest(destination)
        self.assertEqual(directories, {"folder"})
        self.assertEqual(set(files), {"folder/hello.txt", "empty.txt"})
        reader.expect_rejection(CLI, fixture / "missing-middle/mobile.zip.001", self.work / "rejected")
        with self.assertRaisesRegex(RuntimeError, "exited"):
            reader.checked([CLI, "test", self.work / "absent.zip"])

    def test_phase5_damage_cases_modify_only_private_copies(self):
        reader = load_script("scripts/test-phase5-readers.py")
        fixtures = self.work / "fixtures"
        fixtures.mkdir()
        copies = self.work / "copies"
        copies.mkdir()
        payload = bytes(range(64))
        originals = {
            name: payload for name in (
                "split.swm", "split2.swm", "bench.simg", "lzma-solid.exe",
                "Deflate64.7z", "solid.esd",
            )
        }
        originals["bzip2-solid.exe"] = payload[:16]
        for name, data in originals.items():
            (fixtures / name).write_bytes(data)

        def flipped(offset):
            return payload[:offset] + bytes([payload[offset] ^ 1]) + payload[offset + 1:]

        expected = {
            "split.swm": payload,
            "split2.swm": flipped(0x18),
            "damaged-sparse.simg": flipped(63),
            "damaged-nsis-crc.exe": flipped(63),
            "damaged-deflate64.7z": flipped(33),
            "truncated-solid.esd": payload[:-32],
            "truncated-bzip2-solid.exe": b"",
        }

        def verify_copy(_candidate, source, destination):
            self.assertEqual(source.read_bytes(), expected.pop(source.name))
            self.assertFalse(destination.exists())
            if source.name == "split.swm":
                self.assertFalse((source.parent / "split2.swm").exists())

        # These bytes isolate fixture mutation; the actual reader rejection is
        # verified by the split fixture test and the independent Phase 5 replay.
        with patch.object(reader, "expect_rejection", side_effect=verify_copy):
            reader.check_failures(CLI, fixtures, copies)
        self.assertFalse(expected)
        for name, data in originals.items():
            self.assertEqual((fixtures / name).read_bytes(), data)

    def test_age_interoperability_replays_real_pinned_tools(self):
        output = invoke("scripts/verify-age-interop.py", CLI, AGE_TOOLS)
        self.assertIn("verified both directions", output)
        self.assertIn("Wrong identity, truncated input and occupied destination", output)

    def test_age_detects_wrong_digest_and_existing_refusal_output(self):
        module = load_script("scripts/verify-age-interop.py")
        recipient, identity = module.backup_identity(CLI, self.work)
        wrong = self.work / "wrong-key.txt"
        module.run("Generate wrong identity", CLI, "pq-keygen", wrong)
        source = self.work / "input.zip"
        with zipfile.ZipFile(source, "w") as archive:
            archive.writestr("payload.txt", "fixture payload")
        sealed = self.work / "sealed.age"
        module.run("Seal fixture", CLI, "pq-seal", source, recipient, sealed)
        output = self.work / "restored.zip"
        module.run("Restore fixture", CLI, "pq-open", sealed, identity, output)
        replay = module.RestoreReplay(sealed, identity, output, module.digest(source))
        replay.verify()
        output.write_bytes(b"changed payload")
        with self.assertRaisesRegex(RuntimeError, "Payload mismatch"):
            replay.verify()
        shutil.copyfile(source, output)
        refused = self.work / "refused.zip"
        refused.write_bytes(b"existing data")
        with self.assertRaisesRegex(RuntimeError, "unexpected output"):
            module.verify_rejected_restores(CLI, replay, wrong)
        self.assertEqual(refused.read_bytes(), b"existing data")
        replay.verify()

    def test_age_inspection_rejects_classical_envelope(self):
        module = load_script("scripts/verify-age-interop.py")
        age, keygen, inspect = module.reference_tools(AGE_TOOLS)
        identity = self.work / "classical-key.txt"
        module.run("Generate classical identity", keygen, "-o", identity)
        recipient = module.run("Read classical recipient", keygen, "-y", identity)
        source = self.work / "source.txt"
        source.write_text("fixture payload")
        envelope = self.work / "classical.age"
        module.run("Seal classical envelope", age, "-r", recipient, "-o", envelope, source)
        with self.assertRaisesRegex(RuntimeError, "Expected exactly one hybrid"):
            module.verify_envelope(inspect, envelope)
        with self.assertRaisesRegex(RuntimeError, "returned exit status"):
            module.run("Missing archive", CLI, "test", self.work / "missing.zip")

    def test_age_rejects_an_unpinned_reference(self):
        module = load_script("scripts/verify-age-interop.py")
        (self.work / "age").symlink_to(shutil.which("true"))
        with self.assertRaisesRegex(RuntimeError, "Expected age v1.3.1"):
            module.reference_tools(self.work)


if __name__ == "__main__":
    unittest.main()
