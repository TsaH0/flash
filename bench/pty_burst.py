#!/usr/bin/env python3
"""PTY burst profile for Flash: spaced keys vs. bursts written at once.

Usage: python3 bench/pty_burst.py target/release/flash [MODE...]
Modes: spaced, burst (typing in insert mode), spaced-motion, burst-motion
(`jk` in normal mode). One JSON line per mode. write_to_last_output_ns
is only meaningful for typing: a `jk` burst ends where it began.
Linux, standard library only. Each mode is its own Flash process with
FLASH_LATENCY_LOG set; the log is read after Flash quits.
"""

import fcntl
import json
import os
from pathlib import Path
import pty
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


def run(binary, mode):
    with tempfile.TemporaryDirectory(prefix="flash-burst-") as tmp:
        path = Path(tmp) / "medium.rs"
        path.write_text(FIXTURE)
        log = Path(tmp) / "latency.jsonl"
        env = {k: v for k, v in os.environ.items() if not k.startswith("FLASH_")}
        env.update(TERM="xterm-256color", XDG_CONFIG_HOME=tmp, XDG_CACHE_HOME=tmp,
                   XDG_DATA_HOME=tmp, XDG_STATE_HOME=tmp, FLASH_LATENCY_LOG=str(log))
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        os.set_blocking(master, False)
        child = subprocess.Popen(["setsid", binary, str(path)], cwd=tmp, env=env,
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
            if not motion:
                os.write(master, b"i")
                drain(master, now() + 100_000_000)
            spans = []
            letters = b"jk" * 16 if motion else b"abcdefghijklmnopqrstuvwxyzABCDEF"
            if mode.startswith("spaced"):
                for i in range(300):
                    t = now()
                    os.write(master, letters[i % 32:i % 32 + 1])
                    _, last = drain(master, t + 5_000_000)
                    if last:
                        spans.append(last - t)
            else:
                for _ in range(40):
                    t = now()
                    os.write(master, letters)
                    _, last = drain(master, t + 200_000_000, quiet_ns=20_000_000)
                    if last:
                        spans.append(last - t)
                    drain(master, now() + 30_000_000)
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
        spans.sort()
        pick = lambda p: spans[min(len(spans) - 1, int(len(spans) * p))] if spans else None
        return {"mode": mode, "write_to_last_output_ns": {"p50": pick(0.5), "p99": pick(0.99),
                "max": spans[-1] if spans else None, "n": len(spans)}, "interactive": inter}


if __name__ == "__main__":
    for mode in sys.argv[2:] or ["spaced", "burst", "spaced-motion", "burst-motion"]:
        print(json.dumps(run(sys.argv[1], mode)))
