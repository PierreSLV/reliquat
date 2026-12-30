#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Install and update the Reliquat applet from source or a local bundle."""

import argparse
from contextlib import contextmanager, ExitStack
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import uuid

APP = "reliquat"
DESKTOP = "io.github.PierreSLV.Reliquat.desktop"
ICON = "io.github.PierreSLV.Reliquat.svg"
STATUSLINE = f"{APP}-statusline"
MANAGER = f"{APP}-manager"
PAYLOAD = {APP: 0o755, DESKTOP: 0o644, ICON: 0o644, STATUSLINE: 0o755, MANAGER: 0o755}
PACKAGE_FILES = {*PAYLOAD, "LICENSE", "NOTICE", "manifest.json"}
MAX_FILE = 128 * 1024 * 1024
ROOT = Path(__file__).resolve().parent.parent


def fail(message):
    raise ValueError(message)


def desktop_exec(path):
    value = str(path)
    if any(ord(c) < 32 for c in value):
        fail("The install prefix contains a control character.")
    # Desktop string escaping is applied before Exec argument quoting.
    value = "".join("\\" + c if c in '\\`$"' else c for c in value)
    return '"' + value.replace("\\", "\\\\").replace("%", "%%") + '"'


def checkout_root(path):
    root = Path(path).expanduser().resolve()
    if not (root / "scripts/manage-install.py").is_file() or not (root / "Cargo.lock").is_file():
        fail(f"No applet checkout found at {root}.")
    return root


def version(root):
    with (root / "Cargo.toml").open("rb") as source:
        return tomllib.load(source)["workspace"]["package"]["version"]


def source_files(root):
    subprocess.run(["cargo", "build", "--locked", "--release", "-p", APP], cwd=root, check=True)
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=root
    )
    target = Path(json.loads(metadata)["target_directory"])
    return {
        APP: target / "release" / APP,
        DESKTOP: root / "crates/applet/resources" / DESKTOP,
        ICON: root / "crates/applet/resources" / ICON,
        STATUSLINE: root / "scripts" / STATUSLINE,
        MANAGER: root / "scripts/manage-install.py",
        "LICENSE": root / "LICENSE",
        "NOTICE": root / "NOTICE",
    }


def digest(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def package(root, output):
    files = source_files(root)
    manifest = {
        "format": 1,
        "version": version(root),
        "system": platform.system(),
        "machine": platform.machine(),
        "sha256": {name: digest(path) for name, path in files.items()},
    }
    output = Path(output or f"{APP}-{version(root)}-linux-{platform.machine()}.tar.gz").resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        tmp = Path(tmp)
        manifest_path = tmp / "manifest.json"
        manifest_path.write_text(json.dumps(manifest, indent=2) + "\n")
        archive = tmp / "bundle.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            for name, path in {**files, "manifest.json": manifest_path}.items():
                tar.add(path, arcname=name, recursive=False)
        os.replace(archive, output)
    print(output)


def unpack(path, destination):
    seen = set()
    with tarfile.open(path, "r:gz") as tar:
        for member in tar:
            if (
                member.name not in PACKAGE_FILES
                or member.name in seen
                or member.type not in (tarfile.REGTYPE, tarfile.AREGTYPE)
                or member.size > (65536 if member.name == "manifest.json" else MAX_FILE)
            ):
                fail(f"Unexpected or oversized file in bundle: {member.name!r}")
            seen.add(member.name)
            with tar.extractfile(member) as source, (destination / member.name).open("wb") as target:
                shutil.copyfileobj(source, target)
    if seen != PACKAGE_FILES:
        fail("The bundle is incomplete.")
    manifest = json.loads((destination / "manifest.json").read_text())
    if not isinstance(manifest, dict) or manifest.get("format") != 1:
        fail("This bundle format is not supported.")
    if (manifest.get("system"), manifest.get("machine")) != (platform.system(), platform.machine()):
        fail("This bundle is for a different platform.")
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:[-+][\w.-]+)?", str(manifest.get("version"))):
        fail("The bundle version is invalid.")
    checksums = manifest.get("sha256")
    if not isinstance(checksums, dict) or checksums.keys() != PACKAGE_FILES - {"manifest.json"}:
        fail("The bundle checksum list is incomplete.")
    for name in checksums:
        if digest(destination / name) != checksums[name]:
            fail(f"Checksum mismatch: {name}")
    return manifest["version"]


class Layout:
    def __init__(self, prefix):
        default = Path.home() / ".local"
        prefix = Path(prefix or default).expanduser().resolve()
        standard = prefix == default.resolve()
        data = Path(os.environ.get("XDG_DATA_HOME") or default / "share") if standard else prefix / "share"
        state = Path(os.environ.get("XDG_STATE_HOME") or default / "state") if standard else prefix / "var/lib"
        self.state = state / APP / "installer"
        self.index = self.state / "state.json"
        self.files = {name: prefix / "bin" / name for name in (APP, STATUSLINE, MANAGER)}
        self.files[DESKTOP] = data / "applications" / DESKTOP
        self.files[ICON] = data / "icons/hicolor/scalable/apps" / ICON

    def metadata(self):
        try:
            return json.loads(self.index.read_text())
        except FileNotFoundError:
            return {}

    @contextmanager
    def lock(self):
        self.state.mkdir(mode=0o700, parents=True, exist_ok=True)
        with (self.state / "install.lock").open("a") as lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                fail("An installation or rollback is already in progress.")
            yield

    def write_metadata(self, metadata):
        fd, name = tempfile.mkstemp(prefix=".state-", dir=self.state)
        temp = Path(name)
        try:
            with os.fdopen(fd, "w") as out:
                json.dump(metadata, out)
                out.write("\n")
            os.replace(temp, self.index)
        finally:
            temp.unlink(missing_ok=True)

    def snapshot(self):
        folder = self.state / ("backup-" + uuid.uuid4().hex)
        folder.mkdir(mode=0o700)
        try:
            for name, path in self.files.items():
                if path.is_symlink() or (path.exists() and not path.is_file()):
                    fail(f"Expected a regular installed file at {path}.")
                if path.is_file():
                    shutil.copy2(path, folder / name)
        except BaseException:
            shutil.rmtree(folder)
            raise
        return folder

    def previous(self, metadata):
        item = metadata.get("previous")
        if not item:
            return None
        name = item.get("folder", "")
        if not re.fullmatch(r"backup-[0-9a-f]{32}", name):
            fail("Invalid rollback metadata.")
        folder = self.state / name
        if folder.is_symlink() or not folder.is_dir():
            fail("The previous installation files are missing.")
        return folder


def stage_files(layout, source, stack):
    result = {}
    for name, path in layout.files.items():
        src = source.get(name)
        if src is None:
            result[path] = None
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        fd, tmp_name = tempfile.mkstemp(prefix=".reliquat-", dir=path.parent)
        os.close(fd)
        temp = Path(tmp_name)
        stack.callback(temp.unlink, missing_ok=True)
        shutil.copy2(src, temp)
        result[path] = temp
    return result


def apply_files(files):
    for dst, tmp in files.items():
        if tmp is None:
            dst.unlink(missing_ok=True)
        else:
            os.replace(tmp, dst)


def replace_installation(layout, files, release, save_previous=True):
    """Replace only managed files and retain the prior generation."""
    meta = layout.metadata()
    previous = layout.previous(meta)
    backup = layout.snapshot()
    try:
        index = {"current": release}
        if save_previous and (backup / APP).is_file():
            index["previous"] = {"folder": backup.name, "release": meta.get("current", {})}
        with ExitStack() as stack:
            staged = stage_files(layout, files, stack)
            restore = stage_files(layout, {p.name: p for p in backup.iterdir()}, stack)
            try:
                apply_files(staged)
                layout.write_metadata(index)
            except BaseException:
                apply_files(restore)
                raise
    except BaseException:
        # Keep a copy available if restoration itself failed.
        print(f"Previous files saved at {backup}", file=sys.stderr)
        raise
    if "previous" not in index:
        shutil.rmtree(backup, ignore_errors=True)
    if previous:
        shutil.rmtree(previous, ignore_errors=True)


def panel_processes(binary, *, replaced=False):
    if not binary.is_file():
        return {}
    expected = binary.stat()
    result = {}
    for proc in Path("/proc").iterdir():
        if not proc.name.isdecimal():
            continue
        try:
            if proc.stat().st_uid != os.getuid():
                continue
            executable = proc / "exe"
            matches = os.readlink(executable) == f"{binary} (deleted)" if replaced else os.path.samestat(executable.stat(), expected)
            if not matches:
                continue
            env = (proc / "environ").read_bytes().split(b"\0")
        except OSError:
            continue
        # The panel sets these variables. Standalone instances have no output.
        identity = tuple(sorted(v for v in env if v.startswith((
            b"COSMIC_PANEL_OUTPUT=", b"COSMIC_PANEL_NAME=", b"COSMIC_PANEL_ANCHOR=",
        ))))
        if any(v.startswith(b"COSMIC_PANEL_OUTPUT=") for v in identity):
            result[int(proc.name)] = identity
    return result


def restart_panels(binary, previous, pins):
    for pid, identity in previous.items():
        already_running = set(panel_processes(binary))
        try:
            signal.pidfd_send_signal(pins[pid], signal.SIGTERM)
        except ProcessLookupError:
            if identity in panel_processes(binary).values():
                continue
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if any(current == identity and p not in already_running for p, current in panel_processes(binary).items()):
                break
            time.sleep(0.25)
        else:
            fail("Files installed. COSMIC has not relaunched one panel instance. Check the panel or run status.")


def pin_panels(stack, binary, include_current):
    previous = {}
    pins = {}
    for replaced in ([True, False] if include_current else [True]):
        for pid, identity in panel_processes(binary, replaced=replaced).items():
            try:
                descriptor = os.pidfd_open(pid)
            except ProcessLookupError:
                continue
            stack.callback(os.close, descriptor)
            if panel_processes(binary, replaced=replaced).get(pid) == identity:
                previous[pid], pins[pid] = identity, descriptor
    return previous, pins


def change(layout, files, release, restart, save_previous=True):
    binary = layout.files[APP]
    version_changed = binary.is_file() and APP in files and digest(binary) != digest(files[APP])
    with ExitStack() as stack:
        previous, pins = pin_panels(stack, binary, version_changed) if restart else ({}, {})
        replace_installation(layout, files, release, save_previous)
        restart_panels(binary, previous, pins)
    return len(previous)


def install(args, layout):
    old = layout.metadata().get("current", {})
    checkout = args.checkout or old.get("checkout")
    if not checkout and (ROOT / "scripts/manage-install.py").is_file():
        checkout = ROOT
    root = checkout_root(checkout) if checkout and (not args.package or args.checkout) else None
    if args.pull:
        if args.package or not root:
            fail("--pull requires a source checkout.")
        changes = subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=no"], cwd=root)
        if changes:
            fail("Commit or stash tracked changes before using --pull.")
        subprocess.run(["git", "pull", "--ff-only"], cwd=root, check=True)
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        if args.package:
            installed = unpack(Path(args.package), tmp)
            files = {name:tmp / name for name in PAYLOAD}
        else:
            if not root:
                fail("Specify --checkout DIR or --package ARCHIVE.")
            files = source_files(root)
            installed = version(root)
        # Render the launcher for this prefix, regardless of build origin.
        desktop = tmp / "launcher.desktop"
        text = files[DESKTOP].read_text()
        text, count = re.subn(r"^Exec=.*$", lambda _: "Exec=" + desktop_exec(layout.files[APP]), text, flags=re.M)
        if count != 1:
            fail("The bundle has an invalid desktop launcher.")
        desktop.write_text(text)
        files[DESKTOP] = desktop
        for name in PAYLOAD:
            target = tmp / (name + ".install")
            shutil.copyfile(files[name], target)
            target.chmod(PAYLOAD[name])
            files[name] = target
        release = {"version": installed, "checkout": str(root) if root else old.get("checkout")}
        with layout.lock():
            # A repeated installation keeps the previous generation.
            if all(p.is_file() and not p.is_symlink() and digest(p) == digest(files[name])
                   and p.stat().st_mode & 0o777 == PAYLOAD[name] for name, p in layout.files.items()):
                meta = layout.metadata()
                if meta.get("current") != release:
                    layout.write_metadata({**meta, "current": release})
                print(f"{APP} {installed} is already installed.")
                if not args.no_restart and args.action == "update":
                    binary = layout.files[APP]
                    with ExitStack() as stack:
                        previous, pins = pin_panels(stack, binary, False)
                        restart_panels(binary, previous, pins)
                    if previous:
                        print(f"COSMIC panel instances relaunched: {len(previous)}")
                return
            restarted = change(layout, files, release, not args.no_restart and args.action == "update")
        print(f"{APP} {installed} installed at {layout.files[APP]}.")
        if restarted:
            print(f"COSMIC panel instances relaunched: {restarted}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prefix", type=Path, help="Install prefix (default: ~/.local)")
    commands = parser.add_subparsers(dest="action", required=True)
    for action in ("install", "update"):
        cmd = commands.add_parser(action)
        cmd.add_argument("--checkout", type=Path, help="Path to a local source checkout")
        cmd.add_argument("--package", type=Path, help="Validated local release archive")
        cmd.add_argument("--no-restart", action="store_true", help="Leave running panel applets in place")
        if action == "update":
            cmd.add_argument("--pull", action="store_true", help="Fast-forward the checkout from its configured Git upstream")
        else:
            cmd.set_defaults(pull=False)
    commands.add_parser("status")
    rollback = commands.add_parser("rollback")
    rollback.add_argument("--no-restart", action="store_true")
    commands.add_parser("uninstall")
    bundle = commands.add_parser("package")
    bundle.add_argument("--checkout", type=Path, default=ROOT)
    bundle.add_argument("--output", type=Path)
    args = parser.parse_args()
    layout = Layout(args.prefix)
    if args.action == "package":
        package(checkout_root(args.checkout), args.output)
    elif args.action in ("install", "update"):
        install(args, layout)
    elif args.action == "status":
        meta = layout.metadata()
        current = meta.get("current", {})
        installed = (current.get("version") or "unrecorded") if layout.files[APP].is_file() else "not installed"
        print(f"{APP} {installed}")
        print(f"Binary: {layout.files[APP]}")
        print(f"Panel instances running this binary: {len(panel_processes(layout.files[APP]))}")
        if pending := panel_processes(layout.files[APP], replaced=True):
            print(f"Panel instances pending restart: {len(pending)}")
        if current.get("checkout"):
            print(f"Checkout: {current['checkout']}")
        if previous := meta.get("previous"):
            print(f"Rollback: {previous['release'].get('version', 'unrecorded')}")
    else:
        with layout.lock():
            if args.action == "rollback":
                meta = layout.metadata()
                previous = layout.previous(meta)
                if not previous or not (previous / APP).is_file():
                    fail("No previous installation is available.")
                files = {p.name: p for p in previous.iterdir()}
                # Keep the manager available after returning to a legacy build.
                if layout.files[MANAGER].is_file():
                    files[MANAGER] = layout.files[MANAGER]
                release = dict(meta["previous"]["release"])
                if not release.get("checkout"):
                    release["checkout"] = meta.get("current", {}).get("checkout")
                change(layout, files, release, not args.no_restart)
                print(f"Restored {APP} {release.get('version', '(unrecorded version)')}.")
            else:
                change(layout, {}, {}, False, save_previous=False)
                print(f"Removed the installed {APP} files.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, tarfile.TarError, subprocess.SubprocessError) as error:
        print(f"{APP}: {error}", file=sys.stderr)
        sys.exit(1)
