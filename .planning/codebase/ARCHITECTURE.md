# Brownfield architecture notes

- `src/lib.rs`: core inspect/create/test/extract, safe output staging and archive format dispatch.
- `src/seven/`: current native 7z container read/write; no AES-enabled native 7z backend yet.
- `src/split.rs`: concatenated numbered streams and UI selection grouping; not classic spanned ZIP or volume writing.
- `src/pq.rs`: hybrid age wrapper, separate from format compatibility.
- `src/main.rs`, `src/desktop.rs`, `src/desktop_pq.rs`: CLI/Dioxus entry points and workflows. OS shell integration is partly in packaging.
- `mobile/`: native preview shells; folder-granted auto-discovery and provider/device acceptance outstanding.
- `tests/`, `.github/workflows/`, `PLATFORM-TESTS.md`: automated fixtures, CI definitions and manual receipts. Keep host observations separate from actual native runtime evidence.
