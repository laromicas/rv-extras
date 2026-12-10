//! Read-only reader for the RomVault cache file (format version 3).
//! A port of rvcache.py's CacheReader; layout from RomVaultCore/RvDB.
use std::borrow::Cow;

pub const VERSION: i32 = 3;
pub const END_MARKER: u64 = 0x0015_A600_DDA7;

// FileType
pub const DIR: u8 = 1;
pub const ZIP: u8 = 2;
pub const SEVENZIP: u8 = 3;
pub const FILE: u8 = 4;
pub const FILEZIP: u8 = 5;
pub const FILESEVENZIP: u8 = 6;

pub const DAT_STATUS: [&str; 6] = [
    "InDatCollect",
    "InDatMerged",
    "InDatNoDump",
    "NotInDat",
    "InToSort",
    "InDatMIA",
];
pub const GOT_STATUS: [&str; 4] = ["NotGot", "Got", "Corrupt", "FileLocked"];
pub const IN_DAT_COLLECT: u8 = 0;
pub const IN_TOSORT: u8 = 4;
pub const OLD_MIA: u8 = 5;
pub const NOT_GOT: u8 = 0;
pub const GOT: u8 = 1;
// MIAStatus flags: 1 New, 2 Seen, 4 MIA, 8 MIAFromDat, 16 MIAUser
pub const MIA_FROM_DAT: u8 = 8;
/// what RomVault itself counts as MIA (RvFile.IsMIA), so not MIAUser
pub const MIA_MASK: u8 = 15;
// RvDat.DatData keys
const DAT_NAME: u8 = 1;
const DAT_VERSION: u8 = 6;
const DAT_AUTHOR: u8 = 8;
const DAT_HOMEPAGE: u8 = 10;
const DAT_URL: u8 = 11;
// RvGame.GameData keys
pub const GAME_ID: u8 = 11;
pub const GAME_SERIAL: u8 = 25;

// RvFile.FileFlags
const F_SIZE: u32 = 1 << 0;
const F_CRC: u32 = 1 << 1;
const F_SHA1: u32 = 1 << 2;
const F_MD5: u32 = 1 << 3;
const F_HEADERTYPE: u32 = 1 << 4;
const F_ALTSIZE: u32 = 1 << 5;
const F_ALTCRC: u32 = 1 << 6;
const F_ALTSHA1: u32 = 1 << 7;
const F_ALTMD5: u32 = 1 << 8;
const F_MERGE: u32 = 1 << 9;
const F_STATUS: u32 = 1 << 10;
const F_ZIPINDEX: u32 = 1 << 11;
const F_ZIPHEADER: u32 = 1 << 12;
const F_CHD: u32 = 1 << 13;
const F_TREE: u32 = 1 << 14;
const F_GAME: u32 = 1 << 15;
const F_DAT: u32 = 1 << 16;
const F_DIRDAT: u32 = 1 << 17;
const F_CHILDREN: u32 = 1 << 18;
const F_TOSORT: u32 = 1 << 19;
const F_MIA: u32 = 1 << 20;
const F_KNOWN: u32 = (1 << 21) - 1;

pub fn type_name(t: u8) -> &'static str {
    match t {
        FILE => "File",
        FILEZIP => "FileZip",
        FILESEVENZIP => "File7z",
        _ => "",
    }
}

pub fn dat_status_name(s: u8) -> &'static str {
    DAT_STATUS.get(s as usize).copied().unwrap_or("?")
}

pub fn got_status_name(s: u8) -> &'static str {
    GOT_STATUS.get(s as usize).copied().unwrap_or("?")
}

/// Where some bytes are in the cache data.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    #[inline]
    pub fn bytes<'d>(&self, d: &'d [u8]) -> &'d [u8] {
        &d[self.start..self.end]
    }
    #[inline]
    pub fn text<'d>(&self, d: &'d [u8]) -> Cow<'d, str> {
        String::from_utf8_lossy(self.bytes(d))
    }
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
    #[inline]
    pub fn len(&self) -> usize {
        self.end - self.start
    }
}

/// A DAT's name, where it says it comes from (homepage, else URL, else author), and version.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Dat {
    pub name: String,
    pub site: String,
    pub version: String,
}

#[derive(Clone, Copy, Default)]
pub struct Game {
    pub id: Option<Span>,
    pub serial: Option<Span>,
}

pub struct DirRec<'r> {
    pub name: Span,
    pub ftype: u8,
    pub dat: Option<&'r Dat>,
    pub game: Game,
    pub root: bool,
}

pub struct FileRec<'r> {
    pub name: Span,
    pub ftype: u8,
    pub size: Option<u64>,
    /// crc, sha1, md5
    pub hashes: [Option<Span>; 3],
    /// alt_crc, alt_sha1, alt_md5
    pub alt: [Option<Span>; 3],
    pub dat_status: u8,
    pub got_status: u8,
    pub dat: Option<&'r Dat>,
    pub game: Game,
    pub mia: u8,
    pub dump_status: Option<Span>,
    /// how far the reader is, for progress reports
    pub pos: usize,
}

/// What to do with the entries. `Ctx` is whatever a folder or archive needs to pass to its children.
pub trait Visitor {
    type Ctx;
    fn enter_dir(&mut self, parent: Option<&Self::Ctx>, d: &DirRec) -> Result<Self::Ctx, String>;
    fn leave_dir(&mut self, ctx: Self::Ctx) -> Result<(), String>;
    fn file(&mut self, ctx: &mut Self::Ctx, f: &FileRec) -> Result<(), String>;
}

pub struct Stats {
    pub dirs: u64,
    pub archives: u64,
    pub dats: u64,
    /// files and bytes per (dat status, got status), indexed by dat_status << 8 | got_status
    pub counts: Vec<u64>,
    pub sizes: Vec<u128>,
    pub mia: u64,
    pub mia_got: u64,
}

impl Default for Stats {
    fn default() -> Self {
        Stats {
            dirs: 0,
            archives: 0,
            dats: 0,
            counts: vec![0; 1 << 16],
            sizes: vec![0; 1 << 16],
            mia: 0,
            mia_got: 0,
        }
    }
}

impl Stats {
    /// (dat status, got status, files, bytes), sorted, for the combinations seen.
    pub fn entries(&self) -> impl Iterator<Item = (u8, u8, u64, u128)> + '_ {
        self.counts
            .iter()
            .enumerate()
            .filter(|(_, &n)| n > 0)
            .map(|(k, &n)| ((k >> 8) as u8, (k & 255) as u8, n, self.sizes[k]))
    }
    pub fn files(&self) -> u64 {
        self.counts.iter().sum()
    }
}

type R<T> = Result<T, String>;

pub struct Reader<'a> {
    d: &'a [u8],
    pub pos: usize,
    pub stats: Stats,
}

impl<'a> Reader<'a> {
    pub fn new(d: &'a [u8]) -> Self {
        Reader {
            d,
            pos: 0,
            stats: Stats::default(),
        }
    }

    fn eof(&self) -> String {
        format!("unexpected end of data at offset {}", self.pos)
    }

    #[inline]
    fn byte(&mut self) -> R<u8> {
        match self.d.get(self.pos) {
            Some(&b) => {
                self.pos += 1;
                Ok(b)
            }
            None => Err(self.eof()),
        }
    }

    #[inline]
    fn skip(&mut self, n: usize) {
        self.pos += n;
    }

    #[inline]
    fn take<const N: usize>(&mut self) -> R<[u8; N]> {
        match self.d.get(self.pos..self.pos.wrapping_add(N)) {
            Some(s) => {
                self.pos += N;
                Ok(s.try_into().unwrap())
            }
            None => Err(self.eof()),
        }
    }

    #[inline]
    fn u32(&mut self) -> R<u32> {
        Ok(u32::from_le_bytes(self.take()?))
    }
    #[inline]
    fn i32(&mut self) -> R<i32> {
        Ok(i32::from_le_bytes(self.take()?))
    }
    #[inline]
    fn u64(&mut self) -> R<u64> {
        Ok(u64::from_le_bytes(self.take()?))
    }

    #[inline]
    fn span(&mut self, len: usize) -> R<Span> {
        let start = self.pos;
        let end = start
            .checked_add(len)
            .filter(|&e| e <= self.d.len())
            .ok_or_else(|| self.eof())?;
        self.pos = end;
        Ok(Span { start, end })
    }

    /// Skip a BinaryWriter string and return where its bytes are.
    #[inline]
    fn string_span(&mut self) -> R<Span> {
        let mut len = self.byte()? as usize;
        if len & 0x80 != 0 {
            // 7-bit encoded length
            len &= 0x7F;
            let mut shift = 7;
            loop {
                let b = self.byte()?;
                len |= ((b & 0x7F) as usize) << shift;
                if b < 0x80 {
                    break;
                }
                shift += 7;
                if shift > 35 {
                    return Err(format!("bad string length at offset {}", self.pos));
                }
            }
        }
        self.span(len)
    }

    #[inline]
    fn byte_array(&mut self) -> R<Span> {
        let len = self.byte()? as usize;
        self.span(len)
    }

    fn text(&self, s: Span) -> String {
        s.text(self.d).into_owned()
    }

    /// Read one RvDat and return its name, site and version.
    fn dat(&mut self) -> R<Dat> {
        self.skip(9); // timestamp (8), flags (1)
        let count = self.byte()?;
        let (mut name, mut version, mut author, mut homepage, mut url) =
            (None, None, None, None, None);
        for _ in 0..count {
            let key = self.byte()?;
            let span = self.string_span()?;
            match key {
                DAT_NAME => name = Some(self.text(span)),
                DAT_VERSION => version = Some(self.text(span)),
                DAT_AUTHOR => author = Some(self.text(span)),
                DAT_HOMEPAGE => homepage = Some(self.text(span)),
                DAT_URL => url = Some(self.text(span)),
                _ => {}
            }
        }
        self.stats.dats += 1;
        let site = homepage
            .filter(|s| !s.is_empty())
            .or(url.filter(|s| !s.is_empty()))
            .unwrap_or_else(|| author.unwrap_or_default());
        Ok(Dat {
            name: name.unwrap_or_default(),
            site,
            version: version.unwrap_or_default(),
        })
    }

    pub fn read<V: Visitor>(&mut self, v: &mut V) -> R<()> {
        self.pos = 0;
        let version = self.i32()?;
        if version != VERSION {
            return Err(format!(
                "cache version is {version}, this reader handles {VERSION}"
            ));
        }
        self.record(v, None, &[], false, true)?;
        let len = self.d.len();
        if self.pos.checked_add(8) != Some(len) || self.u64()? != END_MARKER {
            return Err(format!(
                "end marker not found where expected (offset {} of {})",
                self.pos, len
            ));
        }
        Ok(())
    }

    fn record<V: Visitor>(
        &mut self,
        v: &mut V,
        parent: Option<&mut V::Ctx>,
        dats: &[Dat],
        in_tosort: bool,
        root: bool,
    ) -> R<()> {
        let ftype = if root { DIR } else { self.byte()? };
        if !(DIR..=FILESEVENZIP).contains(&ftype) {
            return Err(format!(
                "unexpected file type {ftype} at offset {}",
                self.pos - 1
            ));
        }

        let flags = self.u32()?;
        if flags & !F_KNOWN != 0 {
            return Err(format!(
                "unknown flags {flags:#x} at offset {}",
                self.pos - 4
            ));
        }

        let name = self.string_span()?;
        self.string_span()?; // on-disk file name, if the case differs
        self.skip(8); // modification timestamp

        let mut dat = None;
        if flags & F_DAT != 0 {
            let index = self.i32()?;
            if index >= 0 {
                dat = Some(dats.get(index as usize).ok_or_else(|| {
                    format!("DAT index {index} out of range at offset {}", self.pos - 4)
                })?);
            }
        }

        let mut dat_status = self.byte()?;
        let got_status = self.byte()?;
        let mut mia = if dat_status == OLD_MIA {
            MIA_FROM_DAT
        } else {
            0
        }; // how old caches marked MIA
        if in_tosort {
            dat_status = IN_TOSORT;
        } else if dat_status == OLD_MIA {
            dat_status = IN_DAT_COLLECT;
        }

        if ftype == ZIP || ftype == SEVENZIP {
            self.skip(2); // zip structure: from DAT, as found
        }
        if flags & F_TREE != 0 {
            self.skip(2); // expanded, checked
        }
        let mut game = Game::default();
        if flags & F_GAME != 0 {
            let count = self.byte()?;
            for _ in 0..count {
                let key = self.byte()?;
                let span = self.string_span()?;
                match key {
                    GAME_ID => game.id = Some(span),
                    GAME_SERIAL => game.serial = Some(span),
                    _ => {}
                }
            }
        }

        let mut own_dats = Vec::new();
        if flags & F_DIRDAT != 0 {
            let count = self.i32()?;
            for _ in 0..count.max(0) {
                own_dats.push(self.dat()?);
            }
        }

        if ftype <= SEVENZIP {
            if ftype == DIR {
                self.stats.dirs += 1;
            } else {
                self.stats.archives += 1;
            }
            let mut child_ctx = v.enter_dir(
                parent.as_deref(),
                &DirRec {
                    name,
                    ftype,
                    dat,
                    game,
                    root,
                },
            )?;
            if flags & F_CHILDREN != 0 {
                let count = self.i32()?;
                let child_dats: &[Dat] = if own_dats.is_empty() { dats } else { &own_dats };
                for i in 0..count.max(0) {
                    // every root folder after the first is a ToSort folder
                    let tosort = if root { i > 0 } else { dat_status == IN_TOSORT };
                    self.record(v, Some(&mut child_ctx), child_dats, tosort, false)?;
                }
            }
            v.leave_dir(child_ctx)?;
        }

        // fields written after the children
        let size = if flags & F_SIZE != 0 {
            Some(self.u64()?)
        } else {
            None
        };
        let crc = if flags & F_CRC != 0 {
            Some(self.byte_array()?)
        } else {
            None
        };
        let sha1 = if flags & F_SHA1 != 0 {
            Some(self.byte_array()?)
        } else {
            None
        };
        let md5 = if flags & F_MD5 != 0 {
            Some(self.byte_array()?)
        } else {
            None
        };
        if flags & F_HEADERTYPE != 0 {
            self.skip(1);
        }
        if flags & F_ALTSIZE != 0 {
            self.skip(8);
        }
        let alt_crc = if flags & F_ALTCRC != 0 {
            Some(self.byte_array()?)
        } else {
            None
        };
        let alt_sha1 = if flags & F_ALTSHA1 != 0 {
            Some(self.byte_array()?)
        } else {
            None
        };
        let alt_md5 = if flags & F_ALTMD5 != 0 {
            Some(self.byte_array()?)
        } else {
            None
        };
        if flags & F_MERGE != 0 {
            self.string_span()?;
        }
        let dump_status = if flags & F_STATUS != 0 {
            Some(self.string_span()?)
        } else {
            None
        };
        if flags & F_ZIPINDEX != 0 {
            self.skip(4);
        }
        if flags & F_ZIPHEADER != 0 {
            self.skip(8);
        }
        if flags & F_CHD != 0 {
            self.skip(4);
        }
        if flags & F_TOSORT != 0 {
            self.skip(1);
        }
        if flags & F_MIA != 0 {
            mia = self.byte()?;
        }
        self.skip(4); // file status

        if ftype >= FILE {
            let ctx = parent.ok_or_else(|| "file record at the top level".to_string())?;
            let k = (dat_status as usize) << 8 | got_status as usize;
            self.stats.counts[k] += 1;
            self.stats.sizes[k] += size.unwrap_or(0) as u128;
            if mia & MIA_MASK != 0 {
                self.stats.mia += 1;
                self.stats.mia_got += (got_status == GOT) as u64;
            }
            v.file(
                ctx,
                &FileRec {
                    name,
                    ftype,
                    size,
                    hashes: [crc, sha1, md5],
                    alt: [alt_crc, alt_sha1, alt_md5],
                    dat_status,
                    got_status,
                    dat,
                    game,
                    mia,
                    dump_status,
                    pos: self.pos,
                },
            )?;
        }
        Ok(())
    }
}
