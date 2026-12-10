//! Read-only reader for the RomVault cache file (format version 3). Rust version of rvcache.py.
//!
//!     rvcache                                        # summary of the cache in config.ini
//!     rvcache RomVault3_3.Cache                      # summary of another cache
//!     rvcache RomVault3_3.Cache --csv all.csv        # export files
//!     rvcache RomVault3_3.Cache --csv m.csv --missing --under "RomVault\MAME"
use clap::Parser;
use rv_extras::cache::*;
use rv_extras::config;
use rv_extras::util::*;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

#[cfg(target_env = "musl")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Parser)]
#[command(
    name = "rvcache",
    version,
    about = "Read a RomVault cache file (read-only)."
)]
struct Args {
    /// cache file (default: the one in config.ini)
    cache: Option<String>,
    /// settings file (default: config.ini next to this program)
    #[arg(long)]
    config: Option<String>,
    /// export file entries to this CSV
    #[arg(long, value_name = "OUT")]
    csv: Option<String>,
    /// export only missing files
    #[arg(long)]
    missing: bool,
    /// export only below this folder, e.g. "RomVault\MAME"
    #[arg(long, default_value = "", value_name = "PATH")]
    under: String,
}

struct Export<'a> {
    d: &'a [u8],
    w: Option<BufWriter<File>>,
    missing_only: bool,
    under: String, // lower case, ending in a backslash; empty for no filter
    exported: u64,
}

impl Visitor for Export<'_> {
    type Ctx = String; // the folder path prefix

    fn enter_dir(&mut self, parent: Option<&String>, d: &DirRec) -> Result<String, String> {
        let prefix = parent.map(String::as_str).unwrap_or("");
        if self.w.is_none() || d.root {
            return Ok(prefix.to_string());
        }
        let name = d.name.text(self.d);
        let mut s = String::with_capacity(prefix.len() + name.len() + 1);
        s.push_str(prefix);
        s.push_str(&name);
        s.push('\\');
        Ok(s)
    }

    fn leave_dir(&mut self, _: String) -> Result<(), String> {
        Ok(())
    }

    fn file(&mut self, ctx: &mut String, f: &FileRec) -> Result<(), String> {
        let d = self.d;
        let Some(w) = self.w.as_mut() else {
            return Ok(());
        };
        if self.missing_only && (f.dat_status, f.got_status) != (IN_DAT_COLLECT, NOT_GOT) {
            return Ok(());
        }
        let full = format!("{ctx}{}", f.name.text(d));
        if !self.under.is_empty() && !(full.to_lowercase() + "\\").starts_with(&self.under) {
            return Ok(());
        }
        let hx = |s: Option<Span>| s.map(|s| hex(s.bytes(d))).unwrap_or_default();
        let size = f.size.map(|s| s.to_string()).unwrap_or_default();
        let (crc, sha1, md5) = (hx(f.hashes[0]), hx(f.hashes[1]), hx(f.hashes[2]));
        csv_row(
            w,
            &[
                &full,
                type_name(f.ftype),
                &size,
                &crc,
                &sha1,
                &md5,
                dat_status_name(f.dat_status),
                got_status_name(f.got_status),
                f.dat.map(|d| d.name.as_str()).unwrap_or(""),
                if f.mia & MIA_MASK != 0 { "yes" } else { "" },
            ],
        )
        .map_err(|e| e.to_string())?;
        self.exported += 1;
        Ok(())
    }
}

fn main() {
    reset_sigpipe();
    let args = Args::parse();
    let cache = match &args.cache {
        Some(c) => PathBuf::from(c),
        None => {
            config::load(args.config.as_deref())
                .unwrap_or_else(|e| die(&e))
                .cache
        }
    };
    if (args.missing || !args.under.is_empty()) && args.csv.is_none() {
        eprintln!("rvcache: error: --missing and --under need --csv");
        std::process::exit(2);
    }

    // Read everything at once so the file is closed again as soon as possible.
    let data = std::fs::read(&cache)
        .unwrap_or_else(|e| die(&format!("Cannot read {}: {e}", cache.display())));

    let mut w = None;
    if let Some(path) = &args.csv {
        let file = File::create(path).unwrap_or_else(|e| die(&format!("Cannot write {path}: {e}")));
        let mut out = BufWriter::with_capacity(1 << 20, file);
        csv_row(
            &mut out,
            &[
                "path",
                "type",
                "size",
                "crc",
                "sha1",
                "md5",
                "dat_status",
                "got_status",
                "dat",
                "mia",
            ],
        )
        .unwrap_or_else(|e| die(&e.to_string()));
        w = Some(out);
    }
    let under = args.under.trim_matches('\\').to_lowercase();
    let under = if under.is_empty() {
        under
    } else {
        under + "\\"
    };
    let mut export = Export {
        d: &data,
        w,
        missing_only: args.missing,
        under,
        exported: 0,
    };
    let mut reader = Reader::new(&data);
    let result = reader.read(&mut export);
    if let Some(w) = export.w.as_mut() {
        if let Err(e) = w.flush() {
            die(&format!(
                "Cannot write {}: {e}",
                args.csv.as_deref().unwrap_or("")
            ));
        }
    }
    if let Err(e) = result {
        die(&format!(
            "Could not parse cache: {e} (reader at offset {}). Any CSV output is incomplete.",
            reader.pos
        ));
    }

    let s = &reader.stats;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(
        out,
        "Parsed OK: {} bytes, end marker verified",
        commas(data.len() as i128)
    );
    let _ = writeln!(
        out,
        "Folders: {}   Archives: {}   DATs: {}   File entries: {}",
        commas(s.dirs as i128),
        commas(s.archives as i128),
        commas(s.dats as i128),
        commas(s.files() as i128)
    );
    let _ = writeln!(
        out,
        "MIA entries: {} (you have {} of them)",
        commas(s.mia as i128),
        commas(s.mia_got as i128)
    );
    let _ = writeln!(
        out,
        "\n{:<14}{:<12}{:>14}{:>16}",
        "DAT status", "Got status", "Files", "Size (GiB)"
    );
    for (ds, gs, n, bytes) in s.entries() {
        let _ = writeln!(
            out,
            "{:<14}{:<12}{:>14}{:>16}",
            dat_status_name(ds),
            got_status_name(gs),
            commas(n as i128),
            commas_f(bytes as f64 / (1u64 << 30) as f64, 1)
        );
    }
    if let Some(path) = &args.csv {
        let _ = writeln!(
            out,
            "\nExported {} rows to {path}",
            commas(export.exported as i128)
        );
    }
}
