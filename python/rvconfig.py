"""Paths used by rvfind.py and rvcache.py, read from config.ini."""
import configparser
import os
import re
import sys
from dataclasses import dataclass
from pathlib import Path

VERSION = "2026.12.19"  # keep in step with rust/Cargo.toml
HERE = Path(__file__).resolve().parent
DEFAULT_FILE = HERE / "config.ini"
DEFAULT_CACHE = "RomVault3_3.Cache"  # looked for in the current folder when config.ini does not set it
DEFAULTS = {
    "cache": None,
    "database": "rvcache.db",
}


@dataclass
class Settings:
    cache: Path
    database: Path
    source: str  # the config file that was read, or a note that there is none


def to_path(value, base):
    """Turn a config value into a path. Relative paths start at the config file's folder."""
    value = value.strip().strip("\"'")
    windows = re.match(r"([A-Za-z]):[\\/](.*)", value)
    if windows and os.name != "nt":  # D:\ROMVault -> /mnt/d/ROMVault under WSL
        value = f"/mnt/{windows[1].lower()}/" + windows[2].replace("\\", "/")
    path = Path(value).expanduser()
    return path if path.is_absolute() else base / path


def load(filename=None):
    """Read the given config file, or config.ini next to the scripts if there is one."""
    file = Path(filename) if filename else DEFAULT_FILE
    values = dict(DEFAULTS)
    base, source = HERE, "built-in defaults (no config.ini)"
    if file.exists():
        parser = configparser.ConfigParser(interpolation=None)
        try:
            parser.read_string(file.read_text(encoding="utf-8-sig"), str(file))
        except (configparser.Error, OSError, UnicodeError) as e:
            sys.exit(f"Cannot read {file}: {e}")
        if parser.sections() != ["paths"]:
            sys.exit(f"{file} must have one section, [paths].")
        unknown = set(parser["paths"]) - set(DEFAULTS)
        if unknown:
            sys.exit(f"{file}: unknown setting(s) {', '.join(sorted(unknown))}. "
                     f"Known: {', '.join(DEFAULTS)}.")
        values.update({k: v for k, v in parser["paths"].items() if v.strip()})
        base, source = file.resolve().parent, str(file.resolve())
    elif filename:
        sys.exit(f"Config file not found: {file}")
    cache = (to_path(values["cache"], base) if values["cache"]
             else to_path(DEFAULT_CACHE, Path.cwd()))
    return Settings(cache, to_path(values["database"], base), source)
