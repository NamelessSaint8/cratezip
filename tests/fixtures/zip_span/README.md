# Classic spanned ZIP fixture

These three physical volumes were generated using Info-ZIP 3.0 on macOS from a synthetic 131,200-byte payload. The uncompressed data crosses two volume boundaries. Ordinary tests use the checked-in fixture on every host, and the optional oracle test regenerates an independent archive and replays the CLI.

```sh
python3 - <<'PY'
from pathlib import Path
import os
Path('payload.bin').write_bytes(bytes(n % 251 for n in range(131_200)))
os.utime('payload.bin', (1764547200, 1764547200))
PY
TZ=UTC zip -q -X -0 -s 64k span.zip payload.bin
```

SHA-256 digests

| Volume | SHA-256 |
| --- | --- |
| `span.z01` | `b0ed9606eea520db1c801b620252f916a46952ba41712dc9c88a79a2bb2bc93e` |
| `span.z02` | `c47d12f640ca2f4b8d49b5382236dd32f3ce02cfb2720d8fb5d785be348d1381` |
| `span.zip` | `2645bf61e263248b195e67d7355f3a05a56bae5adf7d08585242acda4f46334d` |
