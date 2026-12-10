#!/usr/bin/env python3
"""Write a small, made-up RomVault cache (format version 3) for the tests.

    python3 tests/make_fixture.py            # writes tests/fixtures/sample.Cache

The entries are invented, but cover what the readers handle: folders, zip and 7z
archives, a ToSort folder, DATs (with homepage, URL or only an author), game ids
and serial lists, MIA flags (old and new style), headered files with a second hash
set, dump status, corrupt files, empty files, duplicates, non-ASCII names, and
names that need quoting in CSV. The layout is the one rvcache.py reads
(RomVaultCore/RvDB in RomVault's source).
"""
import hashlib
import struct
import zlib
from pathlib import Path

OUT = Path(__file__).resolve().parent / "fixtures" / "sample.Cache"

DIR, ZIP, SEVENZIP, FILE, FILEZIP, FILESEVENZIP = range(1, 7)
COLLECT, MERGED, NODUMP, NOTINDAT, TOSORT, OLD_MIA = range(6)
NOT_GOT, GOT, CORRUPT = 0, 1, 2
(F_SIZE, F_CRC, F_SHA1, F_MD5, F_HEADERTYPE, F_ALTSIZE, F_ALTCRC, F_ALTSHA1, F_ALTMD5, F_MERGE,
 F_STATUS, F_ZIPINDEX, F_ZIPHEADER, F_CHD, F_TREE, F_GAME, F_DAT, F_DIRDAT, F_CHILDREN, F_TOSORT,
 F_MIA) = (1 << n for n in range(21))
GAME_ID, GAME_SERIAL, GAME_DESCRIPTION = 11, 25, 1
END_MARKER = 0x15A600DDA7


def string(text):
    """A .NET BinaryWriter string: 7-bit encoded length, then UTF-8."""
    data = text.encode("utf-8")
    n, out = len(data), bytearray()
    while n >= 0x80:
        out.append(n & 0x7F | 0x80)
        n >>= 7
    out.append(n)
    return bytes(out) + data


def blob(data):
    return bytes([len(data)]) + data


def dat(name=None, homepage=None, url=None, author=None, version=None, description=None):
    fields = [(1, name), (6, version), (8, author), (10, homepage), (11, url), (2, description)]
    fields = [(k, v) for k, v in fields if v is not None]
    return (struct.pack("<QB", 0x08DC_0000_0000_0000, 0) + bytes([len(fields)])
            + b"".join(bytes([k]) + string(v) for k, v in fields))


def hashes(content):
    return (struct.pack(">I", zlib.crc32(content)), hashlib.sha1(content).digest(),
            hashlib.md5(content).digest())


def record(ftype, name, *, dat_index=None, dat_status=COLLECT, got=GOT, game=None, dats=None,
           children=None, content=None, size=None, md5=True, header=None, merge=None,
           dump_status=None, mia=None, disk_name="", root=False):
    """One RvFile record. content= gives size and hashes; header= adds the alt hash set."""
    flags = 0
    head, tail = bytearray(), bytearray()
    if dat_index is not None:
        flags |= F_DAT
    if game:
        flags |= F_GAME
    if dats:
        flags |= F_DIRDAT
    if children is not None:
        flags |= F_CHILDREN | F_TREE
    head += string(name) + string(disk_name) + struct.pack("<Q", 0x08DC_1234_5678_9ABC)
    if dat_index is not None:
        head += struct.pack("<i", dat_index)
    head += bytes([dat_status, got])
    if ftype in (ZIP, SEVENZIP):
        head += bytes([0, 0])
    if children is not None:
        head += bytes([1, 0])
    if game:
        head += bytes([len(game)]) + b"".join(bytes([k]) + string(v) for k, v in game)
    if dats:
        head += struct.pack("<i", len(dats)) + b"".join(dats)
    if children is not None:
        head += struct.pack("<i", len(children)) + b"".join(children)

    if content is not None or size is not None:
        flags |= F_SIZE
        tail += struct.pack("<Q", len(content) if content is not None else size)
    if content is not None:
        crc, sha1, md5_ = hashes(content)
        flags |= F_CRC | F_SHA1
        tail += blob(crc) + blob(sha1)
        if md5:
            flags |= F_MD5
            tail += blob(md5_)
    if header is not None:
        body = content[header:]
        crc, sha1, md5_ = hashes(body)
        flags |= F_HEADERTYPE | F_ALTSIZE | F_ALTCRC | F_ALTSHA1 | F_ALTMD5
        tail += bytes([1]) + struct.pack("<Q", len(body)) + blob(crc) + blob(sha1) + blob(md5_)
    if merge is not None:
        flags |= F_MERGE
        tail += string(merge)
    if dump_status is not None:
        flags |= F_STATUS
        tail += string(dump_status)
    if ftype in (FILEZIP, FILESEVENZIP):
        flags |= F_ZIPINDEX | F_ZIPHEADER
        tail += struct.pack("<iQ", 0, 30)
    if mia is not None:
        flags |= F_MIA
        tail += bytes([mia])
    tail += struct.pack("<I", 0)  # file status
    prefix = b"" if root else bytes([ftype])
    return prefix + struct.pack("<I", flags) + bytes(head) + bytes(tail)


def rom(seed, size=64):
    """Deterministic made-up file contents."""
    out = b""
    while len(out) < size:
        out += hashlib.sha256(f"{seed}:{len(out)}".encode()).digest()
    return out[:size]


def build():
    zelda = b"NES\x1a" + bytes(12) + rom("zelda", 256)
    metroid = b"NES\x1a" + bytes(12) + rom("metroid", 192)
    game_a = rom("game a", 512)
    shared = rom("shared", 80)

    nes = record(DIR, "Nintendo - NES", dats=[
        dat("Nintendo - NES (Headered)", homepage="No-Intro", version="20261201-000000"),
    ], children=[
        record(ZIP, "Zelda (USA).zip", dat_index=0, game=[(GAME_ID, "0001"), (GAME_DESCRIPTION, "Zelda")],
               children=[record(FILEZIP, "Zelda (USA).nes", dat_index=0, content=zelda, header=16)]),
        record(ZIP, "Metroid (Europe).zip", dat_index=0, game=[(GAME_ID, "0002")], got=NOT_GOT, children=[
            record(FILEZIP, "Metroid (Europe).nes", dat_index=0, got=NOT_GOT, content=metroid, header=16,
                   mia=4),
            record(FILEZIP, "Metroid (Europe) (Manual).pdf", dat_index=0, got=NOT_GOT, content=rom("m", 40),
                   md5=False),
        ]),
        record(ZIP, "Zelda II (USA) (Proto).zip", dat_index=0, children=[
            record(FILEZIP, "Zelda II (USA) (Proto).nes", dat_index=0, dat_status=OLD_MIA, got=NOT_GOT,
                   content=rom("zelda2", 128)),
            record(FILEZIP, "Zelda II (USA) (Proto) [b].nes", dat_index=0, dat_status=NODUMP, got=NOT_GOT,
                   size=131088),
        ]),
        record(FILE, "Zelda Tech Demo (USA).nes", dat_index=0, game=[(GAME_SERIAL, "NES-ZL-USA")],
               content=rom("demo", 96)),
    ])

    ps2 = record(DIR, "Sony - PlayStation 2", dats=[
        dat("Sony - PlayStation 2", homepage="http://redump.info/", version="2026-12-01 01-02-03"),
        dat("Sony - PlayStation 2 - Extras", author="Someone", version="1"),
    ], children=[
        record(DIR, "Game A (Japan)", dat_index=0, game=[(GAME_ID, "12345"), (GAME_SERIAL, "SLPM 80238, SLPM 80239")],
               children=[record(FILE, "Game A (Japan).chd", dat_index=0, content=game_a)]),
        record(DIR, "Game B (Japan)", dat_index=0, game=[(GAME_ID, "222"), (GAME_SERIAL, "SLPM-65000")],
               got=NOT_GOT, children=[
                   record(FILE, "Game B (Japan).chd", dat_index=0, got=NOT_GOT, content=rom("game b", 700),
                          dump_status="baddump", mia=8),
               ]),
        record(DIR, "Game C (USA)", dat_index=1, game=[(GAME_SERIAL, "SLUS-20001")], children=[
            record(FILE, "Game C (USA).chd", dat_index=1, got=CORRUPT, content=rom("game c", 300)),
            record(FILE, "Game C (USA) (Shared).bin", dat_index=1, content=shared, merge="shared.bin"),
        ]),
        record(SEVENZIP, "Pokémon Ü (Japan).7z", dat_index=0, children=[
            record(FILESEVENZIP, "Pokémon Ü (Japan).iso", dat_index=0, content=rom("poke", 150)),
        ]),
    ])

    romvault = record(DIR, "RomVault", children=[nes, ps2])

    tosort = record(DIR, "ToSort", children=[
        record(ZIP, "dupes.zip", children=[
            record(FILEZIP, "zelda copy.nes", dat_status=NOTINDAT, content=zelda),
            record(FILEZIP, "empty.txt", dat_status=NOTINDAT, content=b""),
        ]),
        record(DIR, "partial", children=[
            record(FILE, "Game A copy.chd", dat_status=NOTINDAT, content=game_a),
            record(FILE, "unique zq file.bin", dat_status=NOTINDAT, content=rom("unique", 33)),
            record(FILE, 'Name, with "quotes".bin', dat_status=NOTINDAT, content=shared),
        ]),
        record(FILE, "Zelda (USA) [loose].nes", dat_status=NOTINDAT, content=zelda, disk_name="ZELDA.NES"),
    ])

    root = record(DIR, "", children=[romvault, tosort], root=True)
    return struct.pack("<i", 3) + root + struct.pack("<Q", END_MARKER)


def main():
    OUT.parent.mkdir(parents=True, exist_ok=True)
    data = build()
    OUT.write_bytes(data)
    print(f"Wrote {OUT} ({len(data):,} bytes)")


if __name__ == "__main__":
    main()
