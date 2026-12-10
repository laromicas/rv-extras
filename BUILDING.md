# Building rv-extras

How to build `rvfind` and `rvcache` from the source code, run the tests, and make a
release. To just use rv-extras, download a ready-made program instead; see
[INSTALL.md](INSTALL.md).

## What you need

- [Rust](https://rustup.rs) 1.85 or newer, installed with rustup.
- A C compiler, because SQLite is compiled into the programs.
- [Git](https://git-scm.com), to get the source.
- Python 3.10 or newer, only to run the comparison tests and the tools in `tools/`.

### Windows

1. Install the [Build Tools for Visual Studio](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
   with the "Desktop development with C++" workload. If they're missing, the rustup
   installer offers to install Visual Studio for you.
2. Install Rust from [rustup.rs](https://rustup.rs) (`rustup-init.exe`), with the
   default settings.
3. Install Git: `winget install Git.Git`.

### macOS

1. Install Apple's command-line tools, which include the C compiler and Git:
   `xcode-select --install`
2. Install Rust: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`

### Linux and WSL

1. Install a C compiler and Git, for example:
   - Debian, Ubuntu: `sudo apt install build-essential git`
   - Fedora: `sudo dnf install gcc git`
   - Arch: `sudo pacman -S base-devel git`
2. Install Rust: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`

Check that it worked: `cargo --version` should print 1.85 or newer. If it's older,
run `rustup update`.

## Build

```sh
git clone https://github.com/laromicas/rv-extras.git
cd rv-extras/rust
cargo build --release
```

The programs are in `rust/target/release` (`rvfind.exe` and `rvcache.exe` on
Windows). Copy them to a folder of your choice with a `config.ini` next to them, as
described in [INSTALL.md](INSTALL.md#5-configure).

Or install them into Cargo's folder (`~/.cargo/bin`, or `%USERPROFILE%\.cargo\bin`
on Windows), which rustup has already put on your PATH:

```sh
cargo install --locked --path .
```

Programs installed this way look for `config.ini` in `~/.cargo/bin`. To keep your
settings elsewhere, pass `--config` each time, or copy the programs into your
rv-extras folder instead.

### Options

- **System SQLite**: `cargo build --release --no-default-features` links the SQLite
  library already on your system instead of compiling it in. It needs SQLite 3.34 or
  newer and its development files (`libsqlite3-dev` on Debian and Ubuntu). It builds
  faster but the program then depends on that library.
- **Static Linux program**, like the released ones, which runs on any distribution:
  ```sh
  rustup target add x86_64-unknown-linux-musl
  sudo apt install musl-tools        # Debian, Ubuntu
  cargo build --release --target x86_64-unknown-linux-musl
  ```
  The programs are then in `rust/target/x86_64-unknown-linux-musl/release`.
- **Another system**: building for a different system is easiest with
  [cross](https://github.com/cross-rs/cross) (Linux targets, needs Docker), as the
  release workflow does. Windows and macOS programs are best built on those systems,
  or by GitHub Actions (see [Releasing](#releasing)).

## Tests

Run these from the top folder of the repository:

```sh
cd rust && cargo test && cd ..                         # Rust tests
cd rust && cargo build --release && cd ..
python3 tests/parity.py --rust-bin rust/target/release # Python and Rust give the same output
```

The tests use `tests/fixtures/sample.Cache`, a small made-up cache written by
`tests/make_fixture.py`. Run that script again after changing it to rewrite the cache.

`parity.py` runs every command with both versions and requires byte-for-byte the same
output, so a change to one version needs the same change in the other.

Also run the formatting and lint checks that the release workflow runs:

```sh
cd rust
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

### Run the tests before every push

`.githooks/pre-push` runs all of the above (formatting, clippy, the Rust tests, a
release build and `parity.py`) before each `git push`, and stops the push if anything
fails. It takes under a minute once the first build is done. Turn it on once per clone:

```sh
git config core.hooksPath .githooks
```

To push without it, for example a change to the docs only: `git push --no-verify`.

### Tools for your own cache

```sh
python3 tools/bench.py --config config.ini --skip-export  # time both versions on your cache
python3 tools/compare_db.py a.db b.db                     # are two databases the same?
```

## Releasing

Releases are built by GitHub Actions
([`.github/workflows/release.yml`](.github/workflows/release.yml)), so no Windows or
Mac computer is needed. Pushing a version tag starts it. Nothing runs on ordinary
pushes; the [pre-push hook](#run-the-tests-before-every-push) runs the tests on your
machine instead.

Versions are the release date, year.month.day without leading zeros: `2026.12.10`,
`2027.1.5`. For a second release on the same day, use the next day's date.

1. Set the version in `rust/Cargo.toml` (`version`) and `python/rvconfig.py`
   (`VERSION`), and move the notes under `[Unreleased]` in `CHANGELOG.md` into a new
   section for that version. Build once so `Cargo.lock` picks up the new version.
2. Commit and push. The pre-push hook runs the tests first.
3. Tag and push the tag:
   ```sh
   git tag v2027.1.5
   git push origin v2027.1.5
   ```
4. The workflow checks that the tag matches both version numbers, then runs every
   test: formatting, clippy, the Rust tests and `parity.py` on Windows, Linux and
   macOS, the Python scripts on Python 3.10 to 3.14, and a build check with Rust 1.85.
   Only if all of them pass does it build the programs for every system and attach
   them to a **draft** release with `.sha256` checksum files, plus a zip of the Python
   scripts. That version's section of `CHANGELOG.md` becomes the release notes.
5. Open the draft on the Releases page, check it, and choose **Publish release**.

If a check or test fails, nothing is released. If a build fails after the draft was
created, delete the draft on the Releases page. Either way, delete the tag
(`git push --delete origin v2027.1.5 && git tag -d v2027.1.5`), fix the problem, and
tag again.
