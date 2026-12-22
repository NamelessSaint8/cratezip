"""Shared integrity checks for archive fixture and reference evidence."""

import hashlib


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def unique(records, key, label="case"):
    indexed = {}
    for record in records:
        identifier = key(record)
        if identifier in indexed:
            raise ValueError(f"Duplicate {label}: {identifier}")
        indexed[identifier] = record
    return indexed
