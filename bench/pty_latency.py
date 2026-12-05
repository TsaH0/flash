#!/usr/bin/env python3
"""Compare Dragon, clean Neovim, and optionally Mitos on the Stage 10 workload.

Run from the repository root after a release build:
    python3 bench/pty_latency.py > bench/results/neovim-pty.jsonl
    MITOS_RUNTIME=/path/to/runtime python3 bench/pty_latency.py --mitos /path/to/ms

Linux, Python standard library only. Measures time to any PTY output within each
5 ms input window, not a verified response to that key. Late redraws from a
previous key or background work can contribute; empty windows are counted apart.
"""

import argparse
import collections
import errno
import fcntl
import json
import os
from pathlib import Path
import platform
import pty
import select
import shutil
import struct
import subprocess
import tempfile
import termios
import time


KEYS = [("x", b"x"), ("y", b"y"), ("backspace", b"\x7f"),
        ("down", b"\x1b[B"), ("right", b"\x1b[C"), ("z", b"z"),
        ("enter", b"\r"), ("up", b"\x1b[A")]
COUNT = 500
INTERVAL_NS = 5_000_000
TERM = "xterm-256color"
FIXTURE = "fn compute(_: u32, _: &str) -> u32 {\n    0\n}\n\nfn main() {\n" + "".join(
    f'    let value_{i} = compute({i}, "text"); // note\n' for i in range(25_000)
) + "}\n"
now = time.perf_counter_ns


def drain(master, until):
    """Timestamp nonempty PTY reads in an observation window."""
    chunks = []
    while (remaining := until - now()) > 0:
        if not select.select([master], [], [], remaining / 1e9)[0]:
            break
        try:
            data = os.read(master, 65536)
        except BlockingIOError:
            continue
        except OSError as exc:
            if exc.errno != errno.EIO:
                raise
            break  # PTY master after editor exit
        if not data:
            break
        chunks.append((now(), data))
    return chunks


def stats(values):
    values = sorted(values)
    if not values:
        return {"n": 0}
    return {"n": len(values), **{
        label: values[min(int(len(values) * q), len(values) - 1)]
        for label, q in [("p50_ns", .50), ("p95_ns", .95), ("p99_ns", .99), ("max_ns", 1)]
    }}


def run(editor, command, trial, extension="rs"):
    with tempfile.TemporaryDirectory(prefix="editor-pty-") as tmp:
        path = Path(tmp) / f"medium.{extension}"
        path.write_text(FIXTURE)
        env = {k: v for k, v in os.environ.items() if not k.startswith("DRAGON_")}
        env.update(TERM=TERM, XDG_CONFIG_HOME=tmp, XDG_CACHE_HOME=tmp,
                   XDG_DATA_HOME=tmp, XDG_STATE_HOME=tmp, DRAGON_RENDER="cells")
        if editor == "mitos":
            config = Path(tmp) / "config.toml"
            config.write_text("[editor.lsp]\nenable = false\n")
            command = [*command, "--strict", "--config", str(config)]
        master, slave = pty.openpty()
        try:
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
            os.set_blocking(master, False)
            with subprocess.Popen(["setsid", *command, str(path)], cwd=tmp, env=env,
                                  stdin=slave, stdout=slave, stderr=subprocess.PIPE) as child:
                try:
                    deadline = now() + 10_000_000_000
                    startup = bytearray()
                    while not (path.name.encode() in startup and
                               not termios.tcgetattr(slave)[3] & termios.ICANON):
                        if child.poll() is not None or now() >= deadline:
                            raise RuntimeError(f"{editor} did not reach its initial frame")
                        startup.extend(b"".join(b for _, b in drain(master, now() + 20_000_000)))
                    startup.extend(b"".join(b for _, b in drain(master, now() + 250_000_000)))
                    if editor == "mitos":
                        # Wait for the mode indicator: Mitos probes the terminal on startup.
                        for _ in range(5):
                            os.write(master, b"\x1b")
                            drain(master, now() + 100_000_000)
                            os.write(master, b"i")
                            response = b"".join(b for _, b in drain(master, now() + 100_000_000))
                            startup.extend(response)
                            if b"INS" in response:
                                break
                        else:
                            raise RuntimeError("Mitos did not report insert mode")
                    else:
                        os.write(master, b"i")
                        startup.extend(b"".join(b for _, b in drain(master, now() + 100_000_000)))
                    application_arrows = startup.rfind(b"\x1b[?1h") > startup.rfind(b"\x1b[?1l")
                    first, last, printable_first, gaps = [], [], [], []
                    missing = collections.Counter()
                    previous = None
                    for i in range(COUNT):
                        name, key = KEYS[i % len(KEYS)]
                        if application_arrows and key.startswith(b"\x1b["):
                            key = b"\x1bO" + key[-1:]
                        sent = now()
                        os.write(master, key)
                        if previous is not None:
                            gaps.append(sent - previous)
                        previous = sent
                        until = sent + INTERVAL_NS
                        chunks = drain(master, until)
                        arrivals = [t for t, _ in chunks if t <= until]
                        if arrivals:
                            first.append(arrivals[0] - sent)
                            last.append(arrivals[-1] - sent)
                            if name in {"x", "y", "z"}:
                                printable_first.append(arrivals[0] - sent)
                        else:
                            missing[name] += 1
                    quiet_chunks = drain(master, now() + 50_000_000)
                    if editor == "mitos":
                        os.write(master, b"\x1b")
                        drain(master, now() + 100_000_000)
                        os.write(master, b":w\r")
                    elif editor == "dragon":
                        os.write(master, b"\x03:w\r")  # C-c leaves insert mode.
                    else:
                        os.write(master, b"\x1b:w\r")
                    deadline = now() + 30_000_000_000
                    edited = FIXTURE
                    while edited == FIXTURE and now() < deadline:
                        drain(master, now() + 100_000_000)
                        edited = path.read_text()
                    if edited == FIXTURE:
                        return {"source": "pty_error", "editor": editor, "trial": trial,
                                "keys_sent": COUNT, "keys_with_output": len(first),
                                "no_output_by_next_deadline": dict(missing),
                                "post_typing_chunks": len(quiet_chunks),
                                "error": "edited file not saved within 30 s"}
                    # Outside timing: check the editor actually applied the typing, and
                    # backspace/escape sequences did not leave literal junk in the buffer.
                    counts = tuple(edited.count(c) - FIXTURE.count(c) for c in "xyz")
                    assert counts in {(63, 0, 62), (63, 1, 62)}, (editor, counts)
                    for c in "\x1b[]OABC":
                        assert edited.count(c) == FIXTURE.count(c), (editor, repr(c))
                    os.write(master, b":q\r")
                    drain(master, now() + 100_000_000)
                    child.wait(timeout=5)
                    if child.returncode:
                        raise RuntimeError(f"{editor} exited {child.returncode}")
                finally:
                    if child.poll() is None:
                        child.kill()
        finally:
            os.close(master)
            os.close(slave)
    return {"source": "pty", "editor": editor, "trial": trial, "keys_sent": COUNT,
            "first": stats(first), "last": stats(last), "printable_first": stats(printable_first),
            "input_intervals": stats(gaps),
            "no_output_by_next_deadline": dict(missing), "post_typing_chunks": len(quiet_chunks)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dragon", type=Path, default=Path("target/release/dragon"))
    parser.add_argument("--nvim", default="nvim")
    parser.add_argument("--mitos", help="Mitos executable (ms in the official tarball)")
    parser.add_argument("--trials", type=int, default=6, help="runs per editor")
    parser.add_argument("--extension", choices=("rs", "txt"), default="rs",
                        help="fixture extension; txt isolates plain-text editing")
    args = parser.parse_args()
    if args.trials < 1:
        parser.error("--trials must be positive")
    nvim = shutil.which(args.nvim)
    if nvim is None:
        parser.error(f"{args.nvim} not found")
    commands = {"dragon": [str(args.dragon.resolve())], "neovim": [os.path.abspath(nvim), "--clean"]}
    extra = {}
    if args.mitos:
        mitos = shutil.which(args.mitos)
        if mitos is None:
            parser.error(f"{args.mitos} not found")
        commands["mitos"] = [os.path.abspath(mitos)]
        extra = {"mitos_version": subprocess.check_output([mitos, "--version"], text=True).strip(),
                 "mitos_runtime": os.environ.get("MITOS_RUNTIME"), "mitos_lsp": False}
    cpu = next((line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                if line.startswith("model name")), "unknown")
    print(json.dumps({"source": "metadata", "cpu": cpu, "os": platform.platform(),
                      "dragon_commit": subprocess.check_output(["git", "rev-parse", "--short", "HEAD"], text=True).strip(),
                      "neovim_version": subprocess.check_output([nvim, "--version"], text=True).splitlines()[:2],
                      "commands": commands, "terminal": TERM, "rows": 24, "cols": 80,
                      "fixture_bytes": len(FIXTURE), "fixture_extension": args.extension,
                      "interval_ns": INTERVAL_NS,
                      "measurement": "time to any PTY output in the input window, not key-response latency",
                      **extra}), flush=True)
    failed = False
    for trial in range(1, args.trials + 1):
        editors = tuple(commands)
        offset = (trial - 1) % len(editors)
        order = editors[offset:] + editors[:offset]
        for editor in order:
            result = run(editor, commands[editor], trial, args.extension)
            print(json.dumps(result), flush=True)
            failed |= result["source"] == "pty_error"
    if failed:
        raise SystemExit("Some runs did not finish; see pty_error records.")


if __name__ == "__main__":
    main()
