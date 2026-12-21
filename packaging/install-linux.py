#!/usr/bin/env python3
"""Install or uninstall CrateZip for the current Linux desktop user."""
import argparse
import io
import os
from pathlib import Path
import re
import shlex
import shutil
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
            shutil.copyfileobj(contents, staged)
            staged.flush()
            staging_path.chmod(mode)
            os.replace(staging_path, path)
        finally:
            staging_path.unlink(missing_ok=True)


def regular_file(path):
    return not path.is_symlink() and path.is_file()


def script_contents(executable, action):
    return f'#!/bin/sh\nexec {shlex.quote(str(executable))} {action} "$@"\n'.encode()


def menu_scripts(nautilus, gui, legacy_gui):
    current_scripts = {}
    legacy_scripts = []
    for label, action in (("Open archive", "open"), ("Extract here", "extract-here")):
        current_scripts[nautilus / f"CrateZip - {label}"] = (script_contents(gui, action), 0o755)
        contents = script_contents(legacy_gui, action)
        path = nautilus / f"Seven - {label}"
        if regular_file(path):
            with path.open("rb") as entry:
                if entry.read(len(contents) + 1) == contents:
                    legacy_scripts.append(path)
    return current_scripts, legacy_scripts


def remove_installation(app, paths):
    for path in paths:
        path.unlink(missing_ok=True)
    for path in (app / "bin", app):
        if path.exists() and not any(path.iterdir()):
            path.rmdir()


def desktop_entries(launcher_path, dolphin_path, gui):
    command = desktop_argument(gui)
    launcher = f"""[Desktop Entry]
Type=Application
Name=CrateZip
Icon=cratezip
Comment=Browse and extract archives
Exec={command}
Terminal=false
Categories=Utility;Archiving;
""".encode()

    dolphin = f"""[Desktop Entry]
Type=Service
MimeType=application/zip;application/x-zip;application/x-7z-compressed;application/x-tar;application/gzip;application/x-compressed-tar;application/vnd.rar;application/x-rar;application/octet-stream;
Actions=CrateZipOpen;CrateZipExtract;
Icon=cratezip
X-KDE-Submenu=CrateZip
X-KDE-MaxNumberOfUrls=1

[Desktop Action CrateZipOpen]
Name=Open archive
Exec={command} open %f

[Desktop Action CrateZipExtract]
Name=Extract here
Exec={command} extract-here %f
""".encode()

    return {
        launcher_path: (launcher, 0o644),
        dolphin_path: (dolphin, 0o755),
    }


def install_files(sources, entries):
    for path, (source, mode) in sources.items():
        with source.open("rb") as contents:
            put(path, contents, mode)
    for path, (contents, mode) in entries.items():
        put(path, io.BytesIO(contents), mode)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--uninstall", action="store_true", help="remove CrateZip and its menu actions")
    args = parser.parse_args()
    app_data = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    if not app_data.is_absolute():
        parser.error("XDG_DATA_HOME must be an absolute path")
    bundle = Path(__file__).resolve().parent
    app = app_data / "seven"
    gui = app / "bin/cratezip-gui"
    legacy_gui = app / "bin/seven-gui"
    uninstaller = app / "uninstall.py"
    sources = {
        gui: (bundle / "bin/cratezip-gui", 0o755),
        app / "bin/cratezip": (bundle / "bin/cratezip", 0o755),
        app_data / "icons/hicolor/256x256/apps/cratezip.png": (bundle / "CrateZip.png", 0o644),
    }
    scripts, legacy = menu_scripts(app_data / "nautilus/scripts", gui, legacy_gui)
    launcher = app_data / "applications/local.seven.rust.desktop"
    dolphin = app_data / "kio/servicemenus/local.seven.rust.desktop"
    if regular_file(uninstaller):
        legacy.extend((legacy_gui, app / "bin/seven-rust"))

    if args.uninstall:
        remove_installation(app, (launcher, dolphin, *scripts, *sources, *legacy, uninstaller))
        print("CrateZip and its file-manager actions were removed.")
        return

    if any(not source.is_file() for source, _ in sources.values()):
        parser.error("Extract the CrateZip installer archive before running this script")
    entries = desktop_entries(launcher, dolphin, gui) | scripts
    install_files(sources | {uninstaller: (Path(__file__), 0o755)}, entries)
    for path in legacy:
        path.unlink(missing_ok=True)
    print(f"Installed CrateZip under {app}")
    print(f"To uninstall, run {shlex.quote(str(uninstaller))} --uninstall")


if __name__ == "__main__":
    main()
