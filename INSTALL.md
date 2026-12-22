# Installing rv-extras

There are two ways to run rv-extras, and they give exactly the same results:

- **Ready-made programs** (recommended): download, unpack, run. Nothing else to install.
- **Python scripts**: for anyone who'd rather not run a downloaded program. Needs
  Python 3.10 or newer.

To build the programs yourself from the source code, see [BUILDING.md](BUILDING.md).

## Ready-made programs

### 1. Download

Open the [Releases](https://github.com/laromicas/rv-extras/releases) page and download
the archive for your system from the latest release:

| System | Archive |
|---|---|
| Windows (most PCs) | `rv-extras-<version>-x86_64-pc-windows-msvc.zip` |
| Linux, WSL | `rv-extras-<version>-x86_64-unknown-linux-musl.tar.gz` (any distribution) |
| Linux on ARM (Raspberry Pi 4/5, ARM servers) | `rv-extras-<version>-aarch64-unknown-linux-musl.tar.gz` |
| macOS, Apple silicon (M1 and newer) | `rv-extras-<version>-aarch64-apple-darwin.tar.gz` |
| macOS, Intel | `rv-extras-<version>-x86_64-apple-darwin.tar.gz` |

Not sure which Mac you have? Apple menu > About This Mac: "Chip: Apple M…" means Apple
silicon, "Processor: … Intel" means Intel.

The Linux programs are fully static, so they run on any distribution, old or new.

### 2. Check the download (optional)

Each archive has a `.sha256` file next to it on the Releases page. Download both into
the same folder, then:

```sh
# Linux
sha256sum -c rv-extras-<version>-<target>.tar.gz.sha256
# macOS
shasum -a 256 -c rv-extras-<version>-<target>.tar.gz.sha256
```

```powershell
# Windows (PowerShell): the two values must match (capital letters aside)
(Get-FileHash rv-extras-<version>-x86_64-pc-windows-msvc.zip).Hash
Get-Content rv-extras-<version>-x86_64-pc-windows-msvc.zip.sha256
```

### 3. Unpack

Unpack the archive into a folder of its own, for example `C:\Tools\rv-extras` or
`~/rv-extras`. It holds `rvfind` and `rvcache` (`.exe` on Windows), the README, the
licenses and `config.example.ini`.

```sh
mkdir ~/rv-extras && tar -xzf rv-extras-<version>-<target>.tar.gz -C ~/rv-extras
```

On Windows, right-click the zip and choose "Extract All…".

### 4. Allow the programs to run

The programs are not signed, so the system may warn about them the first time:

- **Windows**: SmartScreen may say "Windows protected your PC". Choose "More info",
  then "Run anyway". It asks only once.
- **macOS**: downloaded programs are blocked. Run this once in the folder:
  `xattr -d com.apple.quarantine rvfind rvcache`
- **Linux**: nothing to do. If the programs aren't executable, run `chmod +x rvfind rvcache`.

### 5. Configure

Copy `config.example.ini` to `config.ini` in the same folder as the programs and set
where your RomVault cache is:

```ini
[paths]
cache = D:\ROMVault\RomVault3_3.Cache
database = rvcache.db
```

The cache is the `RomVault3_3.Cache` file in the folder where RomVault is installed.
Under WSL you can keep the Windows path; it is read as `/mnt/d/...`. See
[Configuration](README.md#configuration) for every setting.

### 6. Run

Open a terminal in the folder (on Windows: PowerShell or Command Prompt) and build the
database once:

```sh
./rvfind update        # Linux and macOS
.\rvfind update        # Windows
```

Then search; see [Quick start](README.md#quick-start).

### Run from any folder (optional)

`rvfind` reads `config.ini` from the folder the program is in, not from the folder
you're in, so you can add that folder to your PATH and run `rvfind` anywhere:

- **Windows**: Start > "Edit environment variables for your account" > Path > Edit >
  New, and add the folder (for example `C:\Tools\rv-extras`). Open a new terminal.
- **Linux, macOS**: add `export PATH="$HOME/rv-extras:$PATH"` to `~/.bashrc`,
  `~/.zshrc` or your shell's startup file, then open a new terminal.

### Upgrading and removing

To upgrade, download the new release and replace `rvfind` and `rvcache`. Keep your
`config.ini` and database. If a release changes the database layout, the next
`rvfind update` rebuilds it (see [Keeping it up to date](README.md#keeping-it-up-to-date)).

To remove rv-extras, delete its folder, and the database if you keep it elsewhere.
Nothing is written to the registry or to system folders. `rvfind update` uses a
temporary folder (`%LOCALAPPDATA%\rvfind`, `~/Library/Caches/rvfind` or
`~/.cache/rvfind`), which you can delete too.

## Python scripts

### 1. Install Python

You need Python 3.10 or newer. Check with `python3 --version` (on Windows,
`py --version`).

- **Windows**: install from [python.org](https://www.python.org/downloads/) or the
  Microsoft Store, or run `winget install Python.Python.3.13`.
- **macOS**: install from [python.org](https://www.python.org/downloads/), or
  `brew install python`.
- **Linux**: use your distribution's package, for example `sudo apt install python3`.

Nothing else is needed: the scripts use only Python's standard library.

### 2. Download and configure

Download `rv-extras-python-<version>.zip` from the
[Releases](https://github.com/laromicas/rv-extras/releases) page and unpack it. Copy
`config.example.ini` to `config.ini` next to the scripts and set your cache path, as in
[step 5](#5-configure) above.

### 3. Run

Use `python3 rvfind.py` (on Windows `py rvfind.py`) wherever the README says `rvfind`:

```sh
python3 rvfind.py update
python3 rvfind.py name '*zelda*'
python3 rvcache.py
```

The scripts and the programs use the same database, so you can switch between them
at any time.
