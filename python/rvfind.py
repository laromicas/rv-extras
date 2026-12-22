#!/usr/bin/env python3
"""Find files in a RomVault cache by hash or by name.

Cache and database paths come from config.ini; --config, --db and --cache override.

    python3 rvfind.py update                        # run on demand: re-imports only if the cache changed
    python3 rvfind.py status                        # when was it updated? has the cache changed?
    python3 rvfind.py hash a20dfb04                 # CRC32, MD5 or SHA1, picked by length
    python3 rvfind.py name "*zelda*usa*.zip"        # * = any text, ? = one character
    python3 rvfind.py name zelda --missing          # no wildcard: "contains"
    python3 rvfind.py name zelda --mia              # only entries flagged MIA
    python3 rvfind.py dupes                         # ToSort etc. that you already have elsewhere
    python3 rvfind.py dupes --within --under ToSort # copies repeated inside ToSort itself
    python3 rvfind.py serial "SLPM 80238"           # or SLPM-802*, matches part of a serial list
    python3 rvfind.py name "*.chd" --under "RomVault\\Arcade" --csv chd.csv
    python3 rvfind.py name zelda --output json      # JSON array on standard output
    python3 rvfind.py name zelda --no-update        # don't check the cache or ask to update

Name searches ignore case, and match file names (including files inside
archives) as well as archive and folder names. [ ] ( ) are ordinary characters.
"""
import argparse
import contextlib
import csv
import gc
import json
import os
import re
import shutil
import sqlite3
import sys
import time
from pathlib import Path

import rvcache
import rvconfig



def user_cache_dir():
    """The user's cache folder, the same one the Rust rvfind uses."""
    if os.name == "nt":
        return Path(os.environ.get("LOCALAPPDATA") or Path.home() / "AppData" / "Local")
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Caches"
    return Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")


DEFAULT_WORKDIR = user_cache_dir() / "rvfind"
SCHEMA_VERSION = "6"
# Older databases can still be searched, they just lack the newer fields:
# 4 added MIA status; 5 added serial, dump status and DAT version; 6 added duplicates.
READABLE_SCHEMAS = ("3", "4", "5", SCHEMA_VERSION)
BATCH = 50_000

SCHEMA = """
CREATE TABLE meta  (key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE names (id INTEGER PRIMARY KEY, name TEXT);
CREATE TABLE dats  (id INTEGER PRIMARY KEY, name TEXT, site TEXT, version TEXT);
CREATE TABLE dirs  (id INTEGER PRIMARY KEY, name_id INTEGER, path TEXT, type INTEGER,
                    dat_id INTEGER, have INTEGER, missing INTEGER, game_id TEXT, mia INTEGER,
                    serial TEXT);
CREATE TABLE files (id INTEGER PRIMARY KEY, dir_id INTEGER, name_id INTEGER, size INTEGER,
                    dat_status INTEGER, got_status INTEGER, dat_id INTEGER,
                    crc BLOB, sha1 BLOB, md5 BLOB, alt_crc BLOB, alt_sha1 BLOB, alt_md5 BLOB,
                    game_id TEXT, mia INTEGER, serial TEXT, dump_status TEXT);
CREATE TABLE extras (file_id INTEGER PRIMARY KEY, dir_id INTEGER, size INTEGER, sha1 BLOB,
                     keeper_id INTEGER);
CREATE TABLE dupdirs (dir_id INTEGER PRIMARY KEY, files INTEGER, dup_files INTEGER,
                      bytes INTEGER, dup_bytes INTEGER);
"""

# Files outside your DAT sets (in ToSort, or in no DAT) that you may already have: the
# copy RomVault holds in a DAT set is the "keeper". Empty files tell nothing: they never count
# as a duplicate, but do not stop an archive from counting as fully duplicated either.
# Each distinct SHA1+size is looked up once, which keeps this fast.
DUPLICATES = [
    ("listing files outside the DAT sets",
     """INSERT INTO extras (file_id, dir_id, size, sha1)
        SELECT id, dir_id, size, sha1 FROM files
        WHERE dat_status IN (3, 4) AND got_status = 1"""),
    ("looking for copies you already have",
     "CREATE TABLE want (sha1 BLOB, size INTEGER, keeper_id INTEGER, PRIMARY KEY (sha1, size)) WITHOUT ROWID"),
    (None, "INSERT INTO want (sha1, size) SELECT DISTINCT sha1, size FROM extras WHERE sha1 IS NOT NULL AND size > 0"),
    (None, """UPDATE want SET keeper_id = (SELECT MIN(k.id) FROM files k
              WHERE k.sha1 = want.sha1 AND k.size = want.size AND k.got_status = 1
                AND k.dat_status NOT IN (3, 4))"""),
    (None, """UPDATE extras SET keeper_id = (SELECT w.keeper_id FROM want w
              WHERE w.sha1 = extras.sha1 AND w.size = extras.size)"""),
    (None, "DROP TABLE want"),
    ("summing up per folder and archive",
     """INSERT INTO dupdirs
        SELECT dir_id, COUNT(*), SUM(keeper_id IS NOT NULL OR size = 0), SUM(size),
               SUM(CASE WHEN keeper_id IS NOT NULL THEN size ELSE 0 END)
        FROM extras GROUP BY dir_id HAVING SUM(keeper_id IS NOT NULL) > 0"""),
]

INDEXES = [
    "CREATE INDEX files_name ON files(name_id)",
    "CREATE INDEX dirs_name ON dirs(name_id)",
    *(f"CREATE INDEX files_{c} ON files({c}) WHERE {c} IS NOT NULL"
      for c in ("crc", "sha1", "md5", "alt_crc", "alt_sha1", "alt_md5")),
    "CREATE INDEX dirs_serial ON dirs(serial) WHERE serial IS NOT NULL",
    "CREATE INDEX files_serial ON files(serial) WHERE serial IS NOT NULL",
]

HASH_COLUMNS = {8: "crc", 32: "md5", 40: "sha1"}


# ---------------------------------------------------------------- build

class DbBuilder(rvcache.CacheReader):
    def __init__(self, data, db):
        super().__init__(data)
        self.db = db
        self.name_ids = {}
        self.dat_ids = {}
        self.pending = {"names": [], "dirs": [], "files": []}
        self.next_dir = 0
        self.next_report = 1_000_000
        self.file_total = 0

    def insert(self, table, row):
        rows = self.pending[table]
        rows.append(row)
        if len(rows) >= BATCH:
            self.flush(table)

    def flush(self, table):
        rows = self.pending[table]
        if rows:
            marks = ",".join("?" * len(rows[0]))
            self.db.executemany(f"INSERT INTO {table} VALUES ({marks})", rows)
            rows.clear()

    def name_id(self, span):
        raw = self.d[span[0]:span[1]]
        found = self.name_ids.get(raw)
        if found is None:
            found = self.name_ids[raw] = len(self.name_ids) + 1
            self.insert("names", (found, raw.decode("utf-8", "replace")))
        return found

    def dat_id(self, dat):
        if not dat or not dat.name:
            return None
        found = self.dat_ids.get(dat)
        if found is None:
            found = self.dat_ids[dat] = len(self.dat_ids) + 1
            self.db.execute("INSERT INTO dats VALUES (?,?,?,?)", (found, *dat))
        return found

    def optional_text(self, span):
        return self.text(span) if span else None

    def enter_dir(self, ctx, name, ftype, dat, game, root):
        # [id, path, name_id, type, dat_id, have, missing, game_id, mia, serial]
        entry = [self.next_dir, "", None, ftype, None, 0, 0, None, 0, None]
        self.next_dir += 1
        if not root:
            text = self.text(name)
            entry[1] = f"{ctx[1]}\\{text}" if ctx[1] else text
            entry[2] = self.name_id(name)
            entry[4] = self.dat_id(dat)
            entry[7] = self.optional_text(game.get(rvcache.GAME_ID))
            entry[9] = self.optional_text(game.get(rvcache.GAME_SERIAL))
        return entry

    def leave_dir(self, ctx):
        dir_id, path, name_id, ftype, dat_id, have, missing, game_id, mia, serial = ctx
        self.insert("dirs", (dir_id, name_id, path, ftype, dat_id, have, missing, game_id, mia, serial))

    def file(self, ctx, name, ftype, size, hashes, alt, key, dat, game, mia, dump_status):
        dat_status, got_status = key
        if got_status == 1:
            ctx[5] += 1
        elif dat_status == rvcache.IN_DAT_COLLECT and got_status == rvcache.NOT_GOT:
            ctx[6] += 1
        if mia & rvcache.MIA_MASK:
            ctx[8] += 1
        d = self.d
        blobs = [None if s is None or s[0] == s[1] else d[s[0]:s[1]] for s in (*hashes, *alt)]
        self.file_total += 1
        self.insert("files", (self.file_total, ctx[0], self.name_id(name), size,
                              dat_status, got_status, self.dat_id(dat), *blobs,
                              self.optional_text(game.get(rvcache.GAME_ID)), mia,
                              self.optional_text(game.get(rvcache.GAME_SERIAL)),
                              self.optional_text(dump_status)))
        if self.file_total >= self.next_report:
            print(f"  {self.file_total:,} files ({self.pos / len(d):.0%})", flush=True)
            self.next_report += 1_000_000


def read_meta(path):
    """Return the meta table of an existing database, or {} if there is no usable one."""
    path = Path(path).resolve()
    if not path.exists():
        return {}
    try:
        db = sqlite3.connect(f"{path.as_uri()}?mode=ro", uri=True)
        try:
            return dict(db.execute("SELECT key, value FROM meta"))
        finally:
            db.close()
    except sqlite3.DatabaseError:
        return {}


def cache_changed(meta, stat):
    return str(stat.st_size) != meta.get("cache_size") or str(stat.st_mtime) != meta.get("cache_mtime")


def when(timestamp):
    return time.strftime("%Y-%m-%d %H:%M", time.localtime(float(timestamp)))


def outdated(meta, cache, stat):
    """True if the database was not built from this cache as it is now."""
    return meta.get("cache") != str(cache.resolve()) or cache_changed(meta, stat)


def describe(meta, db_path, cache, stat):
    """Lines saying how old the database is, compared with the cache on disk."""
    # databases made before "updated" was recorded: use the file's own time
    updated = meta.get("updated") or os.stat(db_path).st_mtime
    lines = [f"  database: updated {when(updated)} from the cache saved {when(meta['cache_mtime'])}"]
    lines.append(f"  on disk:  cache saved {when(stat.st_mtime)}" if stat else "  on disk:  cache not found")
    if meta.get("cache") != str(cache.resolve()):
        lines.append(f"  database was built from {meta.get('cache')}\n  the configured cache is {cache}")
    return "\n".join(lines)


def cache_stat(cache):
    try:
        return cache.stat()
    except OSError:
        return None


def show_status(args):
    meta = read_meta(args.db)
    if not meta:
        sys.exit(f"No usable database at {args.db}. Run:  python3 rvfind.py update")
    cache = args.settings.cache
    stat = cache_stat(cache)
    print(f"Config:   {args.settings.source}\nDatabase: {args.db}\nCache:    {cache}")
    print(describe(meta, args.db, cache, stat))
    if meta.get("schema") not in READABLE_SCHEMAS:
        print("Needs an update: made by another version of this program.")
        return
    if meta.get("schema") != SCHEMA_VERSION:
        print("This database lacks some newer fields: the next update adds them.")
    if stat:
        print("The cache has changed: run update to refresh." if outdated(meta, cache, stat) else "Up to date.")


def update(args):
    target = Path(args.db)
    meta = read_meta(target)
    cache = Path(args.cache) if args.cache else args.settings.cache
    try:
        stat = cache.stat()
    except FileNotFoundError:
        sys.exit(f"Cache not found: {cache}\nIf RomVault is saving it right now, try again in a moment.")

    current = meta.get("schema") == SCHEMA_VERSION and not outdated(meta, cache, stat)
    if current and not args.force:
        print(f"Already up to date (cache saved {when(stat.st_mtime)}). Use --force to import it again.")
        return

    workdir = Path(args.workdir)
    workdir.mkdir(parents=True, exist_ok=True)
    target.parent.mkdir(parents=True, exist_ok=True)
    # the database comes out a bit under twice the size of the cache
    needed = stat.st_size * 2
    for folder in (workdir, target.parent):
        free = shutil.disk_usage(folder).free
        if free < needed:
            sys.exit(f"Not enough space in {folder}: {free / 2**30:.1f} GiB free, "
                     f"about {needed / 2**30:.1f} GiB needed.")
    work = workdir / f"rvcache-build-{os.getpid()}.db"
    staged = target.with_name(target.name + ".tmp")
    started = time.time()

    def step(message):
        print(f"[{time.time() - started:6.0f}s] {message}", flush=True)

    step(f"reading {cache}")
    with open(cache, "rb") as f:
        stat = os.fstat(f.fileno())  # describes exactly the file being read
        data = f.read()
    try:
        db = sqlite3.connect(work)
        db.executescript("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA cache_size=-500000;")
        db.executescript(SCHEMA)
        step(f"importing into {work}")
        gc.disable()
        builder = DbBuilder(data, db)
        builder.read()
        for table in builder.pending:
            builder.flush(table)
        db.commit()
        files = builder.file_total
        del builder, data
        gc.enable()

        step("creating name search index (a few minutes)")
        db.execute("CREATE VIRTUAL TABLE names_fts USING fts5"
                   "(name, content='names', content_rowid='id', tokenize='trigram', detail='none')")
        db.execute("INSERT INTO names_fts(names_fts) VALUES ('rebuild')")
        for sql in INDEXES:
            step(sql.split(" ON ")[0].lower().replace("create", "creating"))
            db.execute(sql)
        for label, sql in DUPLICATES:
            if label:
                step(label)
            db.execute(sql)
        db.executemany("INSERT INTO meta VALUES (?,?)", [
            ("schema", SCHEMA_VERSION), ("cache", str(cache.resolve())),
            ("cache_size", str(stat.st_size)), ("cache_mtime", str(stat.st_mtime)),
            ("updated", str(time.time())), ("took", str(round(time.time() - started))),
        ])
        db.commit()
        db.close()

        step(f"copying to {target}")
        shutil.copyfile(work, staged)
        os.replace(staged, target)
    finally:
        work.unlink(missing_ok=True)
        staged.unlink(missing_ok=True)
    step(f"done: {files:,} files, database is {target.stat().st_size / 2**30:.1f} GiB")


# ---------------------------------------------------------------- search

def offer_update(args, meta, stat):
    """The cache is newer than the database: say so, and update if the user wants."""
    print("The cache has changed since the database was updated.", file=sys.stderr)
    print(describe(meta, args.db, args.settings.cache, stat), file=sys.stderr)
    # only ask when someone is there to answer
    if not (sys.stdin.isatty() and sys.stderr.isatty()):
        print("Searching the old data. Run 'python3 rvfind.py update' to refresh.\n", file=sys.stderr)
        return
    took = meta.get("took")
    duration = f"about {max(1, round(int(took) / 60))} min" if took else "several minutes"
    print(f"Update now? It takes {duration}. [y/N] ", end="", file=sys.stderr, flush=True)
    if sys.stdin.readline().strip().lower() not in ("y", "yes"):
        return
    options = argparse.Namespace(db=args.db, settings=args.settings, cache=None, force=False,
                                 workdir=DEFAULT_WORKDIR)
    try:
        with contextlib.redirect_stdout(sys.stderr):  # keep progress out of the results
            update(options)
    except (Exception, SystemExit) as e:
        print(f"Update failed: {e}\nSearching the old data.", file=sys.stderr)
    print(file=sys.stderr)


def open_db(args):
    path = Path(args.db).resolve()
    if not path.exists():
        sys.exit(f"No database at {path}. Run:  python3 rvfind.py update")
    meta = read_meta(path)
    if meta.get("schema") not in READABLE_SCHEMAS:
        sys.exit("The database is unreadable or from another version of this program. "
                 "Run:  python3 rvfind.py update")
    if not args.no_update:
        stat = cache_stat(args.settings.cache)
        if stat and outdated(meta, args.settings.cache, stat):
            offer_update(args, meta, stat)
    needed = 6 if args.search is search_dupes else 5 if args.search is search_serial else \
        4 if getattr(args, "mia", False) else 3
    if int(read_meta(path)["schema"]) < needed:
        what = {6: "duplicate information", 5: "serials", 4: "MIA status"}[needed]
        sys.exit(f"This database has no {what} yet. Run:  python3 rvfind.py update")
    return sqlite3.connect(f"{path.as_uri()}?mode=ro", uri=True)


def name_matcher(pattern):
    """Return (LIKE prefilter, exact test) for a pattern using * and ?."""
    if "*" not in pattern and "?" not in pattern:
        pattern = f"*{pattern}*"
    regex = re.compile("".join(".*" if c == "*" else "." if c == "?" else re.escape(c) for c in pattern),
                       re.IGNORECASE | re.DOTALL)
    # LIKE only ignores case for ASCII, so let it skip over other characters.
    like = "".join("%" if c == "*" else "_" if c == "?" or not c.isascii() else c for c in pattern)
    return like, lambda text: regex.fullmatch(text) is not None


def under_filter(args, db):
    """Make under(path) available for --under, and say whether it is in use."""
    if not args.under:
        return False
    prefix = args.under.replace("/", "\\").strip("\\").lower() + "\\"
    db.create_function("under", 1, lambda p: (p + "\\").lower().startswith(prefix), deterministic=True)
    return True


def filters(args, db):
    """SQL conditions for --missing / --have / --under, for the files and dirs tables."""
    file_sql, dir_sql, params = [], [], {}
    if args.missing:
        file_sql.append(f"f.dat_status = {rvcache.IN_DAT_COLLECT} AND f.got_status = {rvcache.NOT_GOT}")
        dir_sql.append("d.missing > 0")
    if args.have:
        file_sql.append("f.got_status = 1")
        dir_sql.append("d.have > 0")
    if args.mia:
        file_sql.append(f"(f.mia & {rvcache.MIA_MASK}) != 0")
        dir_sql.append("d.mia > 0")
    if under_filter(args, db):
        file_sql.append("under(d.path)")
        dir_sql.append("under(d.path)")
    join = lambda parts: "".join(f" AND {p}" for p in parts)
    return join(file_sql), join(dir_sql), params


FILE_SELECT = """
SELECT f.dat_status, f.got_status, f.size, f.crc, f.md5, f.sha1, d.path, n.name, t.name,
       COALESCE(f.game_id, d.game_id), t.site, {file_mia}, {file_serial}, {dump_status}, {dat_version}
FROM {source}
JOIN dirs d ON d.id = f.dir_id
JOIN names n ON n.id = f.name_id
LEFT JOIN dats t ON t.id = f.dat_id
WHERE 1 {where}
"""


DIR_SELECT = """
SELECT d.type, d.path, d.have, d.missing, t.name, d.game_id, t.site, {dir_mia}, {dir_serial}, {dat_version}
FROM {source}
LEFT JOIN dats t ON t.id = d.dat_id
WHERE 1 {where}
"""


def newer_columns(db):
    """What to select for fields added later: NULL if the database predates them."""
    def has(table, column):
        return column in [c[1] for c in db.execute(f"PRAGMA table_info({table})")]
    mia, serial = has("files", "mia"), has("files", "serial")
    return {
        "file_mia": "f.mia" if mia else "NULL",
        "dir_mia": "d.mia" if mia else "NULL",
        "file_serial": "COALESCE(f.serial, d.serial)" if serial else "NULL",
        "dir_serial": "d.serial" if serial else "NULL",
        "dump_status": "f.dump_status" if serial else "NULL",
        "dat_version": "t.version" if serial else "NULL",
    }


def file_row(row):
    (dat_status, got_status, size, crc, md5, sha1, folder, name, dat, game_id, site,
     mia, serial, dump_status, dat_version) = row
    if got_status == 1:
        status = {rvcache.IN_TOSORT: "TOSORT", 3: "NOT IN DAT"}.get(dat_status, "HAVE")
    elif got_status == rvcache.NOT_GOT:
        status = {rvcache.IN_DAT_COLLECT: "MISSING", 1: "MERGED", 2: "NODUMP"}.get(dat_status, "NOT GOT")
    else:
        status = rvcache.GOT_STATUS[got_status].upper()
    return {"status": status, "kind": "file", "size": size, "crc": hexed(crc), "md5": hexed(md5),
            "sha1": hexed(sha1), "path": f"{folder}\\{name}" if folder else name, "dat": dat or "",
            "game_id": game_id or "", "url": game_url(game_id, site),
            "serial": serial or "", "dump_status": dump_status or "", "dat_version": dat_version or "",
            "mia": None if mia is None else bool(mia & rvcache.MIA_MASK)}


def game_url(game_id, site):
    """Web page for a game; only redump.info ids are known to map to one."""
    if game_id and game_id.isdigit() and "redump.info" in (site or "").lower():
        return f"https://redump.info/disc/{game_id}"
    return ""


def dir_row(row):
    ftype, path, have, missing, dat, game_id, site, mia, serial, dat_version = row
    kind = {rvcache.DIR: "folder", rvcache.ZIP: "zip", rvcache.SEVENZIP: "7z"}[ftype]
    status = "" if kind == "folder" else f"{have} have, {missing} missing"
    counts = {} if kind == "folder" else {"files_have": have, "files_missing": missing, "files_mia": mia}
    if status and mia:
        status += f", {mia} MIA"
    return {"status": status, "kind": kind, "size": None, "crc": "", "md5": "", "sha1": "",
            "path": path, "dat": dat or "", "game_id": game_id or "", "url": game_url(game_id, site),
            "serial": serial or "", "dat_version": dat_version or "", **counts}


def hexed(blob):
    return blob.hex() if blob else ""


def search_hash(db, args):
    wanted = []
    for value in args.value:
        text = value.strip().lower().removeprefix("0x")
        column = HASH_COLUMNS.get(len(text))
        if not column or not re.fullmatch("[0-9a-f]+", text):
            sys.exit(f"'{value}' is not a CRC32 (8 hex digits), MD5 (32) or SHA1 (40).")
        wanted.append((column, bytes.fromhex(text)))
    file_where, _, params = filters(args, db)
    for column, blob in wanted:
        # alt_* holds the second hash set of files that have a header
        source = (f"(SELECT id FROM files WHERE {column} = :h UNION "
                  f"SELECT id FROM files WHERE alt_{column} = :h) m CROSS JOIN files f ON f.id = m.id")
        sql = FILE_SELECT.format(source=source, where=file_where, **newer_columns(db))
        yield from map(file_row, db.execute(sql, {**params, "h": blob}))


def search_name(db, args):
    file_where, dir_where, params = filters(args, db)
    db.execute("CREATE TEMP TABLE hits (id INTEGER PRIMARY KEY)")
    for index, pattern in enumerate(args.pattern):
        like, test = name_matcher(pattern)
        db.create_function(f"match{index}", 1, test, deterministic=True)
        # the trigram index needs 3 ordinary characters in a row to be fast
        db.execute(f"INSERT OR IGNORE INTO hits SELECT rowid FROM names_fts "
                   f"WHERE name LIKE ? AND match{index}(name)", (like,))
    if not args.files_only:
        source = "hits CROSS JOIN dirs d ON d.name_id = hits.id"
        sql = DIR_SELECT.format(source=source, where=dir_where, **newer_columns(db))
        yield from map(dir_row, db.execute(sql, params))
    source = "hits CROSS JOIN files f ON f.name_id = hits.id"
    sql = FILE_SELECT.format(source=source, where=file_where, **newer_columns(db))
    yield from map(file_row, db.execute(sql, params))


def serial_matcher(patterns):
    """Test a stored serial, which may be a list ("ULJM 06340, ULJM 06341").

    Spaces and dashes are ignored, so SLPM-80238 finds "SLPM 80238".
    """
    def clean(text):
        return re.sub(r"[\s-]+", "", text)

    if not all(clean(p) for p in patterns):
        sys.exit("A serial pattern needs more than spaces and dashes.")
    tests = [name_matcher(clean(p))[1] for p in patterns]
    return lambda value: any(test(clean(part)) for part in (value, *value.split(",")) for test in tests)


def search_serial(db, args):
    file_where, dir_where, params = filters(args, db)
    db.create_function("serial_match", 1, serial_matcher(args.pattern), deterministic=True)
    where = " AND d.serial IS NOT NULL AND serial_match(d.serial)" + dir_where
    sql = DIR_SELECT.format(source="dirs d", where=where, **newer_columns(db))
    yield from map(dir_row, db.execute(sql, params))
    # files only carry a serial of their own when they are not inside a game folder
    source = "(SELECT id FROM files WHERE serial IS NOT NULL) m CROSS JOIN files f ON f.id = m.id"
    where = " AND serial_match(f.serial)" + file_where
    sql = FILE_SELECT.format(source=source, where=where, **newer_columns(db))
    yield from map(file_row, db.execute(sql, params))


def human(size):
    for unit in ("bytes", "KiB", "MiB", "GiB"):
        if size < 1024 or unit == "GiB":
            return f"{size:,} bytes" if unit == "bytes" else f"{size:,.1f} {unit}"
        size /= 1024


def dupe_dir_row(row):
    ftype, path, files, dup_files, _, dup_bytes = row
    kind = {rvcache.DIR: "folder", rvcache.ZIP: "zip", rvcache.SEVENZIP: "7z"}[ftype]
    which = f"all {files:,}" if dup_files == files else f"{dup_files:,} of {files:,}"
    noun = "file" if files == 1 else "files"
    return {"status": f"{which} {noun} already in your collection, {human(dup_bytes)}", "kind": kind,
            "size": None, "crc": "", "md5": "", "sha1": "", "path": path, "dat": "", "game_id": "",
            "url": "", "serial": "", "dat_version": "",
            "dup_files": dup_files, "dup_total": files, "dup_bytes": dup_bytes}


def dupe_file_row(row):
    size, crc, md5, sha1, folder, name, keeper_folder, keeper_name = row
    return {"status": "DUPLICATE", "kind": "file", "size": size, "crc": hexed(crc), "md5": hexed(md5),
            "sha1": hexed(sha1), "path": f"{folder}\\{name}", "dat": "", "game_id": "", "url": "",
            "serial": "", "dat_version": "", "keeper": f"{keeper_folder}\\{keeper_name}"}


def dupes_within(db, args):
    """Files whose identical content is repeated inside the chosen subtree itself, with no
    DAT-set copy needed. Keep one copy of each group (the first found); the rest are the
    duplicates, pointing at the copy that was kept. Worked out at query time, so it follows
    --under."""
    # Resolve --under to a small set of folder ids once (the dirs table is tiny beside
    # files, so under() runs thousands of times, not tens of millions), then scan the
    # files table and probe that set by primary key. NOT INDEXED forces a sequential
    # scan: left to itself the planner walks the sha1 index and does a random rowid
    # lookup per row, which on a multi-gigabyte cache is pathologically slow.
    if under_filter(args, db):
        db.executescript(
            "CREATE TEMP TABLE scope_dirs (id INTEGER PRIMARY KEY);"
            "INSERT INTO scope_dirs SELECT id FROM dirs d WHERE under(d.path);")
        src = "files f NOT INDEXED JOIN scope_dirs sd ON sd.id = f.dir_id"
    else:
        src = "files f NOT INDEXED"
    db.executescript(
        "CREATE TEMP TABLE scoped AS "
        f"SELECT f.id, f.sha1, f.size FROM {src} "
        "WHERE f.got_status = 1 AND f.sha1 IS NOT NULL AND f.size > 0;"
        "CREATE INDEX scoped_h ON scoped(sha1, size);"
        "CREATE TEMP TABLE wgrp AS "
        "SELECT sha1, size, MIN(id) AS keeper, COUNT(*) AS n "
        "FROM scoped GROUP BY sha1, size HAVING COUNT(*) > 1")
    groups, extra, nbytes = db.execute(
        "SELECT COUNT(*), COALESCE(SUM(n - 1), 0), COALESCE(SUM((n - 1) * size), 0) "
        "FROM wgrp").fetchone()
    print(f"{extra:,} file(s) repeated within the subtree in {groups:,} group(s), "
          f"{human(nbytes)} to reclaim keeping one of each.", file=sys.stderr)
    sql = ("SELECT f.size, f.crc, f.md5, f.sha1, d.path, n.name, kd.path, kn.name "
           "FROM wgrp g "
           "JOIN scoped sc ON sc.sha1 = g.sha1 AND sc.size = g.size AND sc.id <> g.keeper "
           "JOIN files f ON f.id = sc.id "
           "JOIN dirs d ON d.id = f.dir_id JOIN names n ON n.id = f.name_id "
           "JOIN files k ON k.id = g.keeper JOIN dirs kd ON kd.id = k.dir_id "
           "JOIN names kn ON kn.id = k.name_id "
           "ORDER BY f.size DESC, d.path, n.name")
    yield from map(dupe_file_row, db.execute(sql))


def search_dupes(db, args):
    """Folders and archives outside your DAT sets whose files you already have elsewhere."""
    if args.within:
        yield from dupes_within(db, args)
        return
    where = " AND d.id IN (SELECT dir_id FROM dupdirs WHERE files = dup_files)" if not args.partial else ""
    under = " AND under(d.path)" if under_filter(args, db) else ""
    total, size = db.execute("SELECT COUNT(*), COALESCE(SUM(u.dup_bytes), 0) FROM dupdirs u "
                             f"JOIN dirs d ON d.id = u.dir_id WHERE 1 {where}{under}").fetchone()
    what = "with some" if args.partial else "with all their files"
    print(f"{total:,} folders and archives {what} already in your collection, {human(size)}.",
          file=sys.stderr)
    if args.files:
        sql = ("SELECT e.size, f.crc, f.md5, f.sha1, d.path, n.name, kd.path, kn.name FROM extras e "
               "JOIN dirs d ON d.id = e.dir_id JOIN files f ON f.id = e.file_id "
               "JOIN names n ON n.id = f.name_id JOIN files k ON k.id = e.keeper_id "
               "JOIN dirs kd ON kd.id = k.dir_id JOIN names kn ON kn.id = k.name_id "
               f"WHERE e.keeper_id IS NOT NULL {where}{under} ORDER BY e.size DESC")
        yield from map(dupe_file_row, db.execute(sql))
        return
    sql = ("SELECT d.type, d.path, u.files, u.dup_files, u.bytes, u.dup_bytes FROM dupdirs u "
           f"JOIN dirs d ON d.id = u.dir_id WHERE 1 {where}{under} ORDER BY u.dup_bytes DESC")
    yield from map(dupe_dir_row, db.execute(sql))


def json_entry(row):
    """Empty values become null. "mia" is only on files, the files_* counts only on archives."""
    is_file = row["kind"] == "file"
    entry = {
        "path": row["path"], "kind": row["kind"],
        "status": row["status"] if is_file else None,
        "size": row["size"],
        "crc": row["crc"] or None, "md5": row["md5"] or None, "sha1": row["sha1"] or None,
        "dat": row["dat"] or None,
        "game_id": row["game_id"] or None, "url": row["url"] or None,
        "serial": row["serial"] or None, "dat_version": row["dat_version"] or None,
    }
    if is_file:
        entry["mia"] = row.get("mia")
        entry["dump_status"] = row.get("dump_status") or None
    for key in ("files_have", "files_missing", "files_mia", "dup_files", "dup_total", "dup_bytes", "keeper"):
        if key in row:
            entry[key] = row[key]
    return entry


def show_json(results, limit):
    """Print a JSON array, one entry at a time so large results need little memory."""
    results = iter(results)
    row = next(results, None)  # a bad search fails here, before anything is printed
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stdout.write("[")
    count = 0
    while row is not None and not (limit and count >= limit):
        sys.stdout.write(("," if count else "") + "\n  " + json.dumps(json_entry(row), ensure_ascii=False))
        count += 1
        row = next(results, None)
    sys.stdout.write("\n]\n" if count else "]\n")
    if row is not None:
        print(f"Stopped at {limit} results.", file=sys.stderr)


def show(results, args):
    fields = ["status", "kind", "size", "crc", "md5", "sha1", "path", "dat", "game_id", "url", "mia",
              "serial", "dump_status", "dat_version", "dup_files", "dup_total", "dup_bytes", "keeper"]
    count = 0
    # text output is cut short for reading; JSON is for programs, so it gets everything
    limit = args.limit if args.limit is not None else (0 if args.output == "json" else 50)
    if args.output == "json":
        show_json(results, limit)
        return
    if args.csv:
        with open(args.csv, "w", newline="", encoding="utf-8") as out:
            writer = csv.DictWriter(out, fields, extrasaction="ignore")
            writer.writeheader()
            for count, row in enumerate(results, 1):
                writer.writerow(row)
        print(f"{count:,} results written to {args.csv}")
        return
    for row in results:
        if limit and count >= limit:
            print(f"\nStopped at {limit} results. Use --limit 0 for all, or --csv FILE.")
            return
        count += 1
        size = "" if row["size"] is None else f"{row['size']:,} bytes"
        details = [row["status"], "MIA" if row.get("mia") else "", row.get("dump_status"),
                   row["kind"] if row["kind"] != "file" else "", size,
                   f"crc {row['crc']}" if row["crc"] else "",
                   f"id {row['game_id']}" if row["game_id"] else "",
                   f"serial {row['serial']}" if row["serial"] else ""]
        print(row["path"])
        print("    " + " | ".join(x for x in details if x))
        if row["url"]:
            print(f"    {row['url']}")
        if row.get("keeper"):
            print(f"    already at: {row['keeper']}")
        if args.verbose:
            for label in ("md5", "sha1", "dat", "dat_version"):
                if row[label]:
                    print(f"    {label.replace('_', ' ')}: {row[label]}")
    print(f"\n{count:,} result(s)" if count else "Nothing found.")


def find(args):
    show(args.search(open_db(args), args), args)


def main():
    ap = argparse.ArgumentParser(description="Find files in a RomVault cache by hash or name.")
    ap.add_argument("--config", help="settings file (default: config.ini next to this script)")
    ap.add_argument("--db", help="database file (overrides the config)")
    ap.add_argument("-V", "--version", action="version", version=f"rvfind {rvconfig.VERSION}")
    sub = ap.add_subparsers(dest="command", required=True)

    u = sub.add_parser("update", aliases=["build"],
                       help="create the database, or refresh it if the cache has changed")
    u.add_argument("--cache", help="cache to import this time (overrides the config)")
    u.add_argument("--force", action="store_true", help="import even if the cache has not changed")
    u.add_argument("--workdir", default=DEFAULT_WORKDIR,
                   help="fast local folder for the temporary database")
    u.set_defaults(run=update)

    st = sub.add_parser("status", help="show when the database was updated and if the cache has changed")
    st.set_defaults(run=show_status)

    shared = argparse.ArgumentParser(add_help=False)  # options every search has
    shared.add_argument("--under", metavar="PATH", help=r'only below this folder, e.g. "RomVault\Arcade"')
    shared.add_argument("--limit", type=int,
                        help="maximum results, 0 = all (default: 50 for text, all for json)")
    output = shared.add_mutually_exclusive_group()
    output.add_argument("--output", choices=["text", "json"], default="text",
                        help="format printed to the screen (default text)")
    output.add_argument("--csv", metavar="OUT", help="write all results to a CSV file")
    shared.add_argument("-v", "--verbose", action="store_true",
                        help="also print MD5, SHA1 and DAT (json always has them)")
    shared.add_argument("--no-update", "--no-ask", action="store_true",
                        help="skip the cache check: no update question, search the database as it is")

    common = argparse.ArgumentParser(add_help=False, parents=[shared])  # plus the status filters
    status = common.add_mutually_exclusive_group()
    status.add_argument("--missing", action="store_true", help="only missing entries")
    status.add_argument("--have", action="store_true", help="only entries you have")
    common.add_argument("--mia", action="store_true",
                        help="only entries flagged MIA (combines with --missing / --have)")

    h = sub.add_parser("hash", aliases=["crc"], parents=[common], help="find by CRC32, MD5 or SHA1")
    h.add_argument("value", nargs="+")
    h.set_defaults(run=find, search=search_hash)

    n = sub.add_parser("name", parents=[common], help="find by name, with * and ? wildcards")
    n.add_argument("pattern", nargs="+")
    n.add_argument("--files-only", action="store_true", help="skip archive and folder names")
    n.set_defaults(run=find, search=search_name)

    s = sub.add_parser("serial", parents=[common],
                       help="find by serial, with * and ? wildcards (spaces and dashes ignored)")
    s.add_argument("pattern", nargs="+")
    s.set_defaults(run=find, search=search_serial)

    d = sub.add_parser("dupes", parents=[shared],
                       help="folders and archives outside your DAT sets that you already have elsewhere")
    d.add_argument("--partial", action="store_true", help="also those with only some files duplicated")
    d.add_argument("--files", action="store_true", help="one line per duplicate file, with where its copy is")
    d.add_argument("--within", action="store_true",
                   help="instead: files repeated within the subtree itself (no DAT copy needed); "
                        "keep one of each, the rest are duplicates. Best with --under")
    d.set_defaults(run=find, search=search_dupes)

    args = ap.parse_args()
    args.settings = rvconfig.load(args.config)
    args.db = Path(args.db) if args.db else args.settings.database
    args.run(args)


if __name__ == "__main__":
    try:
        main()
    except BrokenPipeError:  # e.g. piped into head
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
