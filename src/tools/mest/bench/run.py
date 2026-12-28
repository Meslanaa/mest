"""Compares two toolchains on size, speed and memory. Windows, Python 3.9 or later, no packages.

python run.py --rust <folder with rustc.exe and cargo.exe> --mest <the same for Mest>
              [--ripgrep <ripgrep source>] [--rounds 5] [--json out.json]
              [--also 0.2.0=<folder of an older Mest>]
Every program must print the same result with both, or the run stops.
"""
import argparse, ctypes, hashlib, json, os, re, shutil, statistics, subprocess, tempfile, time
from ctypes import wintypes as w
from pathlib import Path

HERE = Path(__file__).resolve().parent
a = argparse.ArgumentParser()
a.add_argument("--rust", type=Path, required=True); a.add_argument("--mest", type=Path, required=True)
a.add_argument("--ripgrep", type=Path); a.add_argument("--rounds", type=int, default=5); a.add_argument("--json", type=Path)
a.add_argument("--also", action="append", default=[], metavar="NAME=FOLDER")
a = a.parse_args()
TOOLS = {"rust": a.rust.resolve(), "mest": a.mest.resolve()}
TOOLS.update((n, Path(f).resolve()) for n, f in (x.split("=", 1) for x in a.also))
work = Path(tempfile.mkdtemp(prefix="mest-bench-")); out = {}

class Counters(ctypes.Structure):
    _fields_ = [("cb", w.DWORD), ("faults", w.DWORD)] + [(n, ctypes.c_size_t) for n in "peak ws a b c d page peakpage".split()]

def run(cmd, stdin=None, cwd=None):
    start = time.perf_counter()
    p = subprocess.Popen(cmd, stdin=stdin, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=cwd)
    text = b"".join(p.communicate()); ms = (time.perf_counter() - start) * 1e3
    if p.returncode: raise SystemExit(f"{cmd} failed with {p.returncode}")
    c = Counters(cb=ctypes.sizeof(Counters))
    ctypes.WinDLL("psapi").GetProcessMemoryInfo(w.HANDLE(int(p._handle)), ctypes.byref(c), c.cb)
    return ms, c.peak / 1e6, text

def build(name, source, exe, rounds):
    """Clean release builds, alternating between the toolchains; the first round is not counted."""
    times = {t: [] for t in TOOLS}
    for i in range(rounds + 1):
        for t, folder in TOOLS.items():
            target = work / t / name; shutil.rmtree(target, ignore_errors=True); start = time.perf_counter()
            env = {k: v for k, v in os.environ.items() if not k.startswith(("CARGO_PROFILE", "RUSTFLAGS"))}
            subprocess.run([folder / "cargo.exe", "build", "--release", "-q", "--target-dir", target], cwd=source, check=True,
                           env={**env, "RUSTC": str(folder / "rustc.exe")})
            if i: times[t].append(time.perf_counter() - start)
    exes = {t: work / t / name / "release" / exe for t in TOOLS}
    out[name] = {"size": {t: e.stat().st_size for t, e in exes.items()}, "build_s": {t: round(statistics.median(v), 2) for t, v in times.items()}}
    print(name, json.dumps(out[name]), flush=True); return exes

def measure(name, exes, args, rounds, key, value, stdin=None, cwd=None, also=None):
    """also = (name, value) takes a second number from the same runs."""
    vals, more, ram, results = {t: [] for t in TOOLS}, {t: [] for t in TOOLS}, {t: 0 for t in TOOLS}, set()
    for _ in range(rounds):
        for t in TOOLS:
            f = open(stdin, "rb") if stdin else None
            ms, peak, text = run([exes[t], *args], f, cwd); results.add(key(text)); vals[t].append(value(ms, text)); ram[t] = max(ram[t], peak)
            if also: more[t].append(also[1](ms, text))
    if len(results) != 1: raise SystemExit(f"{name}: the results differ")
    for n, d in [(name, vals)] + ([(also[0], more)] if also else []):
        out[n] = {"value": {t: round(statistics.median(v), 3) for t, v in d.items()}, "range": {t: [round(min(v), 3), round(max(v), 3)] for t, v in d.items()}, "peak_mb": {t: round(v, 1) for t, v in ram.items()}}
        print(n, json.dumps(out[n]), flush=True)

try:
    words = build("words", HERE / "words", "words.exe", 3)
    text = work / "input.txt"; text.write_text("\n".join(f"w{i * 7919 % 50021} mest rust" for i in range(1_000_000)))
    measure("words_run", words, [], a.rounds, bytes, lambda ms, _: ms, stdin=text)
    stress = build("stress", HERE / "stress", "stress.exe", 1)
    timed = lambda _, s: float(re.search(rb"time (\d+)", s)[1])
    for m in ("text", "tree", "sort", "threads", "data"):
        measure(m, stress, [m], a.rounds * 5 if m == "threads" else a.rounds, lambda s: re.split(rb"time ", s)[0], timed)
    # The single worst frame is mostly luck, so take the typical one and the slowest of 100.
    frame = lambda p: lambda _, s: float(re.search(p + rb" ([\d.]+)", s)[1])
    measure("game", stress, ["game"], 11, lambda s: re.split(rb"frame ", s)[0], frame(rb"p50"), also=("game_p99", frame(rb"p99")))
    if a.ripgrep:
        rg = build("ripgrep", a.ripgrep, "rg.exe", 1)
        lines = lambda s: hashlib.sha256(b"\n".join(sorted(s.splitlines()))).digest()
        measure("ripgrep_run", rg, ["-n", r"(unsafe|panic)\w*\s+[a-z_]{6,}\(", "compiler", "library"], 9, lines, lambda ms, _: ms, cwd=HERE.parents[3])
    if a.json: a.json.write_text(json.dumps(out, indent=1))
finally:
    shutil.rmtree(work, ignore_errors=True)
