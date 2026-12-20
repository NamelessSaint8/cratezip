#!/usr/bin/env python3
"""Measure separately scoped production languages with the pinned analyzers."""
import argparse
import csv
import json
import statistics
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RCA = "rust-code-analysis-cli"
LIZARD = "lizard"


def run(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True, timeout=60)


def functions(space, file):
    if space["kind"] == "function":
        nested = sum(child["metrics"]["cyclomatic"]["sum"] for child in space["spaces"])
        yield {"file": file, "name": space["name"], "cc": max(1, space["metrics"]["cyclomatic"]["sum"] - nested)}
    for child in space["spaces"]:
        yield from functions(child, file)


def summarize(units, files):
    scores = [unit["cc"] for unit in units]
    if not scores:
        raise ValueError("No measured production functions")
    return {
        "files": len(files), "functions": len(scores), "decisionPoints": sum(score - 1 for score in scores),
        "meanCC": round(statistics.mean(scores), 2), "maxCC": max(scores),
        "above15": sum(score > 15 for score in scores),
        "hotspots": sorted(units, key=lambda unit: -unit["cc"])[:10],
    }


def rca_profile(paths):
    units, files = [], []
    for path in sorted(paths):
        name = path.relative_to(ROOT).as_posix()
        result = json.loads(run(RCA, "-p", str(path), "-m", "-O", "json"))
        metrics = result["metrics"]
        files.append({"file": name, "ploc": metrics["loc"]["ploc"], "lloc": metrics["loc"]["lloc"],
                      "mi": metrics["mi"]["mi_visual_studio"]})
        units.extend(functions(result, name))
    return {**summarize(units, files), "analyzer": "rust-code-analysis-cli 0.0.25",
            "meanMI": round(statistics.mean(file["mi"] for file in files), 2),
            "ploc": sum(file["ploc"] for file in files), "lloc": sum(file["lloc"] for file in files),
            "byFile": files}


def swift_profile(paths):
    rows = csv.reader(run(LIZARD, "-l", "swift", "--csv", *(str(path) for path in paths)).splitlines())
    units = [{"file": Path(row[6]).relative_to(ROOT).as_posix(), "name": row[7], "cc": int(row[1])} for row in rows]
    return {**summarize(units, paths), "analyzer": "lizard 1.26.2", "meanMI": None}


def far_profile():
    # FAR is a separate Rust crate. Use the same production AST masking as src/,
    # including test-only module trees, rather than measuring its test fixtures.
    source = """import { measure } from './scripts/quality/check.mjs';
console.log(JSON.stringify(measure('packaging/far')));"""
    report = json.loads(run("node", "--input-type=module", "-e", source))
    rows = [{**row, "file": f"packaging/far/{row['file']}"} for row in report["files"]]
    hotspots = [{**row, "file": f"packaging/far/{row['file']}"} for row in report["hotspots"]]
    return {**report["rust"], "analyzer": "rust-code-analysis-cli 0.0.25 (production AST mask)",
            "byFile": rows, "hotspots": hotspots}


def measure():
    for tool, version in ((RCA, "rust-code-analysis-cli 0.0.25"), (LIZARD, "1.26.2")):
        if run(tool, "--version").strip() != version:
            raise ValueError(f"Unexpected {tool} version")
    return {
        "Java": rca_profile(list((ROOT / "mobile/android").glob("*.java"))),
        "Python": rca_profile([*(ROOT / "scripts").glob("*.py"), *(ROOT / "scripts/quality").glob("*.py"), *(ROOT / "packaging").glob("*.py")]),
        "JavaScript": rca_profile([path for path in (ROOT / "scripts/quality").glob("*.mjs") if not path.name.endswith(".test.mjs")]),
        "FAR Rust": far_profile(),
        "Swift": swift_profile(sorted((ROOT / "mobile/ios").glob("*.swift"))),
    }


def target_failures(profiles, objectives):
    for language, profile in profiles.items():
        mi = profile["meanMI"]
        checks = (
            (profile["decisionPoints"] < (objectives["meanCyclomaticBelow"] - 1) * profile["functions"], "mean complexity"),
            (profile["maxCC"] <= objectives["maxCyclomatic"], "maximum complexity"),
            (mi is None or mi >= objectives["meanMaintainability"], "maintainability"),
        )
        yield from (f"{language}: {reason} target unmet" for passed, reason in checks if not passed)


def regression_failures(profiles, references):
    if profiles.keys() != references.keys():
        raise ValueError("Production language reference scope differs from measurement")
    for language, profile in profiles.items():
        reference = references[language]
        checks = (
            (profile["analyzer"] == reference["analyzer"], "analyzer changed"),
            (profile["decisionPoints"] * reference["functions"] <= reference["decisionPoints"] * profile["functions"], "exact mean complexity increased"),
            (reference["meanMI"] is None or profile["meanMI"] >= reference["meanMI"], "maintainability regressed"),
            *((profile[key] <= reference[key], f"{key} increased")
              for key in ("decisionPoints", "maxCC", "above15", "ploc", "lloc") if key in reference),
        )
        yield from (f"{language}: {reason}" for passed, reason in checks if not passed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--targets", action="store_true")
    parser.add_argument("--report", type=Path, default=ROOT / "target/quality/languages.json")
    args = parser.parse_args()
    profiles = measure()
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(json.dumps(profiles, indent=2) + "\n")
    for language, profile in profiles.items():
        print(language, {key: profile[key] for key in ("meanCC", "maxCC", "decisionPoints", "meanMI")})
    if args.targets:
        policy = json.loads((ROOT / "scripts/quality/policy.json").read_text())
        failures = [*target_failures(profiles, policy["objectives"]),
                    *regression_failures(profiles, policy["languageRatchet"]["profiles"])]
        if failures:
            parser.exit(1, "\n".join(failures) + "\n")
