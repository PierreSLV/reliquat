#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run export tasks in disposable homes and parse both formats independently."""
import csv
import json
import os
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
build = subprocess.check_output(
    ["cargo", "test", "--locked", "-p", "reliquat", "--no-run",
     "--message-format=json-render-diagnostics"], cwd=root)
exe, = (m["executable"] for m in map(json.loads, build.splitlines())
        if m.get("executable") and m["profile"]["test"] and m["target"]["name"] == "reliquat")

expected = None
for zone in ["Europe/Paris", "UTC", "America/New_York"]:
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        (home / ".export-test").touch()
        (home / ".config").mkdir()
        (home / ".config/user-dirs.dirs").write_text('XDG_DOWNLOAD_DIR="$HOME/Téléchargements"\n')
        subprocess.run(
            [exe, "--ignored", "--exact", "app::visual_tests::export_offline"],
            cwd=tmp, check=True, env={"PATH": os.environ["PATH"], "HOME": tmp,
            "TZ": zone, "LANG": "C.UTF-8", "COSMIC_EXPORT_TEST_HOME": tmp})
        data, = home.glob("*/Reliquat/*.json")
        sheet, = home.glob("*/Reliquat/*.csv")
        assert data.parent == sheet.parent and len(list(sheet.parent.iterdir())) == 2
        assert data.stat().st_mode & 0o777 == sheet.stat().st_mode & 0o777 == 0o600
        rows = json.loads(data.read_text())
        with sheet.open(newline="") as src:
            records = list(csv.DictReader(src))
        assert len(rows) == len(records) == 5
        for row, record in zip(rows, records):
            assert {k: "" if v is None else str(v) for k,v in row.items()} == record
        assert {r["metric"]: r["value"] for r in rows} == {
            "quota_used": 37.5, "input": 61, "output": 19, "cache_read": 15, "cache_creation": 8}
        if expected is not None:
            assert rows == expected
        expected = rows
        print(zone, data.parent.parent.name, "OK")
