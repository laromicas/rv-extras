//! Find files in a RomVault cache by hash or by name. Rust version of rvfind.py:
//! same commands, same database (either program can build or search it), same output.
//!
//!     rvfind update                        # re-imports only if the cache changed
//!     rvfind status                        # when was it updated? has the cache changed?
//!     rvfind hash a20dfb04                 # CRC32, MD5 or SHA1, picked by length
//!     rvfind name "*zelda*usa*.zip"        # * = any text, ? = one character
//!     rvfind name zelda --missing          # no wildcard: "contains"
//!     rvfind dupes                         # ToSort etc. that you already have elsewhere
//!     rvfind dupes --within --under ToSort # copies repeated inside ToSort itself
//!     rvfind serial "SLPM 80238"           # or SLPM-802*, matches part of a serial list
use clap::{Args, Parser, Subcommand, ValueEnum};
use regex::Regex;
use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;
use rusqlite::{named_params, params, Connection, OpenFlags, Row, Statement};
use rustc_hash::FxHashMap;
use rv_extras::cache::{self, Dat, DirRec, FileRec, Reader, Span, Visitor};
use rv_extras::config::{self, Settings};
use rv_extras::util::*;
use std::collections::HashMap;
use std::fmt::Display;
use std::fs::{self, File};
use std::io::{self, BufWriter, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_env = "musl")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const SCHEMA_VERSION: &str = "6";
// Older databases can still be searched, they just lack the newer fields:
// 4 added MIA status; 5 added serial, dump status and DAT version; 6 added duplicates.
const READABLE_SCHEMAS: [&str; 4] = ["3", "4", "5", SCHEMA_VERSION];

const SCHEMA: &str = "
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
";

// Files outside your DAT sets (in ToSort, or in no DAT) that you may already have: the
// copy RomVault holds in a DAT set is the "keeper". Empty files tell nothing: they never count
// as a duplicate, but do not stop an archive from counting as fully duplicated either.
// Each distinct SHA1+size is looked up once, which keeps this fast.
const DUPLICATES: &[(Option<&str>, &str)] = &[
    (
        Some("listing files outside the DAT sets"),
        "INSERT INTO extras (file_id, dir_id, size, sha1)
        SELECT id, dir_id, size, sha1 FROM files
        WHERE dat_status IN (3, 4) AND got_status = 1",
    ),
    (
        Some("looking for copies you already have"),
        "CREATE TABLE want (sha1 BLOB, size INTEGER, keeper_id INTEGER, PRIMARY KEY (sha1, size)) WITHOUT ROWID",
    ),
    (None, "INSERT INTO want (sha1, size) SELECT DISTINCT sha1, size FROM extras WHERE sha1 IS NOT NULL AND size > 0"),
    (
        None,
        "UPDATE want SET keeper_id = (SELECT MIN(k.id) FROM files k
              WHERE k.sha1 = want.sha1 AND k.size = want.size AND k.got_status = 1
                AND k.dat_status NOT IN (3, 4))",
    ),
    (
        None,
        "UPDATE extras SET keeper_id = (SELECT w.keeper_id FROM want w
              WHERE w.sha1 = extras.sha1 AND w.size = extras.size)",
    ),
    (None, "DROP TABLE want"),
    (
        Some("summing up per folder and archive"),
        "INSERT INTO dupdirs
        SELECT dir_id, COUNT(*), SUM(keeper_id IS NOT NULL OR size = 0), SUM(size),
               SUM(CASE WHEN keeper_id IS NOT NULL THEN size ELSE 0 END)
        FROM extras GROUP BY dir_id HAVING SUM(keeper_id IS NOT NULL) > 0",
    ),
];

fn indexes() -> Vec<String> {
    let mut v = vec![
        "CREATE INDEX files_name ON files(name_id)".to_string(),
        "CREATE INDEX dirs_name ON dirs(name_id)".into(),
    ];
    for c in ["crc", "sha1", "md5", "alt_crc", "alt_sha1", "alt_md5"] {
        v.push(format!(
            "CREATE INDEX files_{c} ON files({c}) WHERE {c} IS NOT NULL"
        ));
    }
    v.push("CREATE INDEX dirs_serial ON dirs(serial) WHERE serial IS NOT NULL".into());
    v.push("CREATE INDEX files_serial ON files(serial) WHERE serial IS NOT NULL".into());
    v
}

fn err<E: Display>(e: E) -> String {
    e.to_string()
}

// ---------------------------------------------------------------- command line

#[derive(Parser)]
#[command(
    name = "rvfind",
    version,
    about = "Find files in a RomVault cache by hash or name."
)]
struct Cli {
    /// settings file (default: config.ini next to this program)
    #[arg(long, global = true)]
    config: Option<String>,
    /// database file (overrides the config)
    #[arg(long, global = true)]
    db: Option<String>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// create the database, or refresh it if the cache has changed
    #[command(alias = "build")]
    Update(UpdateArgs),
    /// show when the database was updated and if the cache has changed
    Status,
    /// find by CRC32, MD5 or SHA1
    #[command(alias = "crc")]
    Hash {
        #[command(flatten)]
        common: Common,
        #[arg(required = true)]
        value: Vec<String>,
    },
    /// find by name, with * and ? wildcards
    Name {
        #[command(flatten)]
        common: Common,
        #[arg(required = true)]
        pattern: Vec<String>,
        /// skip archive and folder names
        #[arg(long)]
        files_only: bool,
    },
    /// find by serial, with * and ? wildcards (spaces and dashes ignored)
    Serial {
        #[command(flatten)]
        common: Common,
        #[arg(required = true)]
        pattern: Vec<String>,
    },
    /// folders and archives outside your DAT sets that you already have elsewhere
    Dupes {
        #[command(flatten)]
        shared: Shared,
        /// also those with only some files duplicated
        #[arg(long)]
        partial: bool,
        /// one line per duplicate file, with where its copy is
        #[arg(long)]
        files: bool,
        /// instead: files repeated within the subtree itself (no DAT copy needed);
        /// keep one of each, the rest are duplicates. Best with --under.
        #[arg(long)]
        within: bool,
    },
}

#[derive(Args)]
struct UpdateArgs {
    /// cache to import this time (overrides the config)
    #[arg(long)]
    cache: Option<String>,
    /// import even if the cache has not changed
    #[arg(long)]
    force: bool,
    /// fast local folder for the temporary database (default: your cache folder, then rvfind)
    #[arg(long)]
    workdir: Option<String>,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum OutputKind {
    Text,
    Json,
}

/// options every search has
#[derive(Args)]
struct Shared {
    /// only below this folder, e.g. "RomVault\Arcade"
    #[arg(long, value_name = "PATH")]
    under: Option<String>,
    /// maximum results, 0 = all (default: 50 for text, all for json)
    #[arg(long)]
    limit: Option<i64>,
    /// format printed to the screen
    #[arg(long, value_enum, default_value_t = OutputKind::Text)]
    output: OutputKind,
    /// write all results to a CSV file
    #[arg(long, value_name = "OUT", conflicts_with = "output")]
    csv: Option<String>,
    /// also print MD5, SHA1 and DAT (json always has them)
    #[arg(short = 'v', long)]
    verbose: bool,
    /// skip the cache check: no update question, search the database as it is
    #[arg(long = "no-update", alias = "no-ask")]
    no_update: bool,
}

/// plus the status filters
#[derive(Args)]
struct Common {
    #[command(flatten)]
    shared: Shared,
    /// only missing entries
    #[arg(long, conflicts_with = "have")]
    missing: bool,
    /// only entries you have
    #[arg(long)]
    have: bool,
    /// only entries flagged MIA (combines with --missing / --have)
    #[arg(long)]
    mia: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Hash,
    Name,
    Serial,
    Dupes,
}

struct Search {
    kind: Kind,
    values: Vec<String>,
    under: Option<String>,
    limit: Option<i64>,
    json: bool,
    csv: Option<String>,
    verbose: bool,
    no_update: bool,
    missing: bool,
    have: bool,
    mia: bool,
    files_only: bool,
    partial: bool,
    files: bool,
    within: bool,
}

impl Search {
    fn new(kind: Kind, shared: Shared, values: Vec<String>) -> Self {
        Search {
            kind,
            values,
            under: shared.under,
            limit: shared.limit,
            json: shared.output == OutputKind::Json,
            csv: shared.csv,
            verbose: shared.verbose,
            no_update: shared.no_update,
            missing: false,
            have: false,
            mia: false,
            files_only: false,
            partial: false,
            files: false,
            within: false,
        }
    }
    fn with_common(kind: Kind, c: Common, values: Vec<String>) -> Self {
        let mut s = Search::new(kind, c.shared, values);
        s.missing = c.missing;
        s.have = c.have;
        s.mia = c.mia;
        s
    }
}

struct App {
    settings: Settings,
    db: PathBuf,
}

// ---------------------------------------------------------------- build

struct DirEntry {
    id: i64,
    path: String,
    name_id: Option<i64>,
    ftype: u8,
    dat_id: Option<i64>,
    have: i64,
    missing: i64,
    game_id: Option<String>,
    mia: i64,
    serial: Option<String>,
}

struct DbBuilder<'a, 'c, 'o> {
    d: &'a [u8],
    names: FxHashMap<&'a [u8], i64>,
    dats: FxHashMap<Dat, i64>,
    ins_name: Statement<'c>,
    ins_dir: Statement<'c>,
    ins_file: Statement<'c>,
    ins_dat: Statement<'c>,
    next_dir: i64,
    next_report: i64,
    file_total: i64,
    out: &'o mut dyn Write,
}

impl<'a, 'c, 'o> DbBuilder<'a, 'c, 'o> {
    fn new(d: &'a [u8], db: &'c Connection, out: &'o mut dyn Write) -> rusqlite::Result<Self> {
        Ok(DbBuilder {
            d,
            names: FxHashMap::default(),
            dats: FxHashMap::default(),
            ins_name: db.prepare("INSERT INTO names VALUES (?,?)")?,
            ins_dir: db.prepare("INSERT INTO dirs VALUES (?,?,?,?,?,?,?,?,?,?)")?,
            ins_file: db.prepare("INSERT INTO files VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?,
            ins_dat: db.prepare("INSERT INTO dats VALUES (?,?,?,?)")?,
            next_dir: 0,
            next_report: 1_000_000,
            file_total: 0,
            out,
        })
    }

    fn name_id(&mut self, s: Span) -> Result<i64, String> {
        let raw = s.bytes(self.d);
        if let Some(&id) = self.names.get(raw) {
            return Ok(id);
        }
        let id = self.names.len() as i64 + 1;
        self.names.insert(raw, id);
        self.ins_name
            .execute(params![id, String::from_utf8_lossy(raw)])
            .map_err(err)?;
        Ok(id)
    }

    fn dat_id(&mut self, dat: Option<&Dat>) -> Result<Option<i64>, String> {
        let Some(dat) = dat.filter(|d| !d.name.is_empty()) else {
            return Ok(None);
        };
        if let Some(&id) = self.dats.get(dat) {
            return Ok(Some(id));
        }
        let id = self.dats.len() as i64 + 1;
        self.dats.insert(dat.clone(), id);
        self.ins_dat
            .execute(params![id, dat.name, dat.site, dat.version])
            .map_err(err)?;
        Ok(Some(id))
    }

    fn opt_text(&self, s: Option<Span>) -> Option<String> {
        s.map(|s| s.text(self.d).into_owned())
    }
}

impl Visitor for DbBuilder<'_, '_, '_> {
    type Ctx = DirEntry;

    fn enter_dir(&mut self, parent: Option<&DirEntry>, r: &DirRec) -> Result<DirEntry, String> {
        let mut e = DirEntry {
            id: self.next_dir,
            path: String::new(),
            name_id: None,
            ftype: r.ftype,
            dat_id: None,
            have: 0,
            missing: 0,
            game_id: None,
            mia: 0,
            serial: None,
        };
        self.next_dir += 1;
        if !r.root {
            let text = r.name.text(self.d);
            let parent_path = parent.map(|p| p.path.as_str()).unwrap_or("");
            e.path = if parent_path.is_empty() {
                text.into_owned()
            } else {
                format!("{parent_path}\\{text}")
            };
            e.name_id = Some(self.name_id(r.name)?);
            e.dat_id = self.dat_id(r.dat)?;
            e.game_id = self.opt_text(r.game.id);
            e.serial = self.opt_text(r.game.serial);
        }
        Ok(e)
    }

    fn leave_dir(&mut self, e: DirEntry) -> Result<(), String> {
        self.ins_dir
            .execute(params![
                e.id, e.name_id, e.path, e.ftype, e.dat_id, e.have, e.missing, e.game_id, e.mia,
                e.serial
            ])
            .map_err(err)?;
        Ok(())
    }

    fn file(&mut self, ctx: &mut DirEntry, f: &FileRec) -> Result<(), String> {
        if f.got_status == cache::GOT {
            ctx.have += 1;
        } else if f.dat_status == cache::IN_DAT_COLLECT && f.got_status == cache::NOT_GOT {
            ctx.missing += 1;
        }
        if f.mia & cache::MIA_MASK != 0 {
            ctx.mia += 1;
        }
        let d = self.d;
        let blob = |s: Option<Span>| s.filter(|s| !s.is_empty()).map(|s| s.bytes(d));
        self.file_total += 1;
        let id = self.file_total;
        let name_id = self.name_id(f.name)?;
        let dat_id = self.dat_id(f.dat)?;
        let game_id = self.opt_text(f.game.id);
        let serial = self.opt_text(f.game.serial);
        let dump_status = self.opt_text(f.dump_status);
        self.ins_file
            .execute(params![
                id,
                ctx.id,
                name_id,
                f.size.map(|s| s as i64),
                f.dat_status,
                f.got_status,
                dat_id,
                blob(f.hashes[0]),
                blob(f.hashes[1]),
                blob(f.hashes[2]),
                blob(f.alt[0]),
                blob(f.alt[1]),
                blob(f.alt[2]),
                game_id,
                f.mia,
                serial,
                dump_status,
            ])
            .map_err(err)?;
        if id >= self.next_report {
            let _ = writeln!(
                self.out,
                "  {} files ({:.0}%)",
                commas(id as i128),
                f.pos as f64 / d.len() as f64 * 100.0
            );
            let _ = self.out.flush();
            self.next_report += 1_000_000;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Stat {
    size: u64,
    mtime: f64,
}

/// Size and modification time; the time is computed the way Python's os.stat does it
/// (seconds + nanoseconds * 1e-9), so both programs store the same value.
fn stat_of(m: &fs::Metadata) -> Stat {
    let mtime = match m.modified().map(|t| t.duration_since(UNIX_EPOCH)) {
        Ok(Ok(d)) => d.as_secs() as f64 + d.subsec_nanos() as f64 * 1e-9,
        Ok(Err(before)) => {
            let d = before.duration();
            -(d.as_secs() as f64 + d.subsec_nanos() as f64 * 1e-9)
        }
        Err(_) => 0.0,
    };
    Stat {
        size: m.len(),
        mtime,
    }
}

fn cache_stat(p: &Path) -> Option<Stat> {
    fs::metadata(p).ok().map(|m| stat_of(&m))
}

/// Like Python's `Path.resolve()`: the real path of the longest part that exists,
/// with the rest (files or folders not there yet) added back unchanged.
fn resolve(p: &Path) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut rest = Vec::new();
    let mut cur = abs.as_path();
    loop {
        if let Ok(real) = dunce::canonicalize(cur) {
            return rest.iter().rev().fold(real, |acc, part| acc.join(part));
        }
        match (cur.parent(), cur.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                cur = parent;
            }
            _ => return abs,
        }
    }
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// The meta table of an existing database, or nothing if there is no usable one.
fn read_meta(path: &Path) -> HashMap<String, String> {
    let path = resolve(path);
    if !path.exists() {
        return HashMap::new();
    }
    let Ok(db) = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return HashMap::new();
    };
    let rows = || -> rusqlite::Result<HashMap<String, String>> {
        let mut st = db.prepare("SELECT key, value FROM meta")?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            ))
        })?;
        rows.collect()
    };
    rows().unwrap_or_default()
}

fn meta_is(meta: &HashMap<String, String>, key: &str, value: &str) -> bool {
    meta.get(key).map(String::as_str) == Some(value)
}

fn cache_changed(meta: &HashMap<String, String>, st: &Stat) -> bool {
    !meta_is(meta, "cache_size", &st.size.to_string())
        || !meta_is(meta, "cache_mtime", &py_float(st.mtime))
}

fn when(timestamp: f64) -> String {
    use chrono::{Local, LocalResult, TimeZone};
    match Local.timestamp_opt(timestamp.floor() as i64, 0) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => {
            t.format("%Y-%m-%d %H:%M").to_string()
        }
        LocalResult::None => timestamp.to_string(),
    }
}

/// True if the database was not built from this cache as it is now.
fn outdated(meta: &HashMap<String, String>, cache: &Path, st: &Stat) -> bool {
    !meta_is(meta, "cache", &resolve(cache).to_string_lossy()) || cache_changed(meta, st)
}

/// Lines saying how old the database is, compared with the cache on disk.
fn describe(
    meta: &HashMap<String, String>,
    db_path: &Path,
    cache: &Path,
    st: Option<Stat>,
) -> String {
    // databases made before "updated" was recorded: use the file's own time
    let updated = meta
        .get("updated")
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<f64>().ok())
        .or_else(|| cache_stat(db_path).map(|s| s.mtime))
        .unwrap_or(0.0);
    let cache_mtime = meta
        .get("cache_mtime")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let mut lines = vec![format!(
        "  database: updated {} from the cache saved {}",
        when(updated),
        when(cache_mtime)
    )];
    lines.push(match st {
        Some(s) => format!("  on disk:  cache saved {}", when(s.mtime)),
        None => "  on disk:  cache not found".into(),
    });
    if !meta_is(meta, "cache", &resolve(cache).to_string_lossy()) {
        lines.push(format!(
            "  database was built from {}\n  the configured cache is {}",
            meta.get("cache").map(String::as_str).unwrap_or("None"),
            cache.display()
        ));
    }
    lines.join("\n")
}

fn show_status(app: &App) {
    let meta = read_meta(&app.db);
    if meta.is_empty() {
        die(&format!(
            "No usable database at {}. Run:  rvfind update",
            app.db.display()
        ));
    }
    let cache = &app.settings.cache;
    let st = cache_stat(cache);
    println!(
        "Config:   {}\nDatabase: {}\nCache:    {}",
        app.settings.source,
        app.db.display(),
        cache.display()
    );
    println!("{}", describe(&meta, &app.db, cache, st));
    let schema = meta.get("schema").map(String::as_str).unwrap_or("");
    if !READABLE_SCHEMAS.contains(&schema) {
        println!("Needs an update: made by another version of this program.");
        return;
    }
    if schema != SCHEMA_VERSION {
        println!("This database lacks some newer fields: the next update adds them.");
    }
    if let Some(st) = st {
        println!(
            "{}",
            if outdated(&meta, cache, &st) {
                "The cache has changed: run update to refresh."
            } else {
                "Up to date."
            }
        );
    }
}

fn step(out: &mut dyn Write, started: Instant, msg: &str) {
    let _ = writeln!(out, "[{:6.0}s] {msg}", started.elapsed().as_secs_f64());
    let _ = out.flush();
}

fn update(
    app: &App,
    cache_arg: Option<&str>,
    force: bool,
    workdir: &Path,
    out: &mut dyn Write,
) -> Result<(), String> {
    let target = app.db.clone();
    let meta = read_meta(&target);
    let cache = cache_arg
        .map(PathBuf::from)
        .unwrap_or_else(|| app.settings.cache.clone());
    let st = match fs::metadata(&cache) {
        Ok(m) => stat_of(&m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(format!(
                "Cache not found: {}\nIf RomVault is saving it right now, try again in a moment.",
                cache.display()
            ))
        }
        Err(e) => return Err(format!("{}: {e}", cache.display())),
    };

    let current = meta_is(&meta, "schema", SCHEMA_VERSION) && !outdated(&meta, &cache, &st);
    if current && !force {
        let _ = writeln!(
            out,
            "Already up to date (cache saved {}). Use --force to import it again.",
            when(st.mtime)
        );
        return Ok(());
    }

    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf();
    fs::create_dir_all(workdir).map_err(|e| format!("{}: {e}", workdir.display()))?;
    fs::create_dir_all(&parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    // the database comes out a bit under twice the size of the cache
    let needed = st.size * 2;
    for folder in [workdir, parent.as_path()] {
        let free =
            fs4::available_space(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        if free < needed {
            return Err(format!(
                "Not enough space in {}: {:.1} GiB free, about {:.1} GiB needed.",
                folder.display(),
                gib(free),
                gib(needed)
            ));
        }
    }
    let work = workdir.join(format!("rvcache-build-{}.db", std::process::id()));
    let mut staged_name = target.file_name().unwrap_or_default().to_os_string();
    staged_name.push(".tmp");
    let staged = target.with_file_name(staged_name);
    let started = Instant::now();

    let result = build(&cache, &target, &work, &staged, started, out);
    let _ = fs::remove_file(&work);
    let _ = fs::remove_file(&staged);
    let files = result?;
    let size = fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    step(
        out,
        started,
        &format!(
            "done: {} files, database is {:.1} GiB",
            commas(files as i128),
            gib(size)
        ),
    );
    Ok(())
}

fn build(
    cache: &Path,
    target: &Path,
    work: &Path,
    staged: &Path,
    started: Instant,
    out: &mut dyn Write,
) -> Result<i64, String> {
    step(out, started, &format!("reading {}", cache.display()));
    let mut f = File::open(cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let st = stat_of(&f.metadata().map_err(err)?); // describes exactly the file being read
    let mut data = Vec::with_capacity(st.size as usize + 1);
    f.read_to_end(&mut data)
        .map_err(|e| format!("{}: {e}", cache.display()))?;
    drop(f);

    let db = Connection::open(work).map_err(err)?;
    db.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA cache_size=-500000;")
        .map_err(err)?;
    db.execute_batch(SCHEMA).map_err(err)?;
    step(out, started, &format!("importing into {}", work.display()));
    db.execute_batch("BEGIN").map_err(err)?;
    let files = {
        let mut builder = DbBuilder::new(&data, &db, out).map_err(err)?;
        let mut reader = Reader::new(&data);
        reader.read(&mut builder).map_err(|e| {
            format!(
                "Could not parse cache: {e} (reader at offset {})",
                reader.pos
            )
        })?;
        builder.file_total
    };
    db.execute_batch("COMMIT").map_err(err)?;
    drop(data);

    step(out, started, "creating name search index (a few minutes)");
    db.execute_batch(
        "CREATE VIRTUAL TABLE names_fts USING fts5\
         (name, content='names', content_rowid='id', tokenize='trigram', detail='none')",
    )
    .map_err(err)?;
    db.execute_batch("INSERT INTO names_fts(names_fts) VALUES ('rebuild')")
        .map_err(err)?;
    for sql in indexes() {
        let label = sql
            .split(" ON ")
            .next()
            .unwrap_or("")
            .to_lowercase()
            .replace("create", "creating");
        step(out, started, &label);
        db.execute_batch(&sql).map_err(err)?;
    }
    for (label, sql) in DUPLICATES {
        if let Some(label) = label {
            step(out, started, label);
        }
        db.execute_batch(sql).map_err(err)?;
    }
    let meta = [
        ("schema", SCHEMA_VERSION.to_string()),
        ("cache", resolve(cache).to_string_lossy().into_owned()),
        ("cache_size", st.size.to_string()),
        ("cache_mtime", py_float(st.mtime)),
        ("updated", py_float(now())),
        (
            "took",
            (started.elapsed().as_secs_f64().round_ties_even() as i64).to_string(),
        ),
    ];
    for (k, v) in &meta {
        db.execute("INSERT INTO meta VALUES (?,?)", params![k, v])
            .map_err(err)?;
    }
    db.close().map_err(|(_, e)| err(e))?;

    step(out, started, &format!("copying to {}", target.display()));
    fs::copy(work, staged).map_err(|e| format!("copying to {}: {e}", staged.display()))?;
    fs::rename(staged, target).map_err(|e| format!("replacing {}: {e}", target.display()))?;
    Ok(files)
}

// ---------------------------------------------------------------- search

/// The cache is newer than the database: say so, and update if the user wants.
fn offer_update(app: &App, meta: &HashMap<String, String>, st: &Stat) {
    eprintln!("The cache has changed since the database was updated.");
    eprintln!(
        "{}",
        describe(meta, &app.db, &app.settings.cache, Some(*st))
    );
    // only ask when someone is there to answer
    if !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        eprintln!("Searching the old data. Run 'rvfind update' to refresh.\n");
        return;
    }
    let duration = match meta.get("took").and_then(|t| t.parse::<f64>().ok()) {
        Some(took) => format!(
            "about {} min",
            ((took / 60.0).round_ties_even() as i64).max(1)
        ),
        None => "several minutes".to_string(),
    };
    eprint!("Update now? It takes {duration}. [y/N] ");
    let _ = io::stderr().flush();
    let mut answer = String::new();
    let _ = io::stdin().read_line(&mut answer);
    if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        return;
    }
    // progress goes to stderr, to keep it out of the results
    if let Err(e) = update(
        app,
        None,
        false,
        &config::default_workdir(),
        &mut io::stderr(),
    ) {
        eprintln!("Update failed: {e}\nSearching the old data.");
    }
    eprintln!();
}

fn open_db(app: &App, s: &Search) -> Connection {
    let path = resolve(&app.db);
    if !path.exists() {
        die(&format!(
            "No database at {}. Run:  rvfind update",
            path.display()
        ));
    }
    let meta = read_meta(&path);
    if !READABLE_SCHEMAS.contains(&meta.get("schema").map(String::as_str).unwrap_or("")) {
        die("The database is unreadable or from another version of this program. Run:  rvfind update");
    }
    if !s.no_update {
        if let Some(st) = cache_stat(&app.settings.cache) {
            if outdated(&meta, &app.settings.cache, &st) {
                offer_update(app, &meta, &st);
            }
        }
    }
    let needed = match s.kind {
        Kind::Dupes => 6,
        Kind::Serial => 5,
        _ if s.mia => 4,
        _ => 3,
    };
    let schema: i64 = read_meta(&path)
        .get("schema")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if schema < needed {
        let what = match needed {
            6 => "duplicate information",
            5 => "serials",
            _ => "MIA status",
        };
        die(&format!(
            "This database has no {what} yet. Run:  rvfind update"
        ));
    }
    Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap_or_else(|e| die(&format!("Cannot open {}: {e}", path.display())))
}

const FN_FLAGS: FunctionFlags =
    FunctionFlags::SQLITE_UTF8.union(FunctionFlags::SQLITE_DETERMINISTIC);

fn text_arg(v: ValueRef<'_>) -> Option<std::borrow::Cow<'_, str>> {
    match v {
        ValueRef::Text(t) | ValueRef::Blob(t) => Some(String::from_utf8_lossy(t)),
        ValueRef::Integer(n) => Some(n.to_string().into()),
        ValueRef::Real(x) => Some(py_float(x).into()),
        ValueRef::Null => None,
    }
}

/// (LIKE prefilter, exact test) for a pattern using * and ?.
fn name_matcher(pattern: &str) -> (String, Regex) {
    let pattern = if !pattern.contains('*') && !pattern.contains('?') {
        format!("*{pattern}*")
    } else {
        pattern.to_string()
    };
    let mut re = String::from(r"(?is)\A(?:");
    let mut buf = [0u8; 4];
    for c in pattern.chars() {
        match c {
            '*' => re.push_str(".*"),
            '?' => re.push('.'),
            c => re.push_str(&regex::escape(c.encode_utf8(&mut buf))),
        }
    }
    re.push_str(r")\z");
    // LIKE only ignores case for ASCII, so let it skip over other characters.
    let like = pattern
        .chars()
        .map(|c| match c {
            '*' => '%',
            '?' => '_',
            c if !c.is_ascii() => '_',
            c => c,
        })
        .collect();
    let regex = regex::RegexBuilder::new(&re)
        .size_limit(1 << 26)
        .build()
        .unwrap_or_else(|e| die(&format!("Bad pattern '{pattern}': {e}")));
    (like, regex)
}

/// Make under(path) available for --under, and say whether it is in use.
fn under_filter(s: &Search, db: &Connection) -> rusqlite::Result<bool> {
    let Some(under) = s.under.as_deref().filter(|u| !u.is_empty()) else {
        return Ok(false);
    };
    let prefix = under.replace('/', "\\").trim_matches('\\').to_lowercase() + "\\";
    db.create_scalar_function("under", 1, FN_FLAGS, move |ctx| {
        Ok(text_arg(ctx.get_raw(0)).map(|p| {
            let mut p = p.to_lowercase();
            p.push('\\');
            p.starts_with(&prefix)
        }))
    })?;
    Ok(true)
}

/// SQL conditions for --missing / --have / --mia / --under, for the files and dirs tables.
fn filters(s: &Search, db: &Connection) -> rusqlite::Result<(String, String)> {
    let mut file_sql: Vec<String> = Vec::new();
    let mut dir_sql: Vec<&str> = Vec::new();
    if s.missing {
        file_sql.push(format!(
            "f.dat_status = {} AND f.got_status = {}",
            cache::IN_DAT_COLLECT,
            cache::NOT_GOT
        ));
        dir_sql.push("d.missing > 0");
    }
    if s.have {
        file_sql.push("f.got_status = 1".into());
        dir_sql.push("d.have > 0");
    }
    if s.mia {
        file_sql.push(format!("(f.mia & {}) != 0", cache::MIA_MASK));
        dir_sql.push("d.mia > 0");
    }
    if under_filter(s, db)? {
        file_sql.push("under(d.path)".into());
        dir_sql.push("under(d.path)");
    }
    let f = file_sql.iter().map(|p| format!(" AND {p}")).collect();
    let d = dir_sql.iter().map(|p| format!(" AND {p}")).collect();
    Ok((f, d))
}

/// What to select for fields added later: NULL if the database predates them.
struct Cols {
    file_mia: &'static str,
    dir_mia: &'static str,
    file_serial: &'static str,
    dir_serial: &'static str,
    dump_status: &'static str,
    dat_version: &'static str,
}

fn newer_columns(db: &Connection) -> rusqlite::Result<Cols> {
    let has = |table: &str, column: &str| -> rusqlite::Result<bool> {
        let mut st = db.prepare(&format!("PRAGMA table_info({table})"))?;
        let names = st
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(names.iter().any(|n| n == column))
    };
    let (mia, serial) = (has("files", "mia")?, has("files", "serial")?);
    let pick = |yes: bool, col: &'static str| if yes { col } else { "NULL" };
    Ok(Cols {
        file_mia: pick(mia, "f.mia"),
        dir_mia: pick(mia, "d.mia"),
        file_serial: pick(serial, "COALESCE(f.serial, d.serial)"),
        dir_serial: pick(serial, "d.serial"),
        dump_status: pick(serial, "f.dump_status"),
        dat_version: pick(serial, "t.version"),
    })
}

fn file_select(source: &str, where_: &str, c: &Cols) -> String {
    format!(
        "
SELECT f.dat_status, f.got_status, f.size, f.crc, f.md5, f.sha1, d.path, n.name, t.name,
       COALESCE(f.game_id, d.game_id), t.site, {}, {}, {}, {}
FROM {source}
JOIN dirs d ON d.id = f.dir_id
JOIN names n ON n.id = f.name_id
LEFT JOIN dats t ON t.id = f.dat_id
WHERE 1 {where_}
",
        c.file_mia, c.file_serial, c.dump_status, c.dat_version
    )
}

fn dir_select(source: &str, where_: &str, c: &Cols) -> String {
    format!(
        "
SELECT d.type, d.path, d.have, d.missing, t.name, d.game_id, t.site, {}, {}, {}
FROM {source}
LEFT JOIN dats t ON t.id = d.dat_id
WHERE 1 {where_}
",
        c.dir_mia, c.dir_serial, c.dat_version
    )
}

/// One result. Fields that only some kinds of result have are Options:
/// `None` means the key is absent (as in the Python dicts).
#[derive(Default)]
struct Out {
    status: String,
    kind: &'static str,
    size: Option<i64>,
    crc: String,
    md5: String,
    sha1: String,
    path: String,
    dat: String,
    game_id: String,
    url: String,
    serial: String,
    dat_version: String,
    /// files: Some(MIA flag, None if the database predates it)
    mia: Option<Option<bool>>,
    /// files: Some(dump status, maybe empty)
    dump_status: Option<String>,
    /// archives: files have, missing, MIA
    counts: Option<(i64, i64, Option<i64>)>,
    /// dupes: duplicate files, files, duplicate bytes
    dup: Option<(i64, i64, i64)>,
    keeper: Option<String>,
}

fn opt_s(r: &Row, i: usize) -> rusqlite::Result<Option<String>> {
    Ok(text_arg(r.get_ref(i)?).map(|s| s.into_owned()))
}

fn s(r: &Row, i: usize) -> rusqlite::Result<String> {
    Ok(opt_s(r, i)?.unwrap_or_default())
}

fn hexed(r: &Row, i: usize) -> rusqlite::Result<String> {
    Ok(match r.get_ref(i)? {
        ValueRef::Blob(b) => hex(b),
        _ => String::new(),
    })
}

/// Web page for a game; only redump.info ids are known to map to one.
fn game_url(game_id: &str, site: &str) -> String {
    if !game_id.is_empty()
        && game_id.chars().all(|c| c.is_ascii_digit())
        && site.to_lowercase().contains("redump.info")
    {
        format!("https://redump.info/disc/{game_id}")
    } else {
        String::new()
    }
}

fn file_row(r: &Row) -> rusqlite::Result<Out> {
    let dat_status: i64 = r.get(0)?;
    let got: i64 = r.get(1)?;
    let status = if got == 1 {
        match dat_status {
            4 => "TOSORT",
            3 => "NOT IN DAT",
            _ => "HAVE",
        }
        .to_string()
    } else if got == 0 {
        match dat_status {
            0 => "MISSING",
            1 => "MERGED",
            2 => "NODUMP",
            _ => "NOT GOT",
        }
        .to_string()
    } else {
        cache::GOT_STATUS
            .get(got as usize)
            .copied()
            .unwrap_or("?")
            .to_uppercase()
    };
    let folder = s(r, 6)?;
    let name = s(r, 7)?;
    let game_id = s(r, 9)?;
    let site = s(r, 10)?;
    let mia: Option<i64> = r.get(11)?;
    Ok(Out {
        status,
        kind: "file",
        size: r.get(2)?,
        crc: hexed(r, 3)?,
        md5: hexed(r, 4)?,
        sha1: hexed(r, 5)?,
        path: if folder.is_empty() {
            name
        } else {
            format!("{folder}\\{name}")
        },
        dat: s(r, 8)?,
        url: game_url(&game_id, &site),
        game_id,
        serial: s(r, 12)?,
        dump_status: Some(s(r, 13)?),
        dat_version: s(r, 14)?,
        mia: Some(mia.map(|m| m & cache::MIA_MASK as i64 != 0)),
        ..Default::default()
    })
}

fn kind_name(ftype: i64) -> &'static str {
    match ftype {
        1 => "folder",
        2 => "zip",
        _ => "7z",
    }
}

fn dir_row(r: &Row) -> rusqlite::Result<Out> {
    let kind = kind_name(r.get(0)?);
    let have: i64 = r.get(2)?;
    let missing: i64 = r.get(3)?;
    let mia: Option<i64> = r.get(7)?;
    let mut status = if kind == "folder" {
        String::new()
    } else {
        format!("{have} have, {missing} missing")
    };
    if !status.is_empty() && mia.unwrap_or(0) != 0 {
        status += &format!(", {} MIA", mia.unwrap_or(0));
    }
    let game_id = s(r, 5)?;
    let site = s(r, 6)?;
    Ok(Out {
        status,
        kind,
        path: s(r, 1)?,
        dat: s(r, 4)?,
        url: game_url(&game_id, &site),
        game_id,
        serial: s(r, 8)?,
        dat_version: s(r, 9)?,
        counts: if kind == "folder" {
            None
        } else {
            Some((have, missing, mia))
        },
        ..Default::default()
    })
}

fn human(size: i64) -> String {
    if size < 1024 {
        return format!("{} bytes", commas(size as i128));
    }
    let mut x = size as f64;
    for unit in ["KiB", "MiB", "GiB"] {
        x /= 1024.0;
        if x < 1024.0 || unit == "GiB" {
            return format!("{} {unit}", commas_f(x, 1));
        }
    }
    unreachable!()
}

fn dupe_dir_row(r: &Row) -> rusqlite::Result<Out> {
    let kind = kind_name(r.get(0)?);
    let files: i64 = r.get(2)?;
    let dup_files: i64 = r.get(3)?;
    let dup_bytes: i64 = r.get::<_, Option<i64>>(5)?.unwrap_or(0);
    let which = if dup_files == files {
        format!("all {}", commas(files as i128))
    } else {
        format!("{} of {}", commas(dup_files as i128), commas(files as i128))
    };
    let noun = if files == 1 { "file" } else { "files" };
    Ok(Out {
        status: format!(
            "{which} {noun} already in your collection, {}",
            human(dup_bytes)
        ),
        kind,
        path: s(r, 1)?,
        dup: Some((dup_files, files, dup_bytes)),
        ..Default::default()
    })
}

fn dupe_file_row(r: &Row) -> rusqlite::Result<Out> {
    Ok(Out {
        status: "DUPLICATE".into(),
        kind: "file",
        size: r.get(0)?,
        crc: hexed(r, 1)?,
        md5: hexed(r, 2)?,
        sha1: hexed(r, 3)?,
        path: format!("{}\\{}", s(r, 4)?, s(r, 5)?),
        keeper: Some(format!("{}\\{}", s(r, 6)?, s(r, 7)?)),
        ..Default::default()
    })
}

// ---------------------------------------------------------------- output

trait Sink {
    /// Take one result; false means stop (limit reached).
    fn push(&mut self, row: Out) -> io::Result<bool>;
    fn finish(&mut self) -> io::Result<()>;
}

fn stdout_writer() -> Box<dyn Write> {
    if io::stdout().is_terminal() {
        Box::new(io::stdout())
    } else {
        Box::new(BufWriter::with_capacity(1 << 16, io::stdout()))
    }
}

struct TextSink {
    out: Box<dyn Write>,
    limit: i64,
    count: i64,
    verbose: bool,
    stopped: bool,
}

impl Sink for TextSink {
    fn push(&mut self, row: Out) -> io::Result<bool> {
        if self.limit != 0 && self.count >= self.limit {
            writeln!(
                self.out,
                "\nStopped at {} results. Use --limit 0 for all, or --csv FILE.",
                self.limit
            )?;
            self.stopped = true;
            return Ok(false);
        }
        self.count += 1;
        let size = row
            .size
            .map(|s| format!("{} bytes", commas(s as i128)))
            .unwrap_or_default();
        let details = [
            row.status.clone(),
            if row.mia.flatten() == Some(true) {
                "MIA".into()
            } else {
                String::new()
            },
            row.dump_status.clone().unwrap_or_default(),
            if row.kind != "file" {
                row.kind.to_string()
            } else {
                String::new()
            },
            size,
            if row.crc.is_empty() {
                String::new()
            } else {
                format!("crc {}", row.crc)
            },
            if row.game_id.is_empty() {
                String::new()
            } else {
                format!("id {}", row.game_id)
            },
            if row.serial.is_empty() {
                String::new()
            } else {
                format!("serial {}", row.serial)
            },
        ];
        let details: Vec<&str> = details
            .iter()
            .map(String::as_str)
            .filter(|x| !x.is_empty())
            .collect();
        writeln!(self.out, "{}", row.path)?;
        writeln!(self.out, "    {}", details.join(" | "))?;
        if !row.url.is_empty() {
            writeln!(self.out, "    {}", row.url)?;
        }
        if let Some(k) = row.keeper.as_deref().filter(|k| !k.is_empty()) {
            writeln!(self.out, "    already at: {k}")?;
        }
        if self.verbose {
            for (label, value) in [
                ("md5", &row.md5),
                ("sha1", &row.sha1),
                ("dat", &row.dat),
                ("dat version", &row.dat_version),
            ] {
                if !value.is_empty() {
                    writeln!(self.out, "    {label}: {value}")?;
                }
            }
        }
        Ok(true)
    }

    fn finish(&mut self) -> io::Result<()> {
        if !self.stopped {
            if self.count > 0 {
                writeln!(self.out, "\n{} result(s)", commas(self.count as i128))?;
            } else {
                writeln!(self.out, "Nothing found.")?;
            }
        }
        self.out.flush()
    }
}

struct JsonObj {
    buf: String,
    first: bool,
}

impl JsonObj {
    fn new() -> Self {
        JsonObj {
            buf: String::from("{"),
            first: true,
        }
    }
    fn key(&mut self, k: &str) {
        if !self.first {
            self.buf.push_str(", ");
        }
        self.first = false;
        json_str(k, &mut self.buf);
        self.buf.push_str(": ");
    }
    fn str(&mut self, k: &str, v: Option<&str>) {
        self.key(k);
        match v {
            Some(v) => json_str(v, &mut self.buf),
            None => self.buf.push_str("null"),
        }
    }
    fn int(&mut self, k: &str, v: Option<i64>) {
        self.key(k);
        match v {
            Some(v) => self.buf.push_str(&v.to_string()),
            None => self.buf.push_str("null"),
        }
    }
    fn boolean(&mut self, k: &str, v: Option<bool>) {
        self.key(k);
        self.buf.push_str(match v {
            Some(true) => "true",
            Some(false) => "false",
            None => "null",
        });
    }
    fn end(mut self) -> String {
        self.buf.push('}');
        self.buf
    }
}

fn nonempty(s: &str) -> Option<&str> {
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// Empty values become null. "mia" is only on files, the files_* counts only on archives.
fn json_entry(o: &Out) -> String {
    let is_file = o.kind == "file";
    let mut j = JsonObj::new();
    j.str("path", Some(&o.path));
    j.str("kind", Some(o.kind));
    j.str("status", if is_file { Some(&o.status) } else { None });
    j.int("size", o.size);
    j.str("crc", nonempty(&o.crc));
    j.str("md5", nonempty(&o.md5));
    j.str("sha1", nonempty(&o.sha1));
    j.str("dat", nonempty(&o.dat));
    j.str("game_id", nonempty(&o.game_id));
    j.str("url", nonempty(&o.url));
    j.str("serial", nonempty(&o.serial));
    j.str("dat_version", nonempty(&o.dat_version));
    if is_file {
        j.boolean("mia", o.mia.flatten());
        j.str("dump_status", o.dump_status.as_deref().and_then(nonempty));
    }
    if let Some((have, missing, mia)) = o.counts {
        j.int("files_have", Some(have));
        j.int("files_missing", Some(missing));
        j.int("files_mia", mia);
    }
    if let Some((dup_files, total, bytes)) = o.dup {
        j.int("dup_files", Some(dup_files));
        j.int("dup_total", Some(total));
        j.int("dup_bytes", Some(bytes));
    }
    if let Some(k) = &o.keeper {
        j.str("keeper", Some(k));
    }
    j.end()
}

/// A JSON array, one entry at a time so large results need little memory.
struct JsonSink {
    out: Box<dyn Write>,
    limit: i64,
    count: i64,
    started: bool,
    stopped: bool,
}

impl Sink for JsonSink {
    fn push(&mut self, row: Out) -> io::Result<bool> {
        if !self.started {
            self.out.write_all(b"[")?;
            self.started = true;
        }
        if self.limit != 0 && self.count >= self.limit {
            self.stopped = true;
            return Ok(false);
        }
        let sep = if self.count > 0 { "," } else { "" };
        write!(self.out, "{sep}\n  {}", json_entry(&row))?;
        self.count += 1;
        Ok(true)
    }

    fn finish(&mut self) -> io::Result<()> {
        if !self.started {
            self.out.write_all(b"[")?;
        }
        self.out
            .write_all(if self.count > 0 { b"\n]\n" } else { b"]\n" })?;
        self.out.flush()?;
        if self.stopped {
            eprintln!("Stopped at {} results.", self.limit);
        }
        Ok(())
    }
}

const CSV_FIELDS: [&str; 18] = [
    "status",
    "kind",
    "size",
    "crc",
    "md5",
    "sha1",
    "path",
    "dat",
    "game_id",
    "url",
    "mia",
    "serial",
    "dump_status",
    "dat_version",
    "dup_files",
    "dup_total",
    "dup_bytes",
    "keeper",
];

struct CsvSink {
    w: BufWriter<File>,
    path: String,
    count: i64,
}

impl Sink for CsvSink {
    fn push(&mut self, o: Out) -> io::Result<bool> {
        let opt = |v: Option<i64>| v.map(|v| v.to_string()).unwrap_or_default();
        let mia = match o.mia.flatten() {
            Some(true) => "True",
            Some(false) => "False",
            None => "",
        };
        let (dup_files, dup_total, dup_bytes) = match o.dup {
            Some((a, b, c)) => (Some(a), Some(b), Some(c)),
            None => (None, None, None),
        };
        let (size, dup_files, dup_total, dup_bytes) =
            (opt(o.size), opt(dup_files), opt(dup_total), opt(dup_bytes));
        csv_row(
            &mut self.w,
            &[
                &o.status,
                o.kind,
                &size,
                &o.crc,
                &o.md5,
                &o.sha1,
                &o.path,
                &o.dat,
                &o.game_id,
                &o.url,
                mia,
                &o.serial,
                o.dump_status.as_deref().unwrap_or(""),
                &o.dat_version,
                &dup_files,
                &dup_total,
                &dup_bytes,
                o.keeper.as_deref().unwrap_or(""),
            ],
        )?;
        self.count += 1;
        Ok(true)
    }

    fn finish(&mut self) -> io::Result<()> {
        self.w.flush()?;
        println!(
            "{} results written to {}",
            commas(self.count as i128),
            self.path
        );
        Ok(())
    }
}

// ---------------------------------------------------------------- searches

/// Run a query and pass each row to the sink. Returns false if the sink wants no more.
fn run_query<P: rusqlite::Params>(
    db: &Connection,
    sql: &str,
    params: P,
    map: fn(&Row) -> rusqlite::Result<Out>,
    sink: &mut dyn Sink,
) -> Result<bool, String> {
    let mut st = db.prepare(sql).map_err(err)?;
    let mut rows = st.query(params).map_err(err)?;
    while let Some(r) = rows.next().map_err(err)? {
        if !sink.push(map(r).map_err(err)?).map_err(err)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn search_hash(db: &Connection, s: &Search, sink: &mut dyn Sink) -> Result<(), String> {
    let mut wanted = Vec::new();
    for value in &s.values {
        let text = value.trim().to_lowercase();
        let text = text.strip_prefix("0x").unwrap_or(&text);
        let column = match text.chars().count() {
            8 => Some("crc"),
            32 => Some("md5"),
            40 => Some("sha1"),
            _ => None,
        };
        let ok = text.bytes().all(|b| b.is_ascii_hexdigit());
        let Some(column) = column.filter(|_| ok) else {
            die(&format!(
                "'{value}' is not a CRC32 (8 hex digits), MD5 (32) or SHA1 (40)."
            ));
        };
        let blob: Vec<u8> = (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect();
        wanted.push((column, blob));
    }
    let (file_where, _) = filters(s, db).map_err(err)?;
    let cols = newer_columns(db).map_err(err)?;
    for (column, blob) in wanted {
        // alt_* holds the second hash set of files that have a header
        let source = format!(
            "(SELECT id FROM files WHERE {column} = :h UNION \
             SELECT id FROM files WHERE alt_{column} = :h) m CROSS JOIN files f ON f.id = m.id"
        );
        let sql = file_select(&source, &file_where, &cols);
        if !run_query(db, &sql, named_params! {":h": blob}, file_row, sink)? {
            return Ok(());
        }
    }
    Ok(())
}

fn search_name(db: &Connection, s: &Search, sink: &mut dyn Sink) -> Result<(), String> {
    let (file_where, dir_where) = filters(s, db).map_err(err)?;
    let cols = newer_columns(db).map_err(err)?;
    db.execute_batch("CREATE TEMP TABLE hits (id INTEGER PRIMARY KEY)")
        .map_err(err)?;
    for (index, pattern) in s.values.iter().enumerate() {
        let (like, regex) = name_matcher(pattern);
        db.create_scalar_function(&format!("match{index}"), 1, FN_FLAGS, move |ctx| {
            Ok(text_arg(ctx.get_raw(0)).map(|t| regex.is_match(&t)))
        })
        .map_err(err)?;
        // the trigram index needs 3 ordinary characters in a row to be fast
        db.execute(
            &format!("INSERT OR IGNORE INTO hits SELECT rowid FROM names_fts WHERE name LIKE ? AND match{index}(name)"),
            [&like],
        )
        .map_err(err)?;
    }
    if !s.files_only {
        let sql = dir_select(
            "hits CROSS JOIN dirs d ON d.name_id = hits.id",
            &dir_where,
            &cols,
        );
        if !run_query(db, &sql, [], dir_row, sink)? {
            return Ok(());
        }
    }
    let sql = file_select(
        "hits CROSS JOIN files f ON f.name_id = hits.id",
        &file_where,
        &cols,
    );
    run_query(db, &sql, [], file_row, sink)?;
    Ok(())
}

/// Spaces and dashes are ignored, so SLPM-80238 finds "SLPM 80238".
fn clean_serial(text: &str) -> String {
    text.chars()
        .filter(|&c| !(c.is_whitespace() || c == '-' || ('\x1c'..='\x1f').contains(&c)))
        .collect()
}

fn search_serial(db: &Connection, s: &Search, sink: &mut dyn Sink) -> Result<(), String> {
    let (file_where, dir_where) = filters(s, db).map_err(err)?;
    let cleaned: Vec<String> = s.values.iter().map(|p| clean_serial(p)).collect();
    if cleaned.iter().any(String::is_empty) {
        die("A serial pattern needs more than spaces and dashes.");
    }
    let tests: Vec<Regex> = cleaned.iter().map(|p| name_matcher(p).1).collect();
    // a stored serial may be a list ("ULJM 06340, ULJM 06341"): any one of them can match
    db.create_scalar_function("serial_match", 1, FN_FLAGS, move |ctx| {
        Ok(text_arg(ctx.get_raw(0)).map(|value| {
            std::iter::once(&*value)
                .chain(value.split(','))
                .any(|part| {
                    let part = clean_serial(part);
                    tests.iter().any(|t| t.is_match(&part))
                })
        }))
    })
    .map_err(err)?;
    let cols = newer_columns(db).map_err(err)?;
    let where_ = format!(" AND d.serial IS NOT NULL AND serial_match(d.serial){dir_where}");
    if !run_query(db, &dir_select("dirs d", &where_, &cols), [], dir_row, sink)? {
        return Ok(());
    }
    // files only carry a serial of their own when they are not inside a game folder
    let source =
        "(SELECT id FROM files WHERE serial IS NOT NULL) m CROSS JOIN files f ON f.id = m.id";
    let where_ = format!(" AND serial_match(f.serial){file_where}");
    run_query(db, &file_select(source, &where_, &cols), [], file_row, sink)?;
    Ok(())
}

/// Files whose identical content is repeated inside the chosen subtree itself,
/// with no DAT-set copy needed. Keep one copy of each group (the first one found);
/// the rest are reported as duplicates, pointing at the copy that was kept. This is
/// worked out from the files table at query time, so it follows --under.
fn dupes_within(db: &Connection, s: &Search, sink: &mut dyn Sink) -> Result<(), String> {
    // Resolve --under to a small set of folder ids once (the dirs table is tiny beside
    // files, so under() runs thousands of times, not tens of millions), then scan the
    // files table and probe that set by primary key. NOT INDEXED forces a sequential
    // scan: left to itself the planner walks the sha1 index and does a random rowid
    // lookup per row, which on a multi-gigabyte cache is pathologically slow.
    let from = if under_filter(s, db).map_err(err)? {
        db.execute_batch(
            "CREATE TEMP TABLE scope_dirs (id INTEGER PRIMARY KEY);
             INSERT INTO scope_dirs SELECT id FROM dirs d WHERE under(d.path)",
        )
        .map_err(err)?;
        "files f NOT INDEXED JOIN scope_dirs sd ON sd.id = f.dir_id"
    } else {
        "files f NOT INDEXED"
    };
    // one pass over the files you have, then group by content within that subtree
    db.execute_batch(&format!(
        "CREATE TEMP TABLE scoped AS
         SELECT f.id, f.sha1, f.size FROM {from}
         WHERE f.got_status = 1 AND f.sha1 IS NOT NULL AND f.size > 0;
         CREATE INDEX scoped_h ON scoped(sha1, size);
         CREATE TEMP TABLE wgrp AS
         SELECT sha1, size, MIN(id) AS keeper, COUNT(*) AS n
         FROM scoped GROUP BY sha1, size HAVING COUNT(*) > 1"
    ))
    .map_err(err)?;
    let (groups, extra, bytes): (i64, i64, i64) = db
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(n - 1), 0), COALESCE(SUM((n - 1) * size), 0) FROM wgrp",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(err)?;
    eprintln!(
        "{} file(s) repeated within the subtree in {} group(s), {} to reclaim keeping one of each.",
        commas(extra as i128),
        commas(groups as i128),
        human(bytes)
    );
    let sql = "SELECT f.size, f.crc, f.md5, f.sha1, d.path, n.name, kd.path, kn.name \
         FROM wgrp g \
         JOIN scoped sc ON sc.sha1 = g.sha1 AND sc.size = g.size AND sc.id <> g.keeper \
         JOIN files f ON f.id = sc.id \
         JOIN dirs d ON d.id = f.dir_id JOIN names n ON n.id = f.name_id \
         JOIN files k ON k.id = g.keeper JOIN dirs kd ON kd.id = k.dir_id \
         JOIN names kn ON kn.id = k.name_id \
         ORDER BY f.size DESC, d.path, n.name";
    run_query(db, sql, [], dupe_file_row, sink)?;
    Ok(())
}

/// Folders and archives outside your DAT sets whose files you already have elsewhere.
fn search_dupes(db: &Connection, s: &Search, sink: &mut dyn Sink) -> Result<(), String> {
    if s.within {
        return dupes_within(db, s, sink);
    }
    let where_ = if s.partial {
        ""
    } else {
        " AND d.id IN (SELECT dir_id FROM dupdirs WHERE files = dup_files)"
    };
    let under = if under_filter(s, db).map_err(err)? {
        " AND under(d.path)"
    } else {
        ""
    };
    let (total, size): (i64, i64) = db
        .query_row(
            &format!(
                "SELECT COUNT(*), COALESCE(SUM(u.dup_bytes), 0) FROM dupdirs u \
                 JOIN dirs d ON d.id = u.dir_id WHERE 1 {where_}{under}"
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(err)?;
    let what = if s.partial {
        "with some"
    } else {
        "with all their files"
    };
    eprintln!(
        "{} folders and archives {what} already in your collection, {}.",
        commas(total as i128),
        human(size)
    );
    if s.files {
        let sql = format!(
            "SELECT e.size, f.crc, f.md5, f.sha1, d.path, n.name, kd.path, kn.name FROM extras e \
             JOIN dirs d ON d.id = e.dir_id JOIN files f ON f.id = e.file_id \
             JOIN names n ON n.id = f.name_id JOIN files k ON k.id = e.keeper_id \
             JOIN dirs kd ON kd.id = k.dir_id JOIN names kn ON kn.id = k.name_id \
             WHERE e.keeper_id IS NOT NULL {where_}{under} ORDER BY e.size DESC"
        );
        run_query(db, &sql, [], dupe_file_row, sink)?;
        return Ok(());
    }
    let sql = format!(
        "SELECT d.type, d.path, u.files, u.dup_files, u.bytes, u.dup_bytes FROM dupdirs u \
         JOIN dirs d ON d.id = u.dir_id WHERE 1 {where_}{under} ORDER BY u.dup_bytes DESC"
    );
    run_query(db, &sql, [], dupe_dir_row, sink)?;
    Ok(())
}

fn find(app: &App, s: Search) {
    let db = open_db(app, &s);
    // text output is cut short for reading; JSON is for programs, so it gets everything
    let mut sink: Box<dyn Sink> = if s.json {
        Box::new(JsonSink {
            out: stdout_writer(),
            limit: s.limit.unwrap_or(0),
            count: 0,
            started: false,
            stopped: false,
        })
    } else if let Some(path) = &s.csv {
        let file = File::create(path).unwrap_or_else(|e| die(&format!("Cannot write {path}: {e}")));
        let mut w = BufWriter::with_capacity(1 << 20, file);
        csv_row(&mut w, &CSV_FIELDS).unwrap_or_else(|e| die(&e.to_string()));
        Box::new(CsvSink {
            w,
            path: path.clone(),
            count: 0,
        })
    } else {
        Box::new(TextSink {
            out: stdout_writer(),
            limit: s.limit.unwrap_or(50),
            count: 0,
            verbose: s.verbose,
            stopped: false,
        })
    };
    let result = match s.kind {
        Kind::Hash => search_hash(&db, &s, sink.as_mut()),
        Kind::Name => search_name(&db, &s, sink.as_mut()),
        Kind::Serial => search_serial(&db, &s, sink.as_mut()),
        Kind::Dupes => search_dupes(&db, &s, sink.as_mut()),
    };
    if let Err(e) = result {
        die(&e);
    }
    if let Err(e) = sink.finish() {
        die(&e.to_string());
    }
}

fn main() {
    reset_sigpipe();
    let cli = Cli::parse();
    let settings = config::load(cli.config.as_deref()).unwrap_or_else(|e| die(&e));
    let db = cli
        .db
        .map(PathBuf::from)
        .unwrap_or_else(|| settings.database.clone());
    let app = App { settings, db };
    match cli.command {
        Cmd::Update(u) => {
            let workdir = u
                .workdir
                .map(PathBuf::from)
                .unwrap_or_else(config::default_workdir);
            if let Err(e) = update(
                &app,
                u.cache.as_deref(),
                u.force,
                &workdir,
                &mut io::stdout(),
            ) {
                die(&e);
            }
        }
        Cmd::Status => show_status(&app),
        Cmd::Hash { common, value } => find(&app, Search::with_common(Kind::Hash, common, value)),
        Cmd::Name {
            common,
            pattern,
            files_only,
        } => {
            let mut s = Search::with_common(Kind::Name, common, pattern);
            s.files_only = files_only;
            find(&app, s)
        }
        Cmd::Serial { common, pattern } => {
            find(&app, Search::with_common(Kind::Serial, common, pattern))
        }
        Cmd::Dupes {
            shared,
            partial,
            files,
            within,
        } => {
            let mut s = Search::new(Kind::Dupes, shared, Vec::new());
            s.partial = partial;
            s.files = files;
            s.within = within;
            find(&app, s)
        }
    }
}
