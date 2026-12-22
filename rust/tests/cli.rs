//! End-to-end tests of rvcache and rvfind on the made-up cache in tests/fixtures
//! (written by tests/make_fixture.py). tests/parity.py also checks that the output
//! matches the Python scripts exactly.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/sample.Cache")
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rv-extras-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(exe: &str, args: &[&str]) -> Output {
    Command::new(exe).args(args).output().expect("program runs")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// A config file and a database built from the fixture, shared by the search tests.
struct Built {
    config: String,
    db: String,
}

fn built() -> &'static Built {
    static BUILT: OnceLock<Built> = OnceLock::new();
    BUILT.get_or_init(|| {
        let dir = temp_dir("db");
        let cache = dir.join("sample.Cache");
        std::fs::copy(fixture(), &cache).unwrap();
        let db = dir.join("test.db");
        let config = dir.join("config.ini");
        std::fs::write(
            &config,
            format!(
                "[paths]\ncache = {}\ndatabase = {}\n",
                cache.display(),
                db.display()
            ),
        )
        .unwrap();
        let config = config.to_string_lossy().into_owned();
        let work = dir.join("work").to_string_lossy().into_owned();
        let o = run(
            env!("CARGO_BIN_EXE_rvfind"),
            &["--config", &config, "update", "--workdir", &work],
        );
        assert!(
            o.status.success(),
            "update failed: {}{}",
            stdout(&o),
            stderr(&o)
        );
        assert!(stdout(&o).contains("done: 17 files"), "{}", stdout(&o));
        Built {
            config,
            db: db.to_string_lossy().into_owned(),
        }
    })
}

fn find(args: &[&str]) -> Output {
    let b = built();
    let mut all = vec!["--config", b.config.as_str()];
    all.extend_from_slice(args);
    run(env!("CARGO_BIN_EXE_rvfind"), &all)
}

#[test]
fn rvcache_summary() {
    let o = run(
        env!("CARGO_BIN_EXE_rvcache"),
        &[fixture().to_str().unwrap()],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("end marker verified"));
    assert!(
        out.contains("Folders: 9   Archives: 5   DATs: 3   File entries: 17"),
        "{out}"
    );
    assert!(out.contains("MIA entries: 3 (you have 0 of them)"), "{out}");
    assert!(
        out.contains("InToSort      Got                      6"),
        "{out}"
    );
}

#[test]
fn rvcache_csv_export() {
    let dir = temp_dir("csv");
    let csv = dir.join("all.csv");
    let o = run(
        env!("CARGO_BIN_EXE_rvcache"),
        &[
            fixture().to_str().unwrap(),
            "--csv",
            csv.to_str().unwrap(),
            "--missing",
        ],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let text = std::fs::read_to_string(&csv).unwrap();
    assert!(text.starts_with("path,type,size,crc,sha1,md5,dat_status,got_status,dat,mia\r\n"));
    assert_eq!(text.lines().count(), 5, "header + 4 missing files:\n{text}");
    assert!(
        text.contains(r"RomVault\Sony - PlayStation 2\Game B (Japan)\Game B (Japan).chd,File,700,")
    );
}

#[test]
fn rvcache_rejects_damaged_cache() {
    let dir = temp_dir("bad");
    let bad = dir.join("bad.Cache");
    let mut data = std::fs::read(fixture()).unwrap();
    data.truncate(data.len() - 20);
    std::fs::write(&bad, data).unwrap();
    let o = run(env!("CARGO_BIN_EXE_rvcache"), &[bad.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains("Could not parse cache"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn status_and_second_update() {
    let o = find(&["status"]);
    assert!(
        stdout(&o).trim_end().ends_with("Up to date."),
        "{}",
        stdout(&o)
    );
    let o = find(&["update"]);
    assert!(
        stdout(&o).starts_with("Already up to date"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn hash_search_finds_all_copies() {
    // SHA1 of "Zelda (USA).nes", which also has two copies in ToSort
    let o = find(&[
        "hash",
        "15319facb01e72179d337488a2486d0344cfd283",
        "--no-update",
    ]);
    let out = stdout(&o);
    assert!(
        out.contains(
            "RomVault\\Nintendo - NES\\Zelda (USA).zip\\Zelda (USA).nes\n    HAVE | 272 bytes"
        ),
        "{out}"
    );
    assert!(
        out.contains("ToSort\\dupes.zip\\zelda copy.nes\n    TOSORT"),
        "{out}"
    );
    assert!(out.ends_with("3 result(s)\n"), "{out}");
}

#[test]
fn hash_search_uses_headerless_hashes() {
    let o = find(&["hash", "0xAE4E4F2D", "--no-update"]);
    assert!(stdout(&o).ends_with("1 result(s)\n"), "{}", stdout(&o));
}

#[test]
fn bad_hash_is_refused() {
    let o = find(&["hash", "12345", "--no-update"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("is not a CRC32"));
}

#[test]
fn name_search_wildcards_case_and_accents() {
    let o = find(&[
        "name",
        "z?lda*",
        "--files-only",
        "--no-update",
        "--limit",
        "0",
    ]);
    assert!(stdout(&o).ends_with("6 result(s)\n"), "{}", stdout(&o));
    let o = find(&["name", "POKÉMON ü", "--no-update"]);
    assert!(
        stdout(&o).contains("Pokémon Ü (Japan).7z\n    1 have, 0 missing | 7z"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn name_search_filters() {
    let o = find(&[
        "name",
        "*",
        "--mia",
        "--missing",
        "--files-only",
        "--no-update",
    ]);
    assert!(stdout(&o).ends_with("3 result(s)\n"), "{}", stdout(&o));
    let o = find(&[
        "name",
        "*.chd",
        "--under",
        "RomVault/Sony - PlayStation 2/",
        "--no-update",
    ]);
    assert!(stdout(&o).ends_with("3 result(s)\n"), "{}", stdout(&o));
}

#[test]
fn serial_search_ignores_spaces_and_dashes() {
    let o = find(&["serial", "slpm-80239", "--no-update"]);
    let out = stdout(&o);
    assert!(
        out.contains("RomVault\\Sony - PlayStation 2\\Game A (Japan)\n    folder | id 12345"),
        "{out}"
    );
    assert!(out.contains("https://redump.info/disc/12345"), "{out}");
}

#[test]
fn json_output() {
    let o = find(&[
        "name",
        "Game B",
        "--files-only",
        "--output",
        "json",
        "--no-update",
    ]);
    let out = stdout(&o);
    assert!(out.starts_with("[\n  {\"path\": \"RomVault\\\\Sony - PlayStation 2\\\\Game B (Japan)\\\\Game B (Japan).chd\""), "{out}");
    assert!(
        out.contains("\"mia\": true, \"dump_status\": \"baddump\""),
        "{out}"
    );
    assert!(out.ends_with("}\n]\n"), "{out}");
}

#[test]
fn dupes() {
    let o = find(&["dupes", "--no-update"]);
    assert!(
        stderr(&o).starts_with("2 folders and archives with all their files"),
        "{}",
        stderr(&o)
    );
    assert!(
        stdout(&o).contains(
            "ToSort\\dupes.zip\n    all 2 files already in your collection, 272 bytes | zip"
        ),
        "{}",
        stdout(&o)
    );
    let o = find(&["dupes", "--partial", "--files", "--no-update"]);
    assert!(
        stdout(&o).contains(
            "already at: RomVault\\Sony - PlayStation 2\\Game A (Japan)\\Game A (Japan).chd"
        ),
        "{}",
        stdout(&o)
    );
}

#[test]
fn dupes_within() {
    // Zelda's content sits twice inside ToSort (loose and in dupes.zip) with no
    // DAT-set copy in that subtree: --within keeps one and reports the other,
    // pointing at the kept copy rather than at a keeper outside ToSort.
    let o = find(&["dupes", "--within", "--under", "ToSort", "--no-update"]);
    assert!(
        stderr(&o).starts_with("1 file(s) repeated within the subtree in 1 group(s)"),
        "{}",
        stderr(&o)
    );
    assert!(
        stdout(&o).contains(
            "ToSort\\Zelda (USA) [loose].nes\n    DUPLICATE | 272 bytes | crc a8aa3e96\n    already at: ToSort\\dupes.zip\\zelda copy.nes"
        ),
        "{}",
        stdout(&o)
    );
}

#[test]
fn missing_database_message() {
    let b = built();
    let missing = Path::new(&b.db).with_file_name("none.db");
    let o = run(
        env!("CARGO_BIN_EXE_rvfind"),
        &[
            "--config",
            &b.config,
            "--db",
            missing.to_str().unwrap(),
            "name",
            "x",
        ],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("Run:  rvfind update"), "{}", stderr(&o));
}
