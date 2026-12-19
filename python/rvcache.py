#!/usr/bin/env python3
"""Read-only reader for the RomVault cache file (format version 3).

    python3 rvcache.py                                        # summary of the cache in config.ini
    python3 rvcache.py RomVault3_3.Cache                      # summary of another cache
    python3 rvcache.py RomVault3_3.Cache --csv all.csv        # export files
    python3 rvcache.py RomVault3_3.Cache --csv m.csv --missing --under "RomVault\\MAME"

The whole cache is loaded into memory, so you need free RAM equal to its size.
Layout taken from RomVaultCore/RvDB (DB.cs, rvFile.cs, RvDat.cs, RvGame.cs).
"""
import argparse
import collections
import csv
import gc
import struct
import sys

import rvconfig

VERSION = 3
END_MARKER = 0x15A600DDA7

# FileType
DIR, ZIP, SEVENZIP, FILE, FILEZIP, FILESEVENZIP = range(1, 7)
TYPE_NAMES = {FILE: "File", FILEZIP: "FileZip", FILESEVENZIP: "File7z"}

DAT_STATUS = ["InDatCollect", "InDatMerged", "InDatNoDump", "NotInDat", "InToSort", "InDatMIA"]
GOT_STATUS = ["NotGot", "Got", "Corrupt", "FileLocked"]
IN_DAT_COLLECT, IN_TOSORT, OLD_MIA = 0, 4, 5
NOT_GOT = 0
# MIAStatus flags: 1 New, 2 Seen, 4 MIA, 8 MIAFromDat, 16 MIAUser
MIA_FROM_DAT = 8
MIA_MASK = 15  # what RomVault itself counts as MIA (RvFile.IsMIA), so not MIAUser
# RvDat.DatData keys
DAT_NAME, DAT_VERSION, DAT_AUTHOR, DAT_HOMEPAGE, DAT_URL = 1, 6, 8, 10, 11
# RvGame.GameData keys
GAME_ID = 11  # the id="..." attribute of a game in the DAT
GAME_SERIAL = 25

# "site" is where the DAT says it comes from (homepage, else URL, else author)
Dat = collections.namedtuple("Dat", "name site version")

# RvFile.FileFlags
F_SIZE, F_CRC, F_SHA1, F_MD5, F_HEADERTYPE = (1 << n for n in range(0, 5))
F_ALTSIZE, F_ALTCRC, F_ALTSHA1, F_ALTMD5 = (1 << n for n in range(5, 9))
F_MERGE, F_STATUS, F_ZIPINDEX, F_ZIPHEADER, F_CHD = (1 << n for n in range(9, 14))
F_TREE, F_GAME, F_DAT, F_DIRDAT, F_CHILDREN, F_TOSORT, F_MIA = (1 << n for n in range(14, 21))
F_KNOWN = (1 << 21) - 1

u32 = struct.Struct("<I").unpack_from
i32 = struct.Struct("<i").unpack_from
u64 = struct.Struct("<Q").unpack_from


class CacheReader:
    def __init__(self, data, writer=None, missing_only=False, under=""):
        self.d = data
        self.pos = 0
        self.writer = writer
        self.missing_only = missing_only
        self.under = under.strip("\\").lower()
        self.counts = collections.Counter()  # (dat status, got status) -> files
        self.sizes = collections.Counter()   # (dat status, got status) -> bytes
        self.dirs = self.archives = self.dats = self.exported = 0
        self.mia = self.mia_got = 0

    def string_span(self):
        """Skip a BinaryWriter string and return where its bytes are."""
        d, p = self.d, self.pos
        length = d[p]
        p += 1
        if length & 0x80:  # 7-bit encoded length
            length &= 0x7F
            shift = 7
            while True:
                b = d[p]
                p += 1
                length |= (b & 0x7F) << shift
                if b < 0x80:
                    break
                shift += 7
        self.pos = p + length
        return p, self.pos

    def text(self, span):
        return self.d[span[0]:span[1]].decode("utf-8", "replace")

    def byte_array(self):
        p = self.pos + 1
        self.pos = p + self.d[p - 1]
        return p, self.pos

    def dat(self):
        """Read one RvDat and return its name, site and version."""
        self.pos += 9  # timestamp (8), flags (1)
        count = self.d[self.pos]
        self.pos += 1
        values = {}
        for _ in range(count):
            key = self.d[self.pos]
            self.pos += 1
            span = self.string_span()
            if key in (DAT_NAME, DAT_VERSION, DAT_AUTHOR, DAT_HOMEPAGE, DAT_URL):
                values[key] = self.text(span)
        self.dats += 1
        site = values.get(DAT_HOMEPAGE) or values.get(DAT_URL) or values.get(DAT_AUTHOR, "")
        return Dat(values.get(DAT_NAME, ""), site, values.get(DAT_VERSION, ""))

    # Hooks: a subclass can override these to do something else with the entries.
    # "ctx" is whatever enter_dir returns; here it is the folder path prefix.
    # "game" maps GAME_ID / GAME_SERIAL to where that text is, for the keys present.
    def enter_dir(self, ctx, name, ftype, dat, game, root):
        if not self.writer or root:
            return ctx
        return ctx + self.text(name) + "\\"

    def leave_dir(self, ctx):
        pass

    def file(self, ctx, name, ftype, size, hashes, alt, key, dat, game, mia, dump_status):
        if self.writer:
            self.export(ctx, name, ftype, size, hashes, key, dat.name if dat else "", mia)

    def record(self, ctx, dats, in_tosort, root=False):
        d = self.d
        if root:
            ftype = DIR
        else:
            ftype = d[self.pos]
            self.pos += 1
        if not DIR <= ftype <= FILESEVENZIP:
            raise ValueError(f"unexpected file type {ftype} at offset {self.pos - 1}")

        flags = u32(d, self.pos)[0]
        self.pos += 4
        if flags & ~F_KNOWN:
            raise ValueError(f"unknown flags {flags:#x} at offset {self.pos - 4}")

        name = self.string_span()
        self.string_span()  # on-disk file name, if the case differs
        self.pos += 8       # modification timestamp

        dat = None
        if flags & F_DAT:
            index = i32(d, self.pos)[0]
            self.pos += 4
            if index >= 0:
                dat = dats[index]

        dat_status, got_status = d[self.pos], d[self.pos + 1]
        self.pos += 2
        mia = MIA_FROM_DAT if dat_status == OLD_MIA else 0  # how old caches marked MIA
        if in_tosort:
            dat_status = IN_TOSORT
        elif dat_status == OLD_MIA:
            dat_status = IN_DAT_COLLECT

        if ftype in (ZIP, SEVENZIP):
            self.pos += 2   # zip structure: from DAT, as found
        if flags & F_TREE:
            self.pos += 2   # expanded, checked
        game = {}
        if flags & F_GAME:
            count = d[self.pos]
            self.pos += 1
            for _ in range(count):
                key = d[self.pos]
                self.pos += 1
                span = self.string_span()
                if key in (GAME_ID, GAME_SERIAL):
                    game[key] = span

        own_dats = []
        if flags & F_DIRDAT:
            count = i32(d, self.pos)[0]
            self.pos += 4
            own_dats = [self.dat() for _ in range(count)]

        if ftype <= SEVENZIP:
            if ftype == DIR:
                self.dirs += 1
            else:
                self.archives += 1
            child_ctx = self.enter_dir(ctx, name, ftype, dat, game, root)
            if flags & F_CHILDREN:
                count = i32(d, self.pos)[0]
                self.pos += 4
                child_dats = own_dats or dats
                for i in range(count):
                    # every root folder after the first is a ToSort folder
                    tosort = i > 0 if root else dat_status == IN_TOSORT
                    self.record(child_ctx, child_dats, tosort)
            self.leave_dir(child_ctx)

        # fields written after the children
        size = None
        crc = sha1 = md5 = None
        if flags & F_SIZE:
            size = u64(d, self.pos)[0]
            self.pos += 8
        if flags & F_CRC:
            crc = self.byte_array()
        if flags & F_SHA1:
            sha1 = self.byte_array()
        if flags & F_MD5:
            md5 = self.byte_array()
        if flags & F_HEADERTYPE:
            self.pos += 1
        alt_crc = alt_sha1 = alt_md5 = None
        if flags & F_ALTSIZE:
            self.pos += 8
        if flags & F_ALTCRC:
            alt_crc = self.byte_array()
        if flags & F_ALTSHA1:
            alt_sha1 = self.byte_array()
        if flags & F_ALTMD5:
            alt_md5 = self.byte_array()
        if flags & F_MERGE:
            self.string_span()
        dump_status = self.string_span() if flags & F_STATUS else None
        if flags & F_ZIPINDEX:
            self.pos += 4
        if flags & F_ZIPHEADER:
            self.pos += 8
        if flags & F_CHD:
            self.pos += 4
        if flags & F_TOSORT:
            self.pos += 1
        if flags & F_MIA:
            mia = d[self.pos]
            self.pos += 1
        self.pos += 4  # file status

        if ftype >= FILE:
            key = (dat_status, got_status)
            self.counts[key] += 1
            self.sizes[key] += size or 0
            if mia & MIA_MASK:
                self.mia += 1
                self.mia_got += got_status == 1
            self.file(ctx, name, ftype, size, (crc, sha1, md5), (alt_crc, alt_sha1, alt_md5), key, dat,
                      game, mia, dump_status)

    def export(self, path, name, ftype, size, spans, key, dat_name, mia):
        dat_status, got_status = key
        if self.missing_only and (dat_status, got_status) != (IN_DAT_COLLECT, NOT_GOT):
            return
        full = path + self.text(name)
        if self.under and not (full.lower() + "\\").startswith(self.under + "\\"):
            return
        hashes = ["" if s is None else self.d[s[0]:s[1]].hex() for s in spans]
        self.writer.writerow([full, TYPE_NAMES[ftype], "" if size is None else size, *hashes,
                              DAT_STATUS[dat_status], GOT_STATUS[got_status], dat_name,
                              "yes" if mia & MIA_MASK else ""])
        self.exported += 1

    def read(self):
        version = i32(self.d, 0)[0]
        if version != VERSION:
            raise ValueError(f"cache version is {version}, this reader handles {VERSION}")
        self.pos = 4
        self.record("", [], False, root=True)
        if self.pos != len(self.d) - 8 or u64(self.d, self.pos)[0] != END_MARKER:
            raise ValueError(f"end marker not found where expected (offset {self.pos} of {len(self.d)})")


def main():
    ap = argparse.ArgumentParser(description="Read a RomVault cache file (read-only).")
    ap.add_argument("cache", nargs="?", help="cache file (default: the one in config.ini)")
    ap.add_argument("--config", help="settings file (default: config.ini next to this script)")
    ap.add_argument("--csv", metavar="OUT", help="export file entries to this CSV")
    ap.add_argument("--missing", action="store_true", help="export only missing files")
    ap.add_argument("-V", "--version", action="version", version=f"rvcache {rvconfig.VERSION}")
    ap.add_argument("--under", default="", metavar="PATH", help=r'export only below this folder, e.g. "RomVault\MAME"')
    args = ap.parse_args()
    args.cache = args.cache or rvconfig.load(args.config).cache
    if (args.missing or args.under) and not args.csv:
        ap.error("--missing and --under need --csv")

    # Read everything at once so the file is closed again as soon as possible.
    try:
        with open(args.cache, "rb") as f:
            data = f.read()
    except OSError as e:
        sys.exit(f"Cannot read {args.cache}: {e.strerror}")

    out = open(args.csv, "w", newline="", encoding="utf-8") if args.csv else None
    writer = None
    if out:
        writer = csv.writer(out)
        writer.writerow(["path", "type", "size", "crc", "sha1", "md5", "dat_status", "got_status", "dat", "mia"])

    gc.disable()
    reader = CacheReader(data, writer, args.missing, args.under)
    try:
        reader.read()
    except (ValueError, IndexError, struct.error) as e:
        sys.exit(f"Could not parse cache: {e} (reader at offset {reader.pos}). Any CSV output is incomplete.")
    finally:
        if out:
            out.close()

    print(f"Parsed OK: {len(data):,} bytes, end marker verified")
    print(f"Folders: {reader.dirs:,}   Archives: {reader.archives:,}   "
          f"DATs: {reader.dats:,}   File entries: {sum(reader.counts.values()):,}")
    print(f"MIA entries: {reader.mia:,} (you have {reader.mia_got:,} of them)")
    print(f"\n{'DAT status':<14}{'Got status':<12}{'Files':>14}{'Size (GiB)':>16}")
    for key in sorted(reader.counts):
        print(f"{DAT_STATUS[key[0]]:<14}{GOT_STATUS[key[1]]:<12}"
              f"{reader.counts[key]:>14,}{reader.sizes[key] / 2**30:>16,.1f}")
    if out:
        print(f"\nExported {reader.exported:,} rows to {args.csv}")


if __name__ == "__main__":
    main()
