# Static NSIS reader fixtures

These inert installers contain two synthetic text documents. They are archive inputs only and must be inspected or extracted as data without executing the installer. The mixed fixture uses ordinary Deflate compression, including one compressed member and one stored member. The solid fixture uses solid LZMA, and the duplicate fixture disables CRC and includes two file instructions for the same destination. The copy-header fixture forces member compression before switching off compression, which produces an uncompressed header without a detectable compression method for the compressed member. CrateZip rejects that unsupported combination instead of returning compressed bytes as file contents.

Generated using Debian `nsis` and `nsis-common` version `3.08-3+deb12u1` (`makensis -VERSION` reports `v3.08-3+deb12u1`) from the local `cratezip-phase4-arm64:latest` Docker image (`sha256:50fc077086c44f14b99e5e95acba847e479a857b911dec0749a3052572d25e69`). The ARM64 compiler binary SHA-256 is `1c3fd788a7cc61f4dabd63d3dfb3d3ad642705bd4b8e92e68019b78845b35ec6`.

Generate the payloads and compile from this fixture directory using the same image and the checked-in `reader.nsi` source.

```sh
python3 - <<'PY'
from pathlib import Path
Path('compressed.txt').write_bytes(b'CrateZip static NSIS fixture data\n' * 128)
Path('stored.txt').write_bytes(b'Stored NSIS member.\n')
PY
docker run --rm --entrypoint sh -v "$(pwd):/fixtures" -w /fixtures cratezip-phase4-arm64:latest -c '
  makensis -V2 -DOUTPUT=mixed.exe reader.nsi &&
  makensis -V2 -DOUTPUT=duplicate.exe -DDUPLICATE -DNOCRC reader.nsi &&
  makensis -V2 -DOUTPUT=solid.exe -DSOLID reader.nsi &&
  makensis -V2 -DOUTPUT=copy-header.exe -DCOPYHEADER reader.nsi &&
  sha256sum *.exe
'
rm compressed.txt stored.txt
```

| Fixture | SHA-256 |
| --- | --- |
| `mixed.exe` | `0582dee0eee5fb98f438857c2dae937458818252290de5c165f2ecbecc4a01d2` |
| `duplicate.exe` | `775a6d00aaf8bfa226f834005804db064fd296f928725c8b2f4ac49f1bff86d2` |
| `solid.exe` | `805a87d6f98f11152ed1315d70fe150ba4e8f35d3d239ad1eb880199324a0f60` |
| `copy-header.exe` | `9efb77ce7f68bc35eb45e5b64682f30ff1ef5ced5e5e4c990fe775e2efc2d6e5` |
