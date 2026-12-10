# rv-extras: search your RomVault collection

Search everything [RomVault](https://www.romvault.com) knows about, by **hash**,
**name** or **serial**, and find files you already have a copy of, without opening
RomVault. It reads RomVault's cache file (read-only), copies it into an indexed
SQLite database, and searches that.

```
$ rvfind serial slpm80239
RomVault\Sony - PlayStation 2\Game A (Japan)
    folder | id 12345 | serial SLPM 80238, SLPM 80239
    https://redump.info/disc/12345
```

Two programs:

- **`rvfind`** builds the database and searches it.
- **`rvcache`** reads the cache directly: a summary, or a CSV export.

They come as ready-made programs for Windows, Linux and macOS. The same tools also
exist as Python scripts in [`python/`](python), for anyone who'd rather not run a
downloaded program; they give exactly the same results (see [Python version](#python-version)).

## Install

Download the archive for your system from the
[Releases](../../releases) page, unpack it anywhere, and you're done:

| System | Archive |
|---|---|
| Windows (most PCs) | `rv-extras-<version>-x86_64-pc-windows-msvc.zip` |
| Linux, WSL | `rv-extras-<version>-x86_64-unknown-linux-musl.tar.gz` (any distribution) |
| Linux on ARM | `rv-extras-<version>-aarch64-unknown-linux-musl.tar.gz` |
| macOS, Apple silicon | `rv-extras-<version>-aarch64-apple-darwin.tar.gz` |
| macOS, Intel | `rv-extras-<version>-x86_64-apple-darwin.tar.gz` |

Each archive has `rvfind`, `rvcache`, this README, the licenses and
`config.example.ini`. A `.sha256` file next to each archive lets you check the download.

- **macOS** blocks downloaded programs that aren't signed. After unpacking, run
  `xattr -d com.apple.quarantine rvfind rvcache` once.
- **Windows** may show a SmartScreen warning the first time; choose "More info", then
  "Run anyway".

Or build it yourself with [Rust](https://rustup.rs): `cargo install --path rust`
(see [Building](#building)).

## Quick start

1. Copy `config.example.ini` to `config.ini`, next to the programs, and set where
   your cache is (see [Configuration](#configuration)).
2. Build the database, then search:

```sh
rvfind update                 # first time: a few minutes for a large collection
rvfind hash a20dfb04          # CRC32, MD5 or SHA1
rvfind name '*zelda*usa*'     # * = any text, ? = one character
rvfind serial 'SLPM 80238'
rvfind dupes                  # things in ToSort you already have
```

On Windows run `rvfind.exe` from a terminal (PowerShell or Command Prompt), in the
folder where you unpacked it, as `.\rvfind`. Always quote patterns that contain `*`
or `?`.

## Configuration

`config.ini`, next to the programs:

```ini
[paths]
cache = D:\ROMVault\RomVault3_3.Cache
database = rvcache.db
```

- `cache` is RomVault's cache file, in the folder where RomVault is installed.
- `database` is the search database that `rvfind update` creates. It comes out a bit
  under twice the size of the cache.
- Paths can be absolute or relative to the folder holding `config.ini`, with `~` for
  your home folder. On Linux and WSL, `D:\...` is read as `/mnt/d/...`, so the same
  file works from Windows and WSL.
- `--config FILE`, `--db FILE` and `update --cache FILE` override it for one run.
- Typos in setting names are reported instead of ignored.
- Without a `config.ini`, the cache is looked for at `D:\ROMVault\RomVault3_3.Cache`
  (`/mnt/d/ROMVault/RomVault3_3.Cache` on Linux).

## Searching

### hash

```sh
rvfind hash 1176c7f11cf99db3106d338e651464b713132cff -v
rvfind hash a20dfb04 99bce7b188648ea18640499a350e5815
```

The type is picked by length: 8 hex digits is CRC32, 32 is MD5, 40 is SHA1. The
second hash set of files with headers is searched too. A file can only be found
by hashes the cache holds for it (DATs often list only some).

### name

```sh
rvfind name '*(USA)*.chd' --under 'RomVault\Consoles'
rvfind name zelda --missing
```

- Case is ignored. `*` is any text, `?` is one character; `[ ] ( )` are ordinary
  characters.
- Without a wildcard it finds names **containing** the text.
- It matches file names, and also archive and folder names (`--files-only` skips
  those).
- A pattern needs three ordinary characters in a row to be fast (well under a
  second). Something like `*zq*` falls back to a scan of every name, which takes a few
  seconds on a large collection.

### serial

```sh
rvfind serial 'SLPM*' --missing
```

Spaces and dashes are ignored (`SLPM-80238` finds `SLPM 80238`), and a game with
several serials (`ULJM 06340, ULJM 06341`) matches any one of them. Without a
wildcard it matches part of a serial.

### dupes

```sh
rvfind dupes                 # folders/archives you can probably delete
rvfind dupes --files         # one line per file, and where its copy is
rvfind dupes --partial --under ToSort
```

Finds folders and archives **outside your DAT sets** (in a ToSort folder, or in
no DAT) whose files you already have inside a DAT set. Two files count as the same when
their SHA1 and size match.

- The default lists only folders and archives where **every** file is already in
  your collection, biggest first, since only those can be removed whole.
- `--partial` adds ones where some files are duplicated. `--files` lists the
  individual duplicate files, each with the path of the copy you keep.
- Empty files never count as duplicates, but do not stop an archive from counting
  as fully duplicated.
- Only files RomVault has as present are considered; corrupt ones are skipped.
- Duplicates inside your DAT sets are not reported: the same file in two games is
  normal, and RomVault keeps it that way on purpose.
- It only reports. It never deletes or moves anything, and it reflects the cache,
  not the disk, so check before removing.
- Any folder RomVault scans as a ToSort location counts, such as a downloads or
  torrent folder. Something else may still be using those files (a torrent client
  seeding them, for instance), so a duplicate is not always safe to delete.

### Options for hash, name and serial

| Option | Meaning |
|---|---|
| `--missing` / `--have` | only entries you are missing / have |
| `--mia` | only entries flagged MIA (combines with the two above) |
| `--under PATH` | only below a folder, such as `"RomVault\Arcade"` |
| `--limit N` | most results to show; `0` is all (default 50 for text, all for JSON) |
| `--output json` | JSON array on screen |
| `--csv FILE` | write all results to a CSV file |
| `-v` | also show MD5, SHA1, DAT and DAT version |
| `--no-update` | skip the "cache has changed" check |

`dupes` takes `--under`, `--limit`, `--output`, `--csv`, `-v` and `--no-update`
as well, but not the status filters.

### What a result shows

```
RomVault\Nintendo - NES\Zelda II (USA) (Proto).zip
    0 have, 1 missing, 1 MIA | zip
RomVault\Nintendo - NES\Zelda II (USA) (Proto).zip\Zelda II (USA) (Proto).nes
    MISSING | MIA | 128 bytes | crc f6abcaad
```

- **Status:** `HAVE`, `MISSING`, `TOSORT`, `NOT IN DAT`, and so on. Archives show
  how many of their files you have and are missing.
- **MIA** and the DAT's **dump status** (`verified`, `baddump`, `none`) appear
  beside the status. MIA follows RomVault's own test, so a flag set only by you
  does not count.
- **id** is the game's `id` in the DAT. A link is only made for DATs from
  redump.info.

### JSON

`--output json` gives one object per result, with `null` for anything that does
not apply:

```json
{"path": "RomVault\\Sony - PlayStation 2\\Game B (Japan)\\Game B (Japan).chd", "kind": "file",
 "status": "MISSING", "size": 700, "crc": "37423001", "md5": "79a889...", "sha1": "556bd4...",
 "dat": "Sony - PlayStation 2", "game_id": "222", "url": "https://redump.info/disc/222",
 "serial": "SLPM-65000", "dat_version": "2026-12-01 01-02-03", "mia": true, "dump_status": "baddump"}
```

Files have `status`, `mia` and `dump_status`. Archives (`kind` is `zip` or `7z`)
have `files_have`, `files_missing` and `files_mia` instead. Notices and prompts
go to the error stream, so redirected JSON stays clean.

## Keeping it up to date

The database is a copy, so refresh it after RomVault saves changes:

```sh
rvfind status     # when was it updated? has the cache changed?
rvfind update     # does nothing if the cache has not changed
```

- If the cache has changed when you search, you are asked **"Update now?"**
  (default **No**). Without a terminal, or with `--no-update`, it just searches the
  old data.
- `update --force` imports again even if nothing changed.
- An update reads the whole cache into memory, so allow about as much free RAM as
  the cache size. It builds the database in your user cache folder first
  (`%LOCALAPPDATA%\rvfind`, `~/.cache/rvfind` or `~/Library/Caches/rvfind`; change it
  with `--workdir`), then copies it to its final place.
- If anything fails, the old database is kept.
- A database from an older version can still be searched but lacks the newer fields
  (MIA, serial, dump status, DAT version, duplicates). The next update adds them.

## rvcache

Reads the cache directly, without the database:

```sh
rvcache                                  # summary of the cache in config.ini
rvcache --csv missing.csv --missing --under 'RomVault\MAME'
```

The summary lists folders, archives, DATs, files by status, and MIA entries. It
also confirms the file parses completely.

## Python version

[`python/`](python) holds `rvfind.py`, `rvcache.py` and `rvconfig.py`: the same tools,
needing only Python 3.10 or newer with its standard library (SQLite 3.34 or newer, which
current Python releases include). Put `config.ini` next to the scripts and use
`python3 rvfind.py` wherever this README says `rvfind`.

Both versions use the same database, so either can build it and either can search it.
The programs are faster: on a 2.8 GiB cache with 21.9 million files, `update` took
4.2 minutes instead of 7.7, and most searches finish in 0.01–0.06 s instead of
0.2–0.5 s. Every change is tested to give byte-for-byte the same output in both
(`tests/parity.py`).

## How it works

- RomVault stores its cache as a custom binary file, version 3. The layout is taken
  from RomVault's source (`RomVaultCore/RvDB` in
  [RVWorld](https://github.com/RomVault/RVWorld)).
- The format is read in order, with no index, which is why a database is built for
  searching.
- Hash searches use indexes. Name searches use a trigram index over distinct
  names. See [docs/db_layout.md](docs/db_layout.md) for the tables and indexes.
- Nothing here writes to the cache or to RomVault's files.

## Limits

- It describes the cache, not the disk: it does not check that files still exist.
- The cache is only as current as RomVault's last save.
- If RomVault changes the cache format, the programs stop with an error rather
  than guessing.

## Building

Needs [Rust](https://rustup.rs) 1.85 or newer and a C compiler (SQLite is compiled
in).

```sh
cd rust
cargo build --release          # programs land in rust/target/release
cargo install --path .         # or install rvfind and rvcache into ~/.cargo/bin
cargo build --release --no-default-features   # link the system SQLite instead
```

## Development

```sh
cd rust && cargo test                                  # Rust tests
python3 tests/parity.py --rust-bin rust/target/release # Python and Rust give the same output
python3 tests/make_fixture.py                          # rewrite the test cache
python3 tools/bench.py --config config.ini --skip-export  # time both on your own cache
python3 tools/compare_db.py a.db b.db                  # are two databases the same?
```

The tests use `tests/fixtures/sample.Cache`, a small made-up cache. A change to one
version needs the same change in the other, or `parity.py` fails.

### Releasing

Versions are the release date, year.month.day without leading zeros: `2026.12.10`,
`2027.1.5`. For a second release on the same day, use the next day's date.

1. Set the version in `rust/Cargo.toml` and `python/rvconfig.py` (`VERSION`), and add a
   section to `CHANGELOG.md`.
2. Commit, then tag and push: `git tag v2027.1.5 && git push origin v2027.1.5`.
3. GitHub Actions builds every platform and creates a **draft** release with the
   archives and checksums. Check it, then publish it.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT),
at your option. Not affiliated with RomVault; see [NOTICE](NOTICE).
