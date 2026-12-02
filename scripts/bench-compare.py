#!/usr/bin/env python3
"""Compares tablecli with other terminal database tools on the same SQLite
file: install size, time until the database is on screen, memory when idle,
and time and memory to show the result of a query over a large table.

    scripts/bench-compare.py                  # every tool found on PATH
    scripts/bench-compare.py --only tablecli,harlequin --runs 3 --rows 100000
    scripts/bench-compare.py --only tablecli,harlequin-10k,lazysql-10k   # the same row limit

Each tool runs with its default settings in a pseudo-terminal of 160 x 50
in a home directory of its own, so no settings or history of yours get in
the way. Every measured launch is the second one in its home (the first
only opens the database and quits), and one launch of each tool is made
per round, so a machine that speeds up or slows down treats them alike. The script answers the queries a terminal would (cursor position,
device attributes, background colour), waits for a text that shows the
tool is ready, types the query the way a user would, and reads the memory
of the tool and its child processes. It prints a Markdown table; each
figure is the median of --runs runs.

Needs Python 3.9 or newer (standard library only), macOS or Linux, `ps`,
a release build of tablecli (`cargo build --release`, or --tablecli PATH),
and whichever of the other tools are installed. Tools that aren't on PATH
are left out. Nothing is written outside a temporary directory.
"""

import argparse
import fcntl
import os
import pty
import re
import select
import shutil
import signal
import sqlite3
import statistics
import struct
import subprocess
import sys
import tempfile
import termios
import time

QUERY = b"select * from events"
# The first row of the result, as every tool prints it.
FIRST_ROW = re.compile(r"event 1\b")
ANSI = re.compile(
    rb"\x1b\[[0-9;?<>=!]*[ -/]*[@-~]"  # CSI
    rb"|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)"  # OSC
    rb"|\x1bP[^\x1b]*\x1b\\"  # DCS
    rb"|\x1b[()][0-9A-B]|\x1b[=>78DEHMc]"
)

ESC = b"\x1b"
# A tool with a setting that isn't its default: run only when --only names it.
NOT_DEFAULT = {"harlequin-10k", "lazysql-10k"}


def tools(db, tablecli):
    """name -> (command, ready pattern, keys that type and run QUERY).

    Keys are (bytes, pause after) steps; the time to the first row is
    counted from the last step, the key that runs the query.
    """
    # lazysql's row limit is a setting, not an option of the command.
    lazysql_10k = os.path.join(os.path.dirname(db), "lazysql-10k.toml")
    with open(lazysql_10k, "w", encoding="utf-8") as f:
        f.write("[application]\nmax_query_rows = 10000\n")
    return {
        "tablecli": (
            [tablecli, db],
            r"● bench\.db",
            [(QUERY, 0.3), (ESC + b"\r", 0)],  # Alt+Enter
        ),
        "harlequin": (
            ["harlequin", "-a", "sqlite", db],
            r"main db",
            [(QUERY, 0.3), (b"\n", 0)],  # Ctrl+J
        ),
        # Harlequin with tablecli's row limit instead of its own 100,000, for
        # a query that loads the same amount in both.
        "harlequin-10k": (
            ["harlequin", "-a", "sqlite", "--limit", "10000", db],
            r"main db",
            [(QUERY, 0.3), (b"\n", 0)],
        ),
        "lazysql": (
            ["lazysql", db],
            r"bench_db|bench\.db",
            [(b"\x05", 0.5), (QUERY, 0.3), (b"\x12", 0)],  # Ctrl+E, Ctrl+R
        ),
        # lazysql with tablecli's row limit instead of its own 1,000.
        "lazysql-10k": (
            ["lazysql", "-config", lazysql_10k, db],
            r"bench_db|bench\.db",
            [(b"\x05", 0.5), (QUERY, 0.3), (b"\x12", 0)],
        ),
        "rainfrog": (
            ["rainfrog", "--url", "sqlite://" + db],
            r"events",
            [(ESC + b"2", 0.3), (b"i", 0.2), (QUERY, 0.3), (ESC + b"\r", 0)],
        ),
        "sqlit": (
            ["sqlit", "connect", "sqlite", "--file-path", db],
            r"Connected to",
            [(b"q", 0.3), (b"i", 0.2), (QUERY, 0.3), (ESC, 0.3), (b"\r", 0)],
        ),
    }


def tree_rss_kib(pid):
    """Resident memory of `pid` and its descendants, in KiB."""
    out = subprocess.run(
        ["ps", "-axo", "pid=,ppid=,rss="], capture_output=True, text=True, check=False
    ).stdout
    children, rss = {}, {}
    for line in out.splitlines():
        parts = line.split()
        if len(parts) == 3:
            p, pp, r = (int(x) for x in parts)
            children.setdefault(pp, []).append(p)
            rss[p] = r
    total, todo = 0, [pid]
    while todo:
        p = todo.pop()
        total += rss.get(p, 0)
        todo.extend(children.get(p, []))
    return total


class Tui:
    """A program running in a pseudo-terminal."""

    def __init__(self, argv, home):
        env = dict(
            os.environ,
            TERM="xterm-256color",
            HOME=home,
            XDG_CONFIG_HOME=home + "/config",
            XDG_STATE_HOME=home + "/state",
            XDG_DATA_HOME=home + "/data",
            XDG_CACHE_HOME=home + "/cache",
        )
        self.start = time.monotonic()
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            try:
                os.execvpe(argv[0], argv, env)
            finally:
                os._exit(127)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 160, 0, 0))
        # Output so far as plain text (escape sequences removed, blanks
        # collapsed), and bytes held back because a sequence may be cut.
        self.text = ""
        self.held = b""

    def pump(self, seconds, until_output=False):
        """Reads output for up to `seconds` (or, with `until_output`, until
        some arrives); False once the program is gone."""
        end = time.monotonic() + seconds
        while True:
            left = end - time.monotonic()
            if left <= 0:
                return True
            ready, _, _ = select.select([self.fd], [], [], min(left, 0.02))
            if not ready:
                continue
            try:
                chunk = os.read(self.fd, 65536)
            except OSError:
                return False
            if not chunk:
                return False
            self.feed(chunk)
            # What a terminal answers: cursor position, device attributes,
            # background colour.
            # The colour first: a program that asks for it sends the device
            # attributes query after it and takes that answer as "no colour".
            if b"\x1b]11;?" in chunk:
                os.write(self.fd, b"\x1b]11;rgb:0000/0000/0000\x1b\\")
            if b"\x1b[6n" in chunk:
                os.write(self.fd, b"\x1b[1;1R")
            if b"\x1b[c" in chunk or b"\x1b[0c" in chunk:
                os.write(self.fd, b"\x1b[?62c")
            if until_output:
                return True

    def feed(self, chunk):
        data = self.held + chunk
        # An escape sequence cut by the end of the read waits for its rest.
        cut = data.rfind(b"\x1b", max(0, len(data) - 64))
        if cut >= 0 and not ANSI.match(data, cut):
            data, self.held = data[:cut], data[cut:]
        else:
            self.held = b""
        text = ANSI.sub(b" ", data).decode("utf-8", "replace")
        self.text += re.sub(r"\s+", " ", text)

    def wait_for(self, pattern, timeout, since=0):
        """Seconds (on the clock since launch) at which `pattern` first shows
        in the text printed after offset `since`, or None."""
        end = time.monotonic() + timeout
        seen = since
        while time.monotonic() < end:
            # Looked at as soon as it arrives, so the time is the program's.
            alive = self.pump(0.02, until_output=True)
            # Only what is new, with some overlap for a text cut in two.
            if pattern.search(self.text, max(since, seen - 200)):
                return time.monotonic() - self.start
            seen = len(self.text)
            if not alive:
                return None
        return None

    def settled_rss(self, at_most=20.0):
        """Memory once it stops growing (under 2% in a second)."""
        last = tree_rss_kib(self.pid)
        end = time.monotonic() + at_most
        while time.monotonic() < end:
            self.pump(1.0)
            now = tree_rss_kib(self.pid)
            if now <= last * 1.02:
                return max(now, last)
            last = now
        return last

    def send(self, data):
        os.write(self.fd, data)

    def kill(self):
        for target in (os.killpg, os.kill):
            try:
                target(self.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
        # A process can't finish exiting while its terminal still holds
        # output nobody read (macOS), so keep reading until it is gone.
        end = time.monotonic() + 10
        while time.monotonic() < end:
            try:
                if os.waitpid(self.pid, os.WNOHANG)[0]:
                    break
            except ChildProcessError:
                break
            self.pump(0.05)
        os.close(self.fd)


def one_run(argv, ready, keys, tmp):
    """One launch: (seconds to ready, idle KiB, seconds to first row, KiB
    with the result on screen); None for what didn't happen."""
    home = tempfile.mkdtemp(prefix="home-", dir=tmp)
    # A first launch in this home, not timed: what a tool writes the first
    # time it runs (settings, caches, the list of its plugins) is there for
    # the launch that counts, as it is every day after the first.
    first = Tui(argv, home)
    try:
        if first.wait_for(re.compile(ready), 60) is None:
            return None, None, None, None
        first.pump(0.5)
    finally:
        first.kill()
    tui = Tui(argv, home)
    try:
        t_ready = tui.wait_for(re.compile(ready), 60)
        if t_ready is None:
            return None, None, None, None
        idle = tui.settled_rss(6)
        for data, pause in keys[:-1]:
            tui.send(data)
            tui.pump(pause)
        since = len(tui.text)
        sent = time.monotonic() - tui.start
        tui.send(keys[-1][0])
        t_row = tui.wait_for(FIRST_ROW, 60, since)
        if t_row is None:
            return t_ready, idle, None, None
        return t_ready, idle, t_row - sent, tui.settled_rss()
    finally:
        tui.kill()
        shutil.rmtree(home, ignore_errors=True)


def install_size(exe):
    """Bytes on disk: the binary, or the whole virtual environment of a
    Python tool (the Python interpreter itself not counted)."""
    real = os.path.realpath(exe)
    with open(real, "rb") as f:
        script = f.read(2) == b"#!"
    if not script:
        return os.path.getsize(real)
    folder = os.path.dirname(real)
    while folder != os.path.dirname(folder):
        if os.path.exists(os.path.join(folder, "pyvenv.cfg")):
            out = subprocess.run(["du", "-sk", folder], capture_output=True, text=True, check=False).stdout
            return int(out.split()[0]) * 1024
        folder = os.path.dirname(folder)
    return os.path.getsize(real)


def version(name, exe):
    semver = re.compile(r"\d+\.\d+\.\d+(?:-(?:rc|alpha|beta)[.\d]*)?")
    flag = "-version" if name.startswith("lazysql") else "--version"
    out = subprocess.run([exe, flag], capture_output=True, text=True, check=False)
    found = semver.search(out.stdout + out.stderr)
    if not found and shutil.which("go"):
        # A Go program installed with `go install` knows its module version.
        out = subprocess.run(["go", "version", "-m", exe], capture_output=True, text=True, check=False)
        found = semver.search(" ".join(line for line in out.stdout.splitlines() if "\tmod\t" in line))
    return found.group(0) if found else "?"


def make_db(path, rows):
    con = sqlite3.connect(path)
    con.execute("CREATE TABLE events (id INTEGER PRIMARY KEY, name TEXT, amount REAL, created TEXT, payload TEXT)")
    con.execute(
        """WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?)
           INSERT INTO events
           SELECT i, 'event ' || i, i * 0.25, datetime(1700000000 + i, 'unixepoch'),
                  '{"user": ' || (i % 1000) || ', "tags": ["a", "b"]}'
           FROM n""",
        (rows,),
    )
    con.commit()
    con.close()


def median(values):
    values = [v for v in values if v is not None]
    return statistics.median(values) if values else None


def mib(n_bytes):
    return "n/a" if n_bytes is None else f"{n_bytes / 1048576:.0f} MiB" if n_bytes >= 10 * 1048576 else f"{n_bytes / 1048576:.1f} MiB"


def secs(s):
    return "n/a" if s is None else f"{s * 1000:.0f} ms" if s < 1 else f"{s:.2f} s"


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    built = os.path.join(here, "..", "target", "release", "tablecli")
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--rows", type=int, default=1_000_000, help="rows in the test table (default 1,000,000)")
    ap.add_argument("--runs", type=int, default=5, help="runs per tool; the median is reported (default 5)")
    ap.add_argument("--only", help="comma-separated tool names")
    ap.add_argument("--tablecli", default=built if os.path.exists(built) else "tablecli", help="the tablecli binary")
    args = ap.parse_args()

    tmp = tempfile.mkdtemp(prefix="tablecli-compare-")
    try:
        db = os.path.join(tmp, "bench.db")
        print(f"Generating a SQLite database with {args.rows:,} rows…", file=sys.stderr)
        make_db(db, args.rows)
        wanted = args.only.split(",") if args.only else None
        results = {}
        found = {}
        for name, (argv, ready, keys) in tools(db, args.tablecli).items():
            if (name not in wanted) if wanted else (name in NOT_DEFAULT):
                continue
            exe = shutil.which(argv[0])
            if exe is None:
                print(f"{name}: not found, left out", file=sys.stderr)
                continue
            found[name] = (exe, argv, ready, keys)
        # One launch of each tool per round, not all launches of one tool
        # and then the next: when the machine speeds up or slows down
        # during the measurement, every tool gets its share of both.
        runs = {name: [] for name in found}
        for i in range(args.runs + 1):
            for name, (_, argv, ready, keys) in found.items():
                run = one_run(argv, ready, keys, tmp)
                print(f"{name} run {i}: {run}", file=sys.stderr)
                # The first launch warms the disk cache (and writes Python's
                # bytecode); it isn't counted.
                if i > 0:
                    runs[name].append(run)
        for name, (exe, *_) in found.items():
            results[name] = (
                version(name, exe),
                install_size(exe),
                *(median([r[k] for r in runs[name]]) for k in range(4)),
            )
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    names = list(results)
    print("| Measure | " + " | ".join(names) + " |")
    print("|---|" + "---|" * len(names))
    rows = [
        ("Version", lambda r: r[0]),
        ("Install size", lambda r: mib(r[1])),
        ("Start until the database is on screen", lambda r: secs(r[2])),
        ("Memory, idle", lambda r: mib(None if r[3] is None else r[3] * 1024)),
        (f"`select *` over {args.rows:,} rows: first rows on screen", lambda r: secs(r[4])),
        ("Memory with that result on screen", lambda r: mib(None if r[5] is None else r[5] * 1024)),
    ]
    for label, cell in rows:
        print(f"| {label} | " + " | ".join(cell(results[n]) for n in names) + " |")


if __name__ == "__main__":
    main()
