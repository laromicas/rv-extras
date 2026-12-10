# rvcache.db layout (schema version 6)

Created by `rvfind update` (or `rvfind.py update`; both write the same database). A database made with schema 3 or 4 can still be
searched, but lacks the newer columns until the next update: `mia` (added in 4),
`serial`, `dump_status` and `dats.version` (added in 5), and the `extras` and
`dupdirs` tables (added in 6).

The first diagram is what the database stores. The second is what the cache
also holds but the database **does not store**.

## Stored

The relationships are how the queries join the tables; SQLite does not declare
or enforce them.

```mermaid
erDiagram
    names |o--o{ dirs : "name_id"
    names ||--o{ files : "name_id"
    names ||--|| names_fts : "rowid = id"
    dirs ||--o{ files : "dir_id"
    dats |o--o{ dirs : "dat_id"
    dats |o--o{ files : "dat_id"
    files ||--o| extras : "file_id"
    files |o--o{ extras : "keeper_id"
    dirs ||--o| dupdirs : "dir_id"

    names {
        INTEGER id PK
        TEXT name "each distinct file or folder name once"
    }

    names_fts {
        TEXT name "FTS5 trigram index over names.name"
    }

    dirs {
        INTEGER id PK "row number, changes on update; 0 is the root"
        INTEGER name_id FK "null for the root"
        TEXT path "full path, including this folder or archive"
        INTEGER type "1 folder, 2 zip, 3 7z"
        INTEGER dat_id FK "null if not from a DAT"
        INTEGER have "direct files you have"
        INTEGER missing "direct files missing"
        TEXT game_id "id of the game in the DAT"
        INTEGER mia "direct files flagged MIA"
        TEXT serial "serial of the game; may list several"
    }

    files {
        INTEGER id PK "row number, changes on update"
        INTEGER dir_id FK "containing folder or archive"
        INTEGER name_id FK
        INTEGER size "bytes"
        INTEGER dat_status "0 InDatCollect, 1 InDatMerged, 2 InDatNoDump, 3 NotInDat, 4 InToSort"
        INTEGER got_status "0 NotGot, 1 Got, 2 Corrupt, 3 FileLocked"
        INTEGER dat_id FK "null if not from a DAT"
        BLOB crc "indexed"
        BLOB sha1 "indexed"
        BLOB md5 "indexed"
        BLOB alt_crc "indexed; second hash set of headered files"
        BLOB alt_sha1 "indexed"
        BLOB alt_md5 "indexed"
        TEXT game_id "only if the file has its own; else use dirs.game_id"
        INTEGER mia "flags: 1 New, 2 Seen, 4 MIA, 8 FromDat, 16 User"
        TEXT serial "only if the file has its own; else use dirs.serial"
        TEXT dump_status "from the DAT, for example baddump"
    }

    extras {
        INTEGER file_id PK "a file you have in ToSort or in no DAT"
        INTEGER dir_id FK "its folder or archive"
        INTEGER size
        TEXT sha1
        INTEGER keeper_id FK "same sha1 and size, held in a DAT set; null if none"
    }

    dupdirs {
        INTEGER dir_id PK "only folders and archives with at least one duplicate"
        INTEGER files "files outside the DAT sets (empty ones included)"
        INTEGER dup_files "of those, duplicates or empty"
        INTEGER bytes
        INTEGER dup_bytes "size of the duplicates"
    }

    dats {
        INTEGER id PK
        TEXT name
        TEXT site "DAT homepage, URL or author"
        TEXT version "DAT version"
    }

    meta {
        TEXT key PK "schema, cache, cache_size, cache_mtime, updated, took"
        TEXT value
    }
```

### Indexes

| Index | Column |
|---|---|
| `files_name` | `files.name_id` |
| `dirs_name` | `dirs.name_id` |
| `files_crc`, `files_sha1`, `files_md5` | the matching hash column |
| `files_alt_crc`, `files_alt_sha1`, `files_alt_md5` | the matching alternate hash column |
| `dirs_serial`, `files_serial` | `serial`, only rows that have one |

### Derived values

- **path of a file:** `dirs.path` + `\` + `names.name`
- **status** (`HAVE`, `MISSING`, `TOSORT`, ...): from `dat_status` and `got_status`
- **url:** `https://redump.info/disc/<game_id>`, when `dats.site` contains `redump.info`
- **MIA yes/no:** any of the flags 1, 2, 4 or 8 (the same test RomVault uses)

## Not stored

Fields found in one large example cache (21.8 million files), with how many
records fill them. Game fields would belong to `dirs`.

```mermaid
erDiagram
    files ||..o| files_not_stored : "same record"
    dirs ||..o| dirs_not_stored : "same record"
    dirs ||..o| game_not_stored : "game info"
    dats ||..o| dats_not_stored : "same DAT"

    files_not_stored {
        INTEGER header_type "437,398"
        TEXT merge "61,095"
        INTEGER alt_size "32,632"
        INTEGER chd_version "15,042"
        INTEGER mtime "7,781,129"
        INTEGER file_status "21,765,093"
        INTEGER zip_index "17,011,243"
        INTEGER zip_header_pos "16,353,718"
    }

    dirs_not_stored {
        INTEGER size "171,620 archives"
        INTEGER mtime "582,891 archives, 40,091 folders"
        INTEGER zip_struct "1,395,579 archives"
        INTEGER file_status "304,698 archives, 829 folders"
        INTEGER zip_index "150,789 archives, 38,897 folders"
        INTEGER dat_status "every record"
        INTEGER got_status "every record"
        INTEGER tosort_type "3 folders"
    }

    game_not_stored {
        TEXT description "1,267,169"
        TEXT game_id_field "309,994"
        TEXT category "226,011"
        TEXT year "142,948"
        TEXT version "52,467"
        TEXT manufacturer "44,893"
        TEXT clone_of "43,307"
        TEXT clone_of_id "40,816"
        TEXT source_file "34,588"
        TEXT rom_of "12,520"
        TEXT is_bios "149"
        TEXT sample_of "33"
    }

    dats_not_stored {
        TEXT file_path "2,180"
        TEXT sub_dir_type "2,180"
        INTEGER timestamp "every DAT"
        INTEGER flags "every DAT"
        TEXT author "2,031"
        TEXT description "1,866"
        TEXT date "1,507"
        TEXT url "1,153"
        TEXT homepage "965"
        TEXT dat_header_id "597"
        TEXT category "494"
        TEXT email "75"
        TEXT compression "50"
        TEXT root_dir "1"
    }
```

### File records (21,765,942)

| Field | Filled | Meaning | Example |
|---|---:|---|---|
| `header_type` | 437,398 | kind of file header (NES, SNES, ...) | `8` (NES) |
| `merge` | 61,095 | merge name from the DAT | `(No-Merge) 41_09.12b` |
| `alt_size` | 32,632 | second size of headered files | `40960` |
| `chd_version` | 15,042 | CHD format version | `4` |
| `mtime` | 7,781,129 | modification timestamp (format varies) | |
| `file_status` | 21,765,093 | flags: where each hash came from, what was verified | |
| `zip_index`, `zip_header_pos` | 17,011,243 / 16,353,718 | position inside the archive | |

### Folder and archive records (44,847 folders, 1,395,579 archives)

| Field | Filled | Meaning |
|---|---:|---|
| `size` | 171,620 archives | size recorded for the archive itself (no archive hashes found) |
| `mtime` | 582,891 archives, 40,091 folders | modification timestamp |
| `zip_struct` | all archives | compression layout wanted by the DAT and found on disk |
| `dat_status`, `got_status` | all | status of the folder or archive itself |
| `file_status`, `zip_index`, `tosort_type` | see diagram | internal flags and positions |

### Game info (1,348,081 records have some)

`id` is already stored, as `game_id` (1,017,039), and `serial` (93,793).

| Field | Filled | Example |
|---|---:|---|
| `description` | 1,267,169 | `Dirty Pigskin Football` (`¤` seen where it matches the name) |
| `GameId` (a different field from `id`) | 309,994 | `age_of_wonders` |
| `category` | 226,011 | `Games` |
| `year` | 142,948 | `2006` |
| `version` | 52,467 | `RE3` |
| `manufacturer` | 44,893 | `Sammy` |
| `clone_of` | 43,307 | `astorm` |
| `clone_of_id` | 40,816 | `0001` |
| `source_file` | 34,588 | `hbmame/drivers/neogeocd.cpp` |
| `rom_of` | 12,520 | `neogeo` |
| `is_bios` | 149 | `yes` |
| `sample_of` | 33 | `tr606drumkit` |

Defined by RomVault but empty in this cache: board, publisher, developer,
genre, sub-genre, ratings, score, players, enabled, CRC, related-to, source,
EmuArc.

### DAT info (2,180 DATs)

`name` and `version` (1,689) are stored, and one of homepage, URL or author is
kept as `site`.

| Field | Filled | Meaning |
|---|---:|---|
| `file_path` | 2,180 | where the DAT file is under DatRoot |
| `sub_dir_type` | 2,180 | RomVault sub-folder setting |
| `timestamp`, `flags` | all | DAT file time and RomVault options |
| `author` | 2,031 | |
| `description` | 1,866 | |
| `date` | 1,507 | |
| `url` | 1,153 | |
| `homepage` | 965 | |
| `dat_header_id` | 597 | id in the DAT header |
| `category` | 494 | |
| `email` | 75 | |
| `compression` | 50 | for example `zip` |
| `root_dir` | 1 | |

Empty in this cache: file type, merge type, super DAT, directory setup, header.
