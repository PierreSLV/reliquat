#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Linux idle benchmark. Isolated homes, no panel rendering or cloud calls."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser()
parser.add_argument("--short", action="store_true", help="Run a 70 second storage check")
short = parser.parse_args().short
root = Path(__file__).resolve().parents[1]
build = subprocess.check_output(["cargo", "test", "--locked", "--release", "-p",
    "reliquat", "--no-run", "--message-format=json-render-diagnostics"], cwd=root)
exe, = (m["executable"] for m in map(json.loads, build.splitlines())
        if m.get("executable") and m["profile"]["test"] and m["target"]["name"] == "reliquat")

def sample(pid):
    proc = Path("/proc") / str(pid)
    stats = (proc / "stat").read_text().split()
    rss = int((proc / "statm").read_text().split()[1]) * os.sysconf("SC_PAGE_SIZE")
    io = dict(line.split(": ") for line in (proc / "io").read_text().splitlines())
    return (int(stats[13]) + int(stats[14])) / os.sysconf("SC_CLK_TCK"), rss, int(io["write_bytes"]), int(io["wchar"])

# Fedora commonly mounts /tmp on tmpfs, which hides storage traffic.
# Use the local build volume and report logical writes separately.
storage = root / "target"
storage.mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(dir=storage) as tmp:
    runs = {}
    for profile in ("online", "local", "mixed"):
        for history in (False, True):
            home = Path(tmp) / (profile + str(int(history)))
            home.mkdir()
            (home / ".idle-test").touch()
            conf = home / ".config/reliquat"
            conf.mkdir(parents=True)
            online = str(profile != "local").lower()
            local = str(profile != "online").lower()
            (conf / "config.toml").write_text(f"[providers]\nclaude={online}\ncodex={online}\n[local]\ngpu={local}\nollama={local}\n")
            if history:
                import sqlite3
                folder = home / ".local/share/reliquat/history"
                folder.mkdir(mode=0o700, parents=True)
                db = folder / "usage.sqlite3"
                db.touch(mode=0o600)
                con = sqlite3.connect(db)
                con.executescript("CREATE TABLE prefs(id INTEGER PRIMARY KEY,since INTEGER,detail INTEGER,days INTEGER);INSERT INTO prefs VALUES(1,1,0,30);")
                con.close()
            proc = subprocess.Popen([exe,"--ignored","--exact","app::idle_profile"], cwd=home,
                env={"HOME":str(home),"COSMIC_IDLE_HOME":str(home),"PATH":os.environ["PATH"],
                **({"COSMIC_IDLE_SHORT": "1"} if short else {})})
            runs[profile,history] = proc, []
    time.sleep(2)
    print("Sampling steady state",flush=True)
    for _ in range(67 if short else 597):
        for proc, values in runs.values():
            assert proc.poll() is None
            values.append(sample(proc.pid))
        time.sleep(1)
    for key,(proc, values) in runs.items():
        assert proc.wait()==0
        print(key, "CPU seconds, average RSS bytes, kernel write_bytes, logical wchar",
              values[-1][0]-values[0][0],sum(v[1] for v in values)//len(values),values[-1][2]-values[0][2], values[-1][3]-values[0][3])
