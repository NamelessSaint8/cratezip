#!/usr/bin/env python3
"""Install or uninstall CrateZip for the current Linux desktop user."""
import argparse
import os
from pathlib import Path
import re
import shlex
import tempfile


def desktop_argument(value):
    """Escape a literal for both the Exec grammar and desktop entry strings."""
    escaped = re.sub(r'([\\`"$])', r'\\\1', str(value).replace("%", "%%"))
    return '"' + escaped.replace("\\", "\\\\") + '"'


def put(path, contents, mode):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as staged:
        staging_path = Path(staged.name)
        try:
            staged.write(contents)
            staged.flush()
            staging_path.chmod(mode)
            os.replace(staging_path, path)
        finally:
            staging_path.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--uninstall", action="store_true", help="remove CrateZip and its menu actions")
    args = parser.parse_args()
    app_data = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    if not app_data.is_absolute():
        parser.error("XDG_DATA_HOME must be an absolute path")
    bundle = Path(__file__).resolve().parent
    app = app_data / "seven"
    binaries = {app / "bin" / name: bundle / "bin" / name for name in ("seven-gui", "seven-rust")}
    gui = app / "bin/seven-gui"

    launcher = app_data / "applications/local.seven.rust.desktop"
    dolphin = app_data / "kio/servicemenus/local.seven.rust.desktop"
    nautilus = app_data / "nautilus/scripts"
    scripts = {
        label: f'#!/bin/sh\nexec {shlex.quote(str(gui))} {action} "$@"\n'.encode()
        for label, action in (("Open archive", "open"), ("Extract here", "extract-here"))
    }
    current_scripts = {nautilus / f"CrateZip - {label}": contents for label, contents in scripts.items()}
    legacy_scripts = []
    for label, contents in scripts.items():
        path = nautilus / f"Seven - {label}"
        if not path.is_symlink() and path.is_file():
            with path.open("rb") as entry:
                if entry.read(len(contents) + 1) == contents:
                    legacy_scripts.append(path)

    if args.uninstall:
        for path in (launcher, dolphin, *current_scripts, *legacy_scripts, *binaries, app / "uninstall.py"):
            path.unlink(missing_ok=True)
        for path in (app / "bin", app):
            if path.exists() and not any(path.iterdir()):
                path.rmdir()
        print("CrateZip and its file-manager actions were removed.")
        return

    if any(not source.is_file() for source in binaries.values()):
        parser.error("Extract the CrateZip installer archive before running this script")

    for target, source in binaries.items():
        put(target, source.read_bytes(), 0o755)
    put(app / "uninstall.py", Path(__file__).read_bytes(), 0o755)
    command = desktop_argument(gui)

    put(launcher, f"""[Desktop Entry]
Type=Application
Name=CrateZip
Comment=Browse and extract archives
Exec={command}
Terminal=false
Categories=Utility;Archiving;
""".encode(), 0o644)

    put(dolphin, f"""[Desktop Entry]
Type=Service
MimeType=application/zip;application/x-zip;application/x-7z-compressed;application/x-tar;application/gzip;application/x-compressed-tar;application/vnd.rar;application/x-rar;application/octet-stream;
Actions=SevenOpen;SevenExtract;
X-KDE-Submenu=CrateZip
X-KDE-MaxNumberOfUrls=1

[Desktop Action SevenOpen]
Name=Open archive
Exec={command} open %f

[Desktop Action SevenExtract]
Name=Extract here
Exec={command} extract-here %f
""".encode(), 0o755)

    for target, contents in current_scripts.items():
        put(target, contents, 0o755)
    for path in legacy_scripts:
        path.unlink(missing_ok=True)

    print(f"Installed CrateZip under {app}")
    print(f"To uninstall, run {shlex.quote(str(app / 'uninstall.py'))} --uninstall")


if __name__ == "__main__":
    main()
