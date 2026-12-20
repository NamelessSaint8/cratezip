#!/usr/bin/env python3
"""Expand the pinned 7-Zip inventories with explicit CrateZip evidence."""

import argparse
import csv
from collections import Counter
from pathlib import Path


PLATFORMS = {"macos-arm64": 330, "windows-arm64": 334}
FIELDS = ("platform", "case_id", "reference", "upstream_evidence",
          "cratezip_status", "cratezip_evidence", "coverage")
ADMITTED = {"verified", "partial", "unsupported", "unverified"}


def rows(path):
    with path.open(encoding="utf-8", newline="") as source:
        return list(csv.DictReader(source, delimiter="\t"))


def unique(records, key):
    indexed = {}
    for record in records:
        identifier = key(record)
        if identifier in indexed:
            raise ValueError(f"Duplicate case: {identifier}")
        indexed[identifier] = record
    return indexed


def build(baseline, receipts):
    receipt_by_case = unique(rows(receipts), lambda row: (row["platform"], row["case_id"]))
    for platform, expected_count in PLATFORMS.items():
        cases = pinned_cases(baseline / platform, platform, expected_count)
        for case_id, case in cases.items():
            receipt = receipt_by_case.pop((platform, case_id), None)
            yield matrix_row(platform, case_id, case, receipt, receipts.parent)
    if receipt_by_case:
        raise ValueError(f"Receipt case missing from reference: {sorted(receipt_by_case)}")


def pinned_cases(directory, platform, expected_count):
    cases = unique(rows(directory / "inventory.tsv"), lambda row: row["case_id"])
    if len(cases) != expected_count or any(
        "26.06 " not in row["reference"] for row in cases.values()
    ):
        raise ValueError(f"Expected {expected_count} pinned 7-Zip 26.06 cases for {platform}")
    return cases


def matrix_row(platform, case_id, case, receipt, evidence_dir):
    result = {
        "platform": platform,
        "case_id": case_id,
        "reference": case["reference"],
        "upstream_evidence": f"{platform}/{case['evidence']}",
        "cratezip_status": "unverified",
        "cratezip_evidence": "",
        "coverage": "",
    }
    if receipt:
        for key in ("cratezip_status", "cratezip_evidence", "coverage"):
            result[key] = receipt[key]
        evidence = result["cratezip_evidence"]
        complete = all((evidence, result["coverage"], (evidence_dir / evidence).is_file()))
        if result["cratezip_status"] not in ADMITTED or not complete:
            raise ValueError(f"Incomplete receipt: {platform}/{case_id}")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("receipts", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    matrix = list(build(args.baseline, args.receipts))
    with args.output.open("w", encoding="utf-8", newline="") as output:
        writer = csv.DictWriter(output, fieldnames=FIELDS, delimiter="\t", lineterminator="\n")
        writer.writeheader()
        writer.writerows(matrix)
    for platform in PLATFORMS:
        counts = Counter(row["cratezip_status"] for row in matrix if row["platform"] == platform)
        print(f"{platform} {counts.total()} cases {dict(sorted(counts.items()))}")


if __name__ == "__main__":
    main()
