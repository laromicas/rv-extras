#!/usr/bin/env python3
"""Time the Python and Rust versions of rvcache / rvfind side by side and check
that they give the same results. Nothing in rv_extras is changed: the test
databases and exports go to a separate folder (default ~/.cache/rv_extras-bench).

    python3 tools/bench.py --config config.ini          # everything (about 25 minutes)
    python3 tools/bench.py --skip-update   # reuse the test databases from a previous run
    python3 tools/bench.py --skip-export   # skip the full CSV export (large files)
    python3 tools/bench.py --runs 5        # repeat each quick command 5 times (best is kept)

It needs your real cache (from --config) and the built programs (--rust-bin).
Results are printed and saved to benchmark_results.md in the test folder.
"""
import argparse
import hashlib
import os
import shlex
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(ROOT / "python"))
import rvconfig  # noqa: E402

EXE = ".exe" if os.name == "nt" else ""
# filled in by main() from --config and --rust-bin
PY_FIND = PY_CACHE = RS_FIND = RS_CACHE = None

# searches: (label, arguments, runs) - runs None means --runs
SEARCHES = [
    ("hash crc", ["hash", "a20dfb04"], None),
    ("hash sha1 -v", ["hash", "1176c7f11cf99db3106d338e651464b713132cff", "-v"], None),
    ("name, indexed", ["name", "*zelda*usa*"], None),
    ("name, all results", ["name", "*zelda*", "--limit", "0"], None),
    ("name --missing", ["name", "zelda", "--missing", "--limit", "0"], None),
    ("name --under, json", ["name", "*(USA)*.chd", "--under", r"RomVault\Consoles", "--output", "json"], None),
    ("name --mia", ["name", "*(japan)*", "--mia", "--limit", "0"], None),
    ("name, full scan", ["name", "*zq*", "--limit", "0"], 1),
    ("serial", ["serial", "SLPM 80238"], None),
    ("serial wildcard --missing", ["serial", "SLPM*", "--missing", "--limit", "0"], None),
    ("dupes", ["dupes", "--limit", "0"], None),
    ("dupes --partial --files", ["dupes", "--partial", "--files", "--limit", "0"], None),
    ("dupes json", ["dupes", "--output", "json"], None),
    ("name, csv", ["name", "*(europe)*", "--csv", "{csv}"], None),
]


def peak_run(cmd):
    """Run a command, return (seconds, peak MiB, exit code, stdout bytes, stderr bytes).

    Output goes to files (not pipes) so a slow reader never holds the program up,
    and os.wait4 gives this one child's peak memory.
    """
    out_path, err_path = Path(BENCH) / ".stdout", Path(BENCH) / ".stderr"
    with open(out_path, "wb") as out_f, open(err_path, "wb") as err_f:
        start = time.perf_counter()
        p = subprocess.Popen(cmd, stdout=out_f, stderr=err_f, stdin=subprocess.DEVNULL)
        _, status, usage = os.wait4(p.pid, 0)
        seconds = time.perf_counter() - start
    p.returncode = os.waitstatus_to_exitcode(status)  # stops Popen's own wait from complaining
    return seconds, usage.ru_maxrss / 1024, p.returncode, out_path.read_bytes(), err_path.read_bytes()


def sha1_file(path):
    h = hashlib.sha1()
    with open(path, "rb") as f:
        while chunk := f.read(1 << 24):
            h.update(chunk)
    return h.hexdigest()


def fmt_s(s):
    return f"{s:.2f} s" if s < 100 else f"{s:.0f} s ({s / 60:.1f} min)"


class Report:
    def __init__(self):
        self.rows = []
        self.notes = []

    def add(self, label, py, rs, same):
        (pt, pm), (rt, rm) = py, rs
        speed = pt / rt if rt else float("inf")
        self.rows.append((label, pt, pm, rt, rm, speed, same))
        print(f"  {label:<28} python {fmt_s(pt):>16} {pm:>7.0f} MiB | rust {fmt_s(rt):>16} {rm:>7.0f} MiB"
              f" | {speed:6.1f}x | {'same output' if same else 'OUTPUT DIFFERS'}", flush=True)

    def note(self, text):
        self.notes.append(text)
        print(f"  {text}", flush=True)

    def markdown(self, header):
        lines = [header, "", "| Test | Python | Rust | Speed-up | Peak memory (Py / Rust) | Same result |",
                 "|---|---:|---:|---:|---:|:-:|"]
        for label, pt, pm, rt, rm, speed, same in self.rows:
            lines.append(f"| {label} | {fmt_s(pt)} | {fmt_s(rt)} | {speed:.1f}x | {pm:,.0f} / {rm:,.0f} MiB |"
                         f" {'yes' if same else '**NO**'} |")
        if self.notes:
            lines += ["", *[f"- {n}" for n in self.notes]]
        return "\n".join(lines) + "\n"


def best_of(cmd, runs):
    """Run several times; return (best seconds, peak MiB, output of the last run)."""
    best, peak, result = None, 0, None
    for _ in range(runs):
        seconds, mib, code, out, err = peak_run(cmd)
        best = seconds if best is None else min(best, seconds)
        peak = max(peak, mib)
        result = (code, out, err)
    return best, peak, result


def main():
    global BENCH
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--dir", default=str(Path.home() / ".cache" / "rv_extras-bench"),
                    help="folder for test databases and exports")
    ap.add_argument("--runs", type=int, default=3, help="runs of each quick command (best kept)")
    ap.add_argument("--skip-update", action="store_true", help="reuse test databases from a previous run")
    ap.add_argument("--skip-export", action="store_true", help="skip the full CSV export test")
    ap.add_argument("--config", help="config file naming your cache (default: python/config.ini)")
    ap.add_argument("--rust-bin", default=str(ROOT / "rust" / "target" / "release"),
                    help="folder holding the built rvfind and rvcache")
    args = ap.parse_args()
    global PY_FIND, PY_CACHE, RS_FIND, RS_CACHE
    config = ["--config", str(Path(args.config).resolve())] if args.config else []
    PY_FIND = [sys.executable, str(ROOT / "python" / "rvfind.py"), *config]
    PY_CACHE = [sys.executable, str(ROOT / "python" / "rvcache.py"), *config]
    RS_FIND = [str(Path(args.rust_bin) / f"rvfind{EXE}"), *config]
    RS_CACHE = [str(Path(args.rust_bin) / f"rvcache{EXE}"), *config]
    BENCH = args.dir
    bench = Path(args.dir)
    bench.mkdir(parents=True, exist_ok=True)
    for exe in (RS_FIND[0], RS_CACHE[0]):
        if not os.access(exe, os.X_OK):
            sys.exit(f"{exe} not found: build first (cargo build --release in rust/)")
    settings = rvconfig.load(args.config)
    cache = settings.cache
    py_db, rs_db = bench / "py.db", bench / "rs.db"
    report = Report()

    print(f"Cache: {cache} ({cache.stat().st_size / 2**30:.1f} GiB)\nTest folder: {bench}\n")
    print("Reading the cache once so both programs start with it in memory ...", flush=True)
    with open(cache, "rb") as f:
        while f.read(1 << 26):
            pass

    print("\nrvcache: summary")
    py = best_of(PY_CACHE, args.runs)
    rs = best_of(RS_CACHE, args.runs)
    report.add("rvcache summary", py[:2], rs[:2], py[2] == rs[2])

    if not args.skip_export:
        print("\nrvcache: export every file to CSV")
        results = {}
        for name, cmd in (("python", PY_CACHE), ("rust", RS_CACHE)):
            out_csv = bench / f"export-{name}.csv"
            seconds, mib, code, out, err = peak_run(cmd + ["--csv", str(out_csv)])
            if code:
                print(err.decode(errors="replace"))
            results[name] = (seconds, mib, sha1_file(out_csv), out_csv.stat().st_size)
            out_csv.unlink()
        report.add("rvcache --csv (all files)", results["python"][:2], results["rust"][:2],
                   results["python"][2] == results["rust"][2])
        report.note(f"CSV export is {results['rust'][3] / 2**30:.1f} GiB; compared by SHA1.")

    workdir = bench / "work"
    if not args.skip_update:
        print("\nrvfind update (builds a full database; several minutes each)")
        timings = {}
        for name, cmd, db in (("python", PY_FIND, py_db), ("rust", RS_FIND, rs_db)):
            seconds, mib, code, out, err = peak_run(cmd + ["--db", str(db), "update", "--force",
                                                          "--workdir", str(workdir)])
            (bench / f"update-{name}.log").write_bytes(out + err)
            if code:
                sys.exit(f"{name} update failed:\n{(out + err).decode(errors='replace')}")
            timings[name] = (seconds, mib)
        print("  comparing the two databases table by table ...", flush=True)
        cmp = subprocess.run([sys.executable, str(HERE / "compare_db.py"), str(py_db), str(rs_db)],
                             capture_output=True, text=True)
        print("    " + cmp.stdout.strip().replace("\n", "\n    "))
        report.add("rvfind update", timings["python"], timings["rust"], cmp.returncode == 0)
        report.note("update phases (see update-*.log in the test folder): "
                    + "; ".join(f"{n}: " + " / ".join(
                        line.split("]")[0].strip("[ ") for line in
                        (bench / f"update-{n}.log").read_text().splitlines() if line.startswith("["))
                        for n in ("python", "rust")))

    print("\nCross-check: each program reads the other's database")
    for name, cmd, db in (("python", PY_FIND, rs_db), ("rust", RS_FIND, py_db)):
        out = subprocess.run(cmd + ["--db", str(db), "status"], capture_output=True, text=True).stdout
        verdict = out.strip().splitlines()[-1] if out.strip() else "(no output)"
        report.note(f"{name} `status` on the {'Rust' if name == 'python' else 'Python'}-built database: {verdict}")

    print("\nSearches (on the Rust-built database, best of runs)")
    for label, search, runs in SEARCHES:
        csv_path = bench / "search.csv"
        search = [a.replace("{csv}", str(csv_path)) for a in search]
        outputs = []
        timing = []
        for cmd in (PY_FIND, RS_FIND):
            full = cmd + ["--db", str(rs_db), *search, "--no-update"]
            seconds, mib, (code, out, err) = best_of(full, runs or args.runs)
            extra = sha1_file(csv_path) if csv_path.exists() else None
            csv_path.unlink(missing_ok=True)
            outputs.append((code, out, err, extra))
            timing.append((seconds, mib))
        same = outputs[0] == outputs[1]
        if not same:
            (bench / f"diff-{label.replace(' ', '_')}-python.txt").write_bytes(outputs[0][1] + outputs[0][2])
            (bench / f"diff-{label.replace(' ', '_')}-rust.txt").write_bytes(outputs[1][1] + outputs[1][2])
        lines = outputs[1][1].count(b"\n")
        report.add(f"{label} ({lines:,} lines)", timing[0], timing[1], same)
    report.note("search commands: " + "; ".join(f"`rvfind {shlex.join(s)}`" for _, s, _ in SEARCHES))

    header = (f"# Python vs Rust: rvcache / rvfind\n\nRun {time.strftime('%Y-%m-%d %H:%M')}, "
              f"cache {cache.stat().st_size / 2**30:.2f} GiB, {os.cpu_count()} CPUs. "
              f"Quick commands: best of {args.runs} runs.")
    text = report.markdown(header)
    (bench / "benchmark_results.md").write_text(text)
    print(f"\nSaved {bench / 'benchmark_results.md'}")


if __name__ == "__main__":
    main()
