#!/usr/bin/env python3
"""Check that the Python and Rust versions behave exactly alike, on the sample cache.

    python3 tests/parity.py --rust-bin rust/target/release

Runs every command with both versions and requires the same output (and exit code):
rvcache summary and CSV exports, rvfind update (the two databases must hold the
same data), status, and many searches, each on both databases. Line endings are
ignored, since Python writes CRLF to the screen on Windows.
"""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(ROOT / "tools"))
import make_fixture  # noqa: E402
from compare_db import compare  # noqa: E402

FIXTURE = HERE / "fixtures" / "sample.Cache"
EXE = ".exe" if os.name == "nt" else ""


def searches(csv):
    zelda = b"NES\x1a" + bytes(12) + make_fixture.rom("zelda", 256)
    crc, sha1, md5 = (h.hex() for h in make_fixture.hashes(zelda))
    alt_crc = make_fixture.hashes(zelda[16:])[0].hex()
    nes, ps2 = r"RomVault\Nintendo - NES", r"RomVault\Sony - PlayStation 2"
    return [
        ["hash", crc], ["hash", sha1, "-v"], ["hash", md5.upper()], ["hash", "0x" + alt_crc],
        ["hash", crc, sha1, "--have"], ["crc", crc, "--missing"], ["hash", "nothex"], ["hash", "1234"],
        ["name", "zelda"], ["name", "*zelda*usa*", "--limit", "0"], ["name", "zelda", "--missing"],
        ["name", "zelda", "--have", "-v"], ["name", "*", "--mia"], ["name", "*", "--mia", "--missing"],
        ["name", "*.chd", "--under", ps2], ["name", "*.chd", "--under", "RomVault/Sony - PlayStation 2/"],
        ["name", "*", "--under", nes, "--limit", "0", "-v"], ["name", "pokémon"], ["name", "POKÉMON ü"],
        ["name", "*zq*"], ["name", "z?lda*", "--files-only"], ["name", "zelda", "--output", "json"],
        ["name", "*", "--output", "json", "--limit", "0"], ["name", "zelda", "--limit", "2"],
        ["name", "zelda", "--limit", "2", "--output", "json"], ["name", "*", "--csv", csv],
        ["name", "nothing matches this"], ["name", "nothing", "--output", "json"], ["name", "quotes"],
        ["name", "[b]"], ["name", "(usa)", "zelda"],
        ["serial", "SLPM 80238"], ["serial", "slpm80239"], ["serial", "SLPM*", "--missing"],
        ["serial", "SLUS-20001", "-v", "--output", "json"], ["serial", " - - "], ["serial", "NES-ZL-USA"],
        ["serial", "*", "--csv", csv], ["serial", "SL?M*", "--have"],
        ["dupes"], ["dupes", "--partial"], ["dupes", "--files"], ["dupes", "--partial", "--files", "-v"],
        ["dupes", "--partial", "--files", "--output", "json"], ["dupes", "--under", "ToSort/partial", "--partial"],
        ["dupes", "--partial", "--csv", csv], ["dupes", "--limit", "1"],
        ["dupes", "--within"], ["dupes", "--within", "--under", "ToSort"],
        ["dupes", "--within", "--under", "ToSort", "-v"],
        ["dupes", "--within", "--output", "json"], ["dupes", "--within", "--csv", csv],
    ]


class Checker:
    def __init__(self, py, rs, workdir):
        self.py, self.rs, self.work = py, rs, workdir
        self.failures = 0
        self.count = 0
        self.env = {**os.environ, "PYTHONUTF8": "1", "PYTHONIOENCODING": "utf-8"}

    def run(self, cmd, extra_file=None):
        p = subprocess.run(cmd, capture_output=True, stdin=subprocess.DEVNULL, env=self.env)
        # the only intended difference: messages name the command to run
        result = [p.returncode] + [out.replace(b"\r\n", b"\n").replace(b"python3 rvfind.py", b"rvfind")
                                   for out in (p.stdout, p.stderr)]
        if extra_file and Path(extra_file).exists():
            result.append(Path(extra_file).read_bytes())  # CSV files: compared byte for byte
            Path(extra_file).unlink()
        return result

    def same(self, label, args, extra_file=None):
        self.count += 1
        a = self.run(self.py + args, extra_file)
        b = self.run(self.rs + args, extra_file)
        if a == b:
            print(f"  ok    {label}")
            return
        self.failures += 1
        print(f"  FAIL  {label}")
        for part, name in enumerate(("exit code", "stdout", "stderr", "csv file")):
            pa, pb = (x[part] if part < len(x) else "(none)" for x in (a, b))
            if pa != pb:
                print(f"        {name} differs:\n          python: {pa!r:.600}\n          rust:   {pb!r:.600}")

    def check(self, label, ok):
        self.count += 1
        if not ok:
            self.failures += 1
        print(f"  {'ok  ' if ok else 'FAIL'}  {label}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--rust-bin", default=str(ROOT / "rust" / "target" / "release"),
                    help="folder holding the built rvfind and rvcache")
    ap.add_argument("--keep", action="store_true", help="keep the temporary folder")
    args = ap.parse_args()
    rust_bin = Path(args.rust_bin)
    for name in ("rvfind", "rvcache"):
        if not (rust_bin / f"{name}{EXE}").exists():
            sys.exit(f"{rust_bin / (name + EXE)} not found. Build first: cargo build --release")

    tmp = Path(tempfile.mkdtemp(prefix="rv-extras-parity-"))
    try:
        cache = tmp / "sample.Cache"
        shutil.copyfile(FIXTURE, cache)
        config = tmp / "config.ini"
        config.write_text(f"[paths]\ncache = {cache}\ndatabase = {tmp / 'default.db'}\n", encoding="utf-8")
        work = tmp / "work"
        csv = str(tmp / "out.csv")
        py_find = [sys.executable, str(ROOT / "python" / "rvfind.py"), "--config", str(config)]
        rs_find = [str(rust_bin / f"rvfind{EXE}"), "--config", str(config)]
        py_cache = [sys.executable, str(ROOT / "python" / "rvcache.py")]
        rs_cache = [str(rust_bin / f"rvcache{EXE}")]
        c = Checker(None, None, work)

        print("rvcache")
        c.py, c.rs = py_cache, rs_cache
        c.same("--version", ["--version"])
        c.same("summary", [str(cache)])
        c.same("summary from config", ["--config", str(config)])
        c.same("csv export", [str(cache), "--csv", csv], csv)
        c.same("csv --missing --under", [str(cache), "--csv", csv, "--missing", "--under", r"RomVault\Nintendo - NES"], csv)

        print("rvfind update")
        py_db, rs_db = tmp / "py.db", tmp / "rs.db"
        for name, cmd, db in (("python", py_find, py_db), ("rust", rs_find, rs_db)):
            p = subprocess.run(cmd + ["--db", str(db), "update", "--workdir", str(work)],
                               capture_output=True, text=True, env=c.env)
            c.check(f"{name} update", p.returncode == 0 and db.exists())
            if p.returncode:
                print(p.stdout + p.stderr)
        lines = []
        c.check("databases hold the same data", compare(py_db, rs_db, show=lines.append))
        if c.failures:
            print("        " + "\n        ".join(lines))
            sys.exit(1)
        c.py, c.rs = py_find, rs_find
        c.same("--version", ["--version"])
        for db in (py_db, rs_db):
            c.same(f"status ({db.name})", ["--db", str(db), "status"])
            c.same(f"update again ({db.name})", ["--db", str(db), "update", "--workdir", str(work)])

        for db in (py_db, rs_db):
            print(f"searches on {db.name}")
            for search in searches(csv):
                c.same(" ".join(search), ["--db", str(db), *search, "--no-update"], csv)

        print("cache changed after the update")
        os.utime(cache, (time.time(), time.time() + 3600))
        for db in (py_db, rs_db):
            c.same(f"status ({db.name})", ["--db", str(db), "status"])
            c.same(f"search warns ({db.name})", ["--db", str(db), "name", "zelda"])
        c.same("missing database", ["--db", str(tmp / "none.db"), "name", "x"])

        print(f"\n{c.count - c.failures} of {c.count} checks passed")
        sys.exit(1 if c.failures else 0)
    finally:
        if args.keep:
            print(f"Kept {tmp}")
        else:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
