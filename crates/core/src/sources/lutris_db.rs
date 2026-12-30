//! The Lutris database: opened immutable and read-only, guarded against
//! writes that run beside the read (see `lutris`).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::api::GameSource;
use rusqlite::{Connection, OpenFlags, types::ValueRef};

use super::{MAX_DB_BYTES, MAX_RECORDS, Reader};
use crate::error::Result;

const NAME: &str = GameSource::Lutris.as_str();
/// SQLite VM instructions between two calls of the progress handler, and
/// the calls one connection may use: past them a statement is interrupted.
const PROGRESS_OPS: i32 = 1000;
const MAX_STEPS: u32 = 200_000;
/// Seconds a statement waits when SQLite reports the database busy.
const DB_TIMEOUT: Duration = Duration::from_secs(2);
const COLUMNS: [&str; 7] = [
    "id",
    "name",
    "slug",
    "runner",
    "directory",
    "installed",
    "configpath",
];

pub(super) struct Row {
    pub(super) id: i64,
    pub(super) name: String,
    pub(super) slug: String,
    pub(super) runner: String,
    pub(super) directory: String,
    pub(super) configpath: String,
}

/// `path` as a `file:` URI for SQLite: everything but unreserved bytes and
/// `/` percent-encoded.
fn file_uri(path: &Path, query: &str) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file:");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            uri.push(b as char);
        } else {
            let _ = write!(uri, "%{b:02X}");
        }
    }
    uri.push('?');
    uri.push_str(query);
    uri
}

/// A side file of the database (`-wal`, `-journal`) with content: the
/// immutable read would miss it. Both lie beside the database file itself,
/// so `db` is the resolved path (SQLite resolves a link in the name).
fn pending(db: &Path, suffix: &str) -> Result<bool> {
    let mut name = db.as_os_str().to_owned();
    name.push(suffix);
    match std::fs::metadata(PathBuf::from(name)) {
        Ok(meta) => Ok(meta.len() > 0),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(super::unreadable(NAME, "database", e)),
    }
}

/// What identifies the database file's content over a read. A commit in
/// rollback mode raises the file change counter (header bytes 24 to 27)
/// and moves the mtime; a checkpoint changes the size or the mtime.
#[derive(Debug, PartialEq, Eq)]
struct Ident {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: (i64, i64),
    /// The file change counter of the header; 0 for a file without one.
    counter: u32,
}

fn ident(db: &Path) -> Result<Ident> {
    use std::os::unix::fs::FileExt;
    use std::os::unix::fs::MetadataExt;
    let fail = |e: std::io::Error| super::unreadable(NAME, "database", e);
    let file = std::fs::File::open(db).map_err(fail)?;
    let meta = file.metadata().map_err(fail)?;
    let mut counter = [0u8; 4];
    if meta.len() >= 28 {
        file.read_exact_at(&mut counter, 24).map_err(fail)?;
    }
    Ok(Ident {
        counter: u32::from_be_bytes(counter),
        dev: meta.dev(),
        ino: meta.ino(),
        size: meta.len(),
        mtime: (meta.mtime(), meta.mtime_nsec()),
    })
}

/// The text of a column; a number reads as its text, NULL as empty.
fn text(v: ValueRef<'_>) -> String {
    match v {
        ValueRef::Null => String::new(),
        ValueRef::Integer(i) => i.to_string(),
        ValueRef::Real(f) => f.to_string(),
        ValueRef::Text(b) | ValueRef::Blob(b) => String::from_utf8_lossy(b).into_owned(),
    }
}

/// The reason of a SQLite error without its text: rusqlite appends the
/// opened path to some of them.
fn reason(e: &rusqlite::Error) -> String {
    match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
            "database is locked".to_owned()
        }
        Some(rusqlite::ErrorCode::OperationInterrupted) => {
            "a query ran past its step bound".to_owned()
        }
        Some(code) => format!("cannot be read as a SQLite database ({code:?})"),
        None => "cannot be read as a SQLite database".to_owned(),
    }
}

/// The installed rows of `games`. `SourceUnreadable`: a file that is not
/// a database or is too large, one with pending writes, one that changed
/// while it was read, the database locked, `games` no table or a missing
/// column, a query past its step bound, more than [`MAX_RECORDS`] rows.
///
/// The read is immutable and takes no lock: a write while it runs is
/// neither blocked nor seen, and rows could be missed. The resolved file's
/// identity (device, inode, size, mtime in ns, the header's change
/// counter) and its `-wal` and `-journal` are taken before the open and
/// compared after the last row; a difference is unreadable. This relies
/// on a commit moving the counter or the mtime. What remains: in
/// write-ahead mode a commit, a checkpoint and a truncation that all land
/// within one timestamp tick and leave the size and the counter as they
/// were.
pub(super) fn rows(rd: &Reader, db: &Path) -> Result<Vec<Row>> {
    let fail = |why: &dyn std::fmt::Display| rd.fail("database", why);
    let sql = |e: rusqlite::Error| fail(&reason(&e));
    let real = std::fs::canonicalize(db).map_err(|e| fail(&e))?;
    let before = ident(&real)?;
    if before.size > MAX_DB_BYTES {
        return Err(fail(&format!("larger than {MAX_DB_BYTES} bytes")));
    }
    let busy = "pending writes (Lutris has the database open)";
    if pending(&real, "-wal")? || pending(&real, "-journal")? {
        return Err(fail(&busy));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let con = Connection::open_with_flags(file_uri(&real, "immutable=1"), flags).map_err(sql)?;
    con.busy_timeout(DB_TIMEOUT).map_err(sql)?;
    let (ops, limit) = super::failpoint::bound(PROGRESS_OPS, MAX_STEPS);
    let mut steps = 0u32;
    con.progress_handler(
        ops,
        Some(move || {
            steps += 1;
            steps > limit
        }),
    )
    .map_err(sql)?;
    let kind: Option<String> = con
        .query_row(
            "SELECT type FROM sqlite_master WHERE name = 'games'",
            [],
            |r| r.get(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
        .map_err(sql)?;
    match kind.as_deref() {
        Some("table") => {}
        Some(_) => return Err(fail(&"games is not a table")),
        None => return Err(fail(&"no games table")),
    }
    let mut have = Vec::new();
    {
        let mut info = con.prepare("PRAGMA table_info(games)").map_err(sql)?;
        let mut cur = info.query([]).map_err(sql)?;
        while let Some(row) = cur.next().map_err(sql)? {
            have.push(row.get::<_, String>(1).map_err(sql)?);
        }
    }
    if let Some(missing) = COLUMNS.iter().find(|c| !have.iter().any(|h| h == *c)) {
        return Err(fail(&format!("column {missing} missing")));
    }
    let mut stmt = con
        .prepare(
            "SELECT id, name, slug, runner, directory, configpath FROM games \
             WHERE installed = 1 ORDER BY id LIMIT ?1",
        )
        .map_err(sql)?;
    let mut cur = stmt.query([MAX_RECORDS as i64 + 1]).map_err(sql)?;
    let mut out = Vec::new();
    while let Some(row) = cur.next().map_err(sql)? {
        let ValueRef::Integer(id) = row.get_ref(0).map_err(sql)? else {
            return Err(fail(&"a game id is not a number"));
        };
        let col = |n: usize| row.get_ref(n).map(text).map_err(sql);
        out.push(Row {
            id,
            name: col(1)?,
            slug: col(2)?,
            runner: col(3)?,
            directory: col(4)?,
            configpath: col(5)?,
        });
        if out.len() > MAX_RECORDS {
            return Err(fail(&format!("more than {MAX_RECORDS} games")));
        }
    }
    crate::fsx::failpoint::reached("lutris read", &real);
    if pending(&real, "-wal")? || pending(&real, "-journal")? || ident(&real)? != before {
        return Err(fail(&"changed while it was read (Lutris is writing)"));
    }
    Ok(out)
}
