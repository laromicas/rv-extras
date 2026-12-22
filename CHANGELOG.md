# Changelog

All notable changes to this project are listed here. Versions are the
release date, year.month.day, without leading zeros (2027.1.5 for 5 January 2027).

## [Unreleased]

## [2026.12.22] - 2026-12-22

- `rvfind dupes --within` finds files whose content is repeated inside the chosen
  subtree itself (pair it with `--under`, e.g. `--under ToSort`), keeping one copy
  of each and listing the rest as duplicates. Unlike the default, it does not need a
  copy in a DAT set, so it catches piles of identical files you have not sorted yet.

## [2026.12.19] - 2026-12-19

- When `config.ini` doesn't set `cache`, the cache is now looked for as
  `RomVault3_3.Cache` in the current folder, instead of at `D:\ROMVault`.
- `rvcache.py` reports a cache it cannot read in one line instead of a Python traceback.
- Checked with RomVault 3.9: its cache format is unchanged, and both tools work as before.

## [2026.12.10] - 2026-12-10

First public release.

- `rvfind`: build a search database from RomVault's cache; search by hash, name and
  serial; find duplicates outside your DAT sets; text, JSON and CSV output.
- `rvcache`: summary of the cache, and CSV export.
- Ready-made programs for Windows, Linux (static, any distribution) and macOS.
- Python versions of both tools in `python/`, giving the same output.
- `--version` (`-V`) shows the version of either tool.
