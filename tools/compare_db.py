#!/usr/bin/env python3
"""Check that two rvfind databases hold the same data, table by table.

    python3 compare_db.py a.db b.db

Compares every row of names, dats, dirs, files, extras and dupdirs (by id), the meta
values that do not depend on when or how long the build ran, and the index list.
"""
import hashlib
import sqlite3
import sys
from pathlib import Path

TABLES = ["names", "dats", "dirs", "files", "extras", "dupdirs"]
SKIP_META = {"updated", "took"}


def digest(db, table):
    h = hashlib.sha1()
    rows = 0
    for row in db.execute(f"SELECT * FROM {table} ORDER BY rowid"):
        h.update(repr(row).encode())
        rows += 1
    return rows, h.hexdigest()


def compare(path_a, path_b, show=print):
    """True if the two databases hold the same data; prints a line per table."""
    a, b = (sqlite3.connect(Path(p).resolve().as_uri() + "?mode=ro", uri=True) for p in (path_a, path_b))
    same = True
    try:
        for table in TABLES:
            ra, rb = digest(a, table), digest(b, table)
            ok = ra == rb
            same &= ok
            show(f"{table:<8} {ra[0]:>12,} rows  " + ("same" if ok else f"DIFFERENT ({rb[0]:,} rows)"))
        ma = {k: v for k, v in a.execute("SELECT key, value FROM meta") if k not in SKIP_META}
        mb = {k: v for k, v in b.execute("SELECT key, value FROM meta") if k not in SKIP_META}
        show("meta     " + ("same" if ma == mb else f"DIFFERENT {ma} vs {mb}"))
        same &= ma == mb
        schema = "SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name"
        sa, sb = list(a.execute(schema)), list(b.execute(schema))
        show("schema   " + ("same" if sa == sb else "DIFFERENT"))
        same &= sa == sb
    finally:
        a.close()
        b.close()
    show("IDENTICAL" if same else "DIFFERENCES FOUND")
    return same


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    sys.exit(0 if compare(sys.argv[1], sys.argv[2]) else 1)


if __name__ == "__main__":
    main()
