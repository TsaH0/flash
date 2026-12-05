#!/usr/bin/env python3
"""PTY burst profile for Dragon: spaced keys vs. bursts written at once.

Usage: python3 bench/pty_burst.py target/release/dragon [--plugin FILE]
       [--init FILE] [--keys N] [MODE...]
`--plugin FILE` starts Dragon with that plugin, through a temporary init
script that loads it (Stage 12c; `--plugin` repeats); `--init FILE` passes
an init script of your own instead; `--env K=V`
sets a variable for Dragon (others starting DRAGON_ are cleared); `--keys N`
writes N keys in the typing modes (spaced: N writes; burst: N/32 writes
of 32 keys; default 300 and 1280). Mode `spaced-normal` writes the keys
of `--seq STR` (repeated) one at a time in normal mode (Stage 12b's
operator gate: `--seq dw`, against `--seq wd`).
Modes: spaced, burst (typing in insert mode), spaced-motion, burst-motion
(`jk` in normal mode), picker and picker-yes (Stage 11c-2: see
`run_picker`). One JSON
line per mode. `writes` counts the
writes attempted, those with output in their window (observed), those
with none (timeouts) and those whose output came after it (late); the
latency percentiles are of observed responses only, not of every key.
Only meaningful for typing: a `jk` burst ends where it began, and may
draw nothing.
Linux, standard library only. Each mode is its own Dragon process with
DRAGON_LATENCY_LOG set; the log is read after Dragon quits.
"""

import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time

now = time.perf_counter_ns
FIXTURE = "fn compute(_: u32, _: &str) -> u32 {\n    0\n}\n\nfn main() {\n" + "".join(
    f'    let value_{i} = compute({i}, "text"); // note\n' for i in range(25_000)
) + "}\n"


def drain(master, until, quiet_ns=None):
    """Reads until `until`, or until `quiet_ns` passes with no output.
    Returns (bytes, time of the last nonempty read or None)."""
    out, last = bytearray(), None
    while True:
        t = now()
        if t >= until:
            break
        wait = until - t
        if quiet_ns is not None and last is not None:
            wait = min(wait, last + quiet_ns - t)
            if wait <= 0:
                break
        if not select.select([master], [], [], wait / 1e9)[0]:
            if quiet_ns is not None and last is not None:
                break
            continue
        try:
            data = os.read(master, 1 << 16)
        except (BlockingIOError, OSError):
            break
        if not data:
            break
        out.extend(data)
        last = now()
    return bytes(out), last


def init_args(tmp, plugins=(), init=None):
    """`--init` for `init`, or for a script in `tmp` loading `plugins`."""
    if init and plugins:
        raise ValueError("--init and --plugin are mutually exclusive")
    if init and not Path(init).is_file():
        raise ValueError(f"missing init script: {init}")
    if plugins:
        for path in plugins:
            if not Path(path).is_file():
                raise ValueError(f"missing benchmark plugin: {path}")
        init = Path(tmp) / "bench-init.luau"
        init.write_text("local ed = ...\n" + "".join(
            f"ed:load_plugin({json.dumps(p)})\n" for p in plugins))
    return ["--init", str(init)] if init else []


def check_plugins(lines, plugins):
    """Whether the editor's exit log lists exactly the init script and
    `plugins` as loaded; fails if it lists others, so a plugin that failed
    to load (a typo, a load error) is not reported as measured (owner
    review of 12c). `None` from a binary too old to list them (before
    2026-11-29): the result says it is unverified."""
    if not plugins:
        return True
    run_line = next((l for l in lines if l.get("source") == "run"), {})
    if "plugins" not in run_line:
        print("warning: this binary does not report its plugins; unverified",
              file=sys.stderr)
        return None
    want = ["init", *(Path(p).stem for p in plugins)]
    got = run_line["plugins"]
    if got != want:
        raise RuntimeError(f"plugins loaded {got!r}, expected {want!r}")
    return True


def run(binary, mode, plugins=(), keys=None, extra_env=None, seq=None, init=None):
    with tempfile.TemporaryDirectory(prefix="dragon-burst-") as tmp:
        path = Path(tmp) / "medium.rs"
        path.write_text(FIXTURE)
        extra = init_args(tmp, plugins, init)
        log = Path(tmp) / "latency.jsonl"
        env = {k: v for k, v in os.environ.items() if not k.startswith("DRAGON_")}
        env.update(TERM="xterm-256color", XDG_CONFIG_HOME=tmp, XDG_CACHE_HOME=tmp,
                   XDG_DATA_HOME=tmp, XDG_STATE_HOME=tmp, DRAGON_LATENCY_LOG=str(log))
        env.update(extra_env or {})
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        os.set_blocking(master, False)
        child = subprocess.Popen(["setsid", binary, *extra, str(path)], cwd=tmp, env=env,
                                 stdin=slave, stdout=slave, stderr=subprocess.PIPE)
        try:
            deadline = now() + 10_000_000_000
            seen = bytearray()
            while not (b"medium.rs" in seen and
                       not termios.tcgetattr(slave)[3] & termios.ICANON):
                if child.poll() is not None or now() > deadline:
                    raise RuntimeError("no initial frame")
                seen.extend(drain(master, now() + 20_000_000)[0])
            drain(master, now() + 300_000_000)
            motion = mode.endswith("motion")
            normal = mode == "spaced-normal"
            if not motion and not normal:
                os.write(master, b"i")
                drain(master, now() + 100_000_000)
            # Per write: the time to its last output inside its window
            # (observed), or none in the window (a timeout). Output still
            # pending when the next write is due is counted as late for
            # the write before, and drained first, not given to the next.
            spans, attempted, timeouts, late = [], 0, 0, 0
            letters = b"jk" * 16 if motion else b"abcdefghijklmnopqrstuvwxyzABCDEF"
            if normal:
                unit = (seq or "jk").encode()
                letters = (unit * (32 // len(unit) + 1))[:32 - 32 % len(unit)]
            spaced = mode.startswith("spaced")
            writes = (keys or 300) if spaced else max(1, (keys or 1280) // 32)
            for i in range(writes):
                if drain(master, now())[0]:
                    late += 1
                t = now()
                width = len(letters)
                os.write(master, letters[i % width:i % width + 1] if spaced else letters)
                attempted += 1
                if spaced:
                    _, last = drain(master, t + 5_000_000)
                else:
                    _, last = drain(master, t + 200_000_000, quiet_ns=20_000_000)
                if last:
                    spans.append(last - t)
                else:
                    timeouts += 1
                if not spaced:
                    if drain(master, now() + 30_000_000)[0]:
                        late += 1
            os.write(master, b"\x1b")
            drain(master, now() + 50_000_000)
            os.write(master, b":q!\r")
            end = now() + 5_000_000_000
            while child.poll() is None and now() < end:
                drain(master, now() + 20_000_000)
            child.wait(timeout=5)
        finally:
            if child.poll() is None:
                child.kill()
            os.close(master)
            os.close(slave)
        lines = [json.loads(l) for l in log.read_text().splitlines()] if log.exists() else []
        inter = next((l for l in lines if l.get("source") == "interactive"), None)
        verified = check_plugins(lines, plugins)
        spans.sort()
        pick = lambda p: spans[min(len(spans) - 1, int(len(spans) * p))] if spans else None
        # Percentiles of the observed responses only: a write that timed
        # out or answered late is counted, not timed.
        return {"mode": mode, "writes": {"attempted": attempted, "observed": len(spans),
                "timeouts": timeouts, "late": late},
                "observed_write_to_last_output_ns": {"p50": pick(0.5), "p99": pick(0.99),
                "max": spans[-1] if spans else None}, "interactive": inter,
                "plugins_verified": verified}


class Screen:
    """The terminal as Dragon draws it: an 80x24 cell grid fed the pty
    output (cursor moves, erase line, clear, text; styles ignored)."""

    def __init__(self, w=80, h=24):
        self.w, self.h = w, h
        self.cells = [[" "] * w for _ in range(h)]
        self.x = self.y = 0
        self.pending = b""

    def feed(self, data):
        data = self.pending + data
        self.pending = b""
        i, n = 0, len(data)
        while i < n:
            b = data[i]
            if b == 0x1B:
                if i + 1 >= n:
                    self.pending = data[i:]
                    return
                if data[i + 1] != ord("["):
                    i += 2
                    continue
                j = i + 2
                while j < n and not (0x40 <= data[j] <= 0x7E):
                    j += 1
                if j >= n:
                    self.pending = data[i:]
                    return
                self.csi(data[i + 2:j].decode("latin-1"), chr(data[j]))
                i = j + 1
            elif b == 0x0D:
                self.x = 0
                i += 1
            elif b == 0x0A:
                self.y = min(self.y + 1, self.h - 1)
                i += 1
            elif b < 0x20:
                i += 1
            else:
                # One UTF-8 character (each drawn one cell wide here).
                size = 1 if b < 0x80 else 2 if b < 0xE0 else 3 if b < 0xF0 else 4
                if i + size > n:
                    self.pending = data[i:]
                    return
                ch = data[i:i + size].decode("utf-8", "replace")
                if self.x < self.w and self.y < self.h:
                    self.cells[self.y][self.x] = ch
                self.x += 1
                i += size

    def csi(self, params, final):
        # Private modes (`?`, `>`, `<`, `=`), cursor shapes (` q`): no cells.
        if params[:1] in ("?", ">", "<", "=") or " " in params:
            return
        nums = [int(p) if p else 0 for p in params.split(";")] if params else []
        if final == "H":
            row = (nums[0] if nums else 1) or 1
            col = (nums[1] if len(nums) > 1 else 1) or 1
            self.y, self.x = min(row - 1, self.h - 1), min(col - 1, self.w - 1)
        elif final == "K":
            for x in range(self.x, self.w):
                self.cells[self.y][x] = " "
        elif final == "J" and nums and nums[0] == 2:
            self.cells = [[" "] * self.w for _ in range(self.h)]

    def row(self, y):
        return "".join(self.cells[y])

    def query(self):
        """The picker's query, if one is drawn: the text after `> ` on
        the row that has it, up to the gap before the count."""
        for y in range(self.h):
            line = self.row(y)
            at = line.find("\u2502> ")
            if at >= 0:
                return line[at + 3:].split("  ")[0].rstrip()
        return None

    def first_row(self):
        """The picker's first list row: the row after its rule."""
        for y in range(self.h - 1):
            if "\u251c" in self.row(y) and "\u2500" in self.row(y):
                return self.row(y + 1)
        return ""


def run_picker(binary, heavy=False):
    """Stage 11c-2's gate: a picker over a 100,000-file walk while a
    command produces output during the measured window. Listing is sampled
    per answer; stream growth is measured only across the window.

    - The stream: `space x` runs a steady flood (`while :; do echo ...;
      done`, mode `picker`), which stays under the 16 MiB output cap for
      the run, or (`picker-yes`) `yes | head -c 50M`, which fills the cap
      at once and leaves a backlog taken 64 KiB a frame. Either is teed to
      a file, so the bytes it wrote during the measured keys are known;
      the app's `run` line counts the events handled while its output
      waited.
    - The walk: each of the ten rounds opens `space f` anew, so its keys
      overlap a fresh walk of the 100,002 files; the target sorts first
      (`a/zq7pick_target.rs`), so no key waits for the walk to reach it.
      Each answer records whether the walk was still listing (the
      count's total below 100,002 on screen).
    - The keys: `zq7pick` a key at a time, then backspace to empty, each
      sent when the last was answered. A write is answered only when the
      rendered screen (the pty output parsed into cells) shows it: the
      query line shows the prefix, and for the last key of `zq7pick`
      the list's first row shows the target. Writes not answered within
      2 s are counted apart."""
    with tempfile.TemporaryDirectory(prefix="dragon-picker-") as tmp:
        root = Path(tmp) / "tree"
        root.mkdir()
        for d in range(100):
            sub = root / f"d{d:03}"
            sub.mkdir()
            for f in range(1000):
                (sub / f"f{f:04}.rs").touch()
        (root / "a").mkdir()
        (root / "a" / "zq7pick_target.rs").write_text("fn target() {}\n")
        (root / "start.txt").write_text("start\n")
        log = Path(tmp) / "latency.jsonl"
        env = {k: v for k, v in os.environ.items() if not k.startswith("DRAGON_")}
        env.update(TERM="xterm-256color", XDG_CONFIG_HOME=tmp, XDG_CACHE_HOME=tmp,
                   XDG_DATA_HOME=tmp, XDG_STATE_HOME=tmp, DRAGON_LATENCY_LOG=str(log))
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        os.set_blocking(master, False)
        child = subprocess.Popen(["setsid", binary, "start.txt"], cwd=root, env=env,
                                 stdin=slave, stdout=slave, stderr=subprocess.PIPE)
        screen = Screen()

        def until(ok, limit_ns):
            """Feeds output as it arrives (no fixed slices, so the time is
            when the screen changed) until `ok()`; that time, or None."""
            end = now() + limit_ns
            while True:
                if ok():
                    return now()
                left = end - now()
                if left <= 0:
                    return None
                if not select.select([master], [], [], left / 1e9)[0]:
                    continue
                try:
                    data = os.read(master, 1 << 16)
                except (BlockingIOError, OSError):
                    continue
                screen.feed(data)

        answered, unanswered, slowest, during_walk = [], 0, None, 0

        def listing():
            """Whether the walk was still listing when the screen showed
            the answer: its `matched/total` total below every file."""
            for y in range(screen.h):
                line = screen.row(y)
                if "\u2502> " in line:
                    m = re.search(r"(\d+)/(\d+)", line)
                    return bool(m) and int(m.group(2)) < 100_002
            return False
        try:
            if until(lambda: "start" in screen.row(0), 10_000_000_000) is None:
                raise RuntimeError("no initial frame")
            stream = Path(tmp) / "stream.txt"
            source = "yes stream line | head -c 50M" if heavy else \
                "while :; do echo stream line; done"
            cmd = f" x{source} | tee {stream}\r"
            os.write(master, cmd.encode())
            # The command's own output in its pane.
            if until(lambda: any(screen.row(y).startswith("stream line") for y in range(24)),
                     5_000_000_000) is None:
                raise RuntimeError("the command did not start: "
                                   + "|".join(screen.row(y) for y in range(24)))
            word = "zq7pick"
            window_start, stream_start = now(), stream.stat().st_size
            for rnd in range(10):
                # A fresh walk for each round: close the last picker
                # (`esc` on its own read), open `space f`.
                if rnd:
                    os.write(master, b"\x1b")
                    if until(lambda: screen.query() is None, 2_000_000_000) is None:
                        raise RuntimeError("the picker did not close")
                os.write(master, b" f")
                if until(lambda: screen.query() == "", 5_000_000_000) is None:
                    raise RuntimeError("no picker")
                steps = [(word[:i + 1], word[i].encode()) for i in range(len(word))]
                steps += [(word[:i], b"\x7f") for i in range(len(word) - 1, -1, -1)]
                for k, (prefix, key) in enumerate(steps):
                    last = k == len(word) - 1

                    def shown(prefix=prefix, last=last):
                        return screen.query() == prefix and (
                            not last or "zq7pick_target.rs" in screen.first_row())

                    t = now()
                    os.write(master, key)
                    done = until(shown, 2_000_000_000)
                    if done is None:
                        unanswered += 1
                    else:
                        answered.append(done - t)
                        during_walk += listing()
                        if slowest is None or done - t > slowest["ns"]:
                            slowest = {"round": rnd, "step": k, "ns": done - t}
            window_ns = now() - window_start
            stream_bytes = stream.stat().st_size - stream_start
            os.write(master, b"\x1b")
            until(lambda: False, 100_000_000)
            os.write(master, b":q!\r")
            end = now() + 5_000_000_000
            while child.poll() is None and now() < end:
                drain(master, now() + 20_000_000)
            child.wait(timeout=5)
        finally:
            if child.poll() is None:
                child.kill()
            os.close(master)
            os.close(slave)
        lines = [json.loads(l) for l in log.read_text().splitlines()] if log.exists() else []
        by = {l.get("source"): l for l in lines}
        answered.sort()
        pick = lambda p: answered[min(len(answered) - 1, int(len(answered) * p))] if answered else None
        return {"mode": "picker-yes" if heavy else "picker", "writes": {"attempted": len(answered) + unanswered,
                "answered": len(answered), "unanswered": unanswered},
                "answered_write_to_screen_ns": {"p50": pick(0.5), "p99": pick(0.99),
                "max": answered[-1] if answered else None},
                "slowest": slowest,
                # Answers shown while the walk still listed.
                "answered_during_walk": during_walk,
                # The measured window, and what the command wrote in it.
                "window_ns": window_ns, "stream_bytes_in_window": stream_bytes,
                "interactive": by.get("interactive"), "picker": by.get("picker"),
                "run": by.get("run")}


if __name__ == "__main__":
    # Resolved here: the child starts in a temporary directory, where a
    # relative path would name nothing (review).
    binary = os.path.abspath(sys.argv[1])
    if not os.access(binary, os.X_OK):
        sys.exit(f"{sys.argv[1]}: not an executable")
    args, plugins, keys, modes, extra_env, seq = sys.argv[2:], [], None, [], {}, None
    init = None
    while args:
        arg = args.pop(0)
        if arg == "--plugin" and args:
            plugins.append(os.path.abspath(args.pop(0)))
        elif arg == "--init" and args:
            init = os.path.abspath(args.pop(0))
        elif arg == "--seq" and args:
            seq = args.pop(0)
        elif arg == "--env" and args:
            k, _, v = args.pop(0).partition("=")
            extra_env[k] = v
        elif arg == "--keys" and args:
            keys = int(args.pop(0))
        else:
            modes.append(arg)
    for mode in modes or ["spaced", "burst", "spaced-motion", "burst-motion"]:
        if mode.startswith("picker"):
            print(json.dumps(run_picker(binary, heavy=mode == "picker-yes")))
        else:
            out = run(binary, mode, plugins, keys, extra_env, seq, init)
            out["plugin"] = plugins or None
            out["init"] = init
            out["seq"] = seq
            out["env"] = extra_env
            print(json.dumps(out))
