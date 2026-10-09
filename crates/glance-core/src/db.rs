//! SQLite index: folders, files, tags and thumbnail bookkeeping.
//!
//! Paths are stored as raw bytes (see [`platform::path_to_bytes`]) so non-UTF-8 names
//! survive. Lookups use a separate key column that follows the file system's case rules.

use crate::platform::{self, path_from_bytes, path_key, path_to_bytes};
use crate::{CoreError, Result};
use glance_imaging::formats::{FileKind, kind_from_path};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::path::{Path, PathBuf};

pub type FolderId = i64;
pub type FileId = i64;
pub type TagId = i64;

const SCHEMA_VERSION: i32 = 1;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS folders (
    id        INTEGER PRIMARY KEY,
    path      BLOB NOT NULL,
    path_key  BLOB NOT NULL UNIQUE,
    parent_id INTEGER REFERENCES folders(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS folders_parent ON folders(parent_id);

CREATE TABLE IF NOT EXISTS files (
    id        INTEGER PRIMARY KEY,
    folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    name      BLOB NOT NULL,
    name_key  BLOB NOT NULL,
    size      INTEGER NOT NULL,
    mtime     INTEGER NOT NULL,
    width     INTEGER NOT NULL DEFAULT 0,
    height    INTEGER NOT NULL DEFAULT 0,
    taken     INTEGER,
    rating    INTEGER NOT NULL DEFAULT 0,
    favorite  INTEGER NOT NULL DEFAULT 0,
    rotation  INTEGER NOT NULL DEFAULT 0,
    thumb_key TEXT,
    UNIQUE(folder_id, name_key)
);
CREATE INDEX IF NOT EXISTS files_folder ON files(folder_id);

CREATE TABLE IF NOT EXISTS tags (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL,
    -- Unicode lower case of the name: SQLite's NOCASE only folds ASCII.
    name_key TEXT NOT NULL UNIQUE,
    color    INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS file_tags (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    tag_id  INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (file_id, tag_id)
);
CREATE INDEX IF NOT EXISTS file_tags_tag ON file_tags(tag_id);

-- Tags and ratings of files that vanished outside the app, kept for matching or manual resolution.
CREATE TABLE IF NOT EXISTS lost_files (
    id       INTEGER PRIMARY KEY,
    path     BLOB NOT NULL,
    name     BLOB NOT NULL,
    size     INTEGER NOT NULL,
    mtime    INTEGER NOT NULL,
    taken    INTEGER,
    rating   INTEGER NOT NULL DEFAULT 0,
    favorite INTEGER NOT NULL DEFAULT 0,
    tags     TEXT NOT NULL DEFAULT '',
    lost_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS thumbs (
    key         TEXT PRIMARY KEY,
    bytes       INTEGER NOT NULL,
    last_access INTEGER NOT NULL,
    src_w       INTEGER NOT NULL DEFAULT 0,
    src_h       INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS thumbs_access ON thumbs(last_access);
"#;

/// A folder in the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderRec {
    pub id: FolderId,
    pub path: PathBuf,
    pub parent: Option<FolderId>,
}

/// Metadata read from a file during indexing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileMeta {
    pub width: u32,
    pub height: u32,
    pub taken: Option<i64>,
}

/// A file in the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRec {
    pub id: FileId,
    pub folder: FolderId,
    pub path: PathBuf,
    /// Lossy file name for display and sorting.
    pub name: String,
    pub size: u64,
    pub mtime: i64,
    pub width: u32,
    pub height: u32,
    pub taken: Option<i64>,
    pub kind: FileKind,
    pub rating: u8,
    pub favorite: bool,
    pub rotation: u8,
    pub tags: Vec<TagId>,
}

/// What the scanner sees on disk for one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskFile {
    pub name: std::ffi::OsString,
    pub size: u64,
    pub mtime: i64,
}

/// Stored state of a file for incremental comparisons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredFile {
    pub id: FileId,
    pub name_key: Vec<u8>,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagRec {
    pub id: TagId,
    pub name: String,
    pub color: [u8; 3],
}

/// A file that disappeared outside the app, with the data that would otherwise be lost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LostFile {
    pub id: i64,
    pub path: PathBuf,
    pub name: std::ffi::OsString,
    pub size: u64,
    pub mtime: i64,
    pub taken: Option<i64>,
    pub rating: u8,
    pub favorite: bool,
    pub tags: Vec<String>,
}

pub struct Db {
    conn: Connection,
}

/// (folder path, name, size, mtime, taken, rating, favorite) of a file about to be lost.
type LostRow = (Vec<u8>, Vec<u8>, i64, i64, Option<i64>, i64, i64);

fn name_key(name: &std::ffi::OsStr) -> Vec<u8> {
    path_key(Path::new(name))
}

/// Case-insensitive key of a tag name.
pub fn tag_key(name: &str) -> String {
    name.trim().to_lowercase()
}

fn color_to_int(c: [u8; 3]) -> i64 {
    ((c[0] as i64) << 16) | ((c[1] as i64) << 8) | c[2] as i64
}

fn int_to_color(v: i64) -> [u8; 3] {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| CoreError::io(dir, e))?;
        }
        // Another connection may be creating the schema or switching to WAL at the same time;
        // those steps do not always wait on the busy handler, so retry briefly.
        let mut attempt = 0;
        loop {
            match Connection::open(path).map_err(CoreError::from).and_then(Self::init) {
                Err(CoreError::Db(rusqlite::Error::SqliteFailure(e, _)))
                    if matches!(
                        e.code,
                        rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                    ) && attempt < 40 =>
                {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                other => return other,
            }
        }
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(CoreError::Other(format!(
                "database schema {version} is newer than this version of Glance supports"
            )));
        }
        conn.execute_batch(SCHEMA)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(Self { conn })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn transaction(&mut self) -> Result<Transaction<'_>> {
        Ok(self.conn.transaction()?)
    }

    // ---- folders -----------------------------------------------------------------

    pub fn folder_id(&self, path: &Path) -> Result<Option<FolderId>> {
        Ok(self
            .conn
            .query_row("SELECT id FROM folders WHERE path_key = ?1", [path_key(path)], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Returns the folder id, inserting the folder (with `parent`) if needed.
    pub fn ensure_folder(conn: &Connection, path: &Path, parent: Option<FolderId>) -> Result<FolderId> {
        let key = path_key(path);
        if let Some(id) = conn
            .query_row("SELECT id FROM folders WHERE path_key = ?1", [&key], |r| r.get(0))
            .optional()?
        {
            return Ok(id);
        }
        conn.execute(
            "INSERT INTO folders (path, path_key, parent_id) VALUES (?1, ?2, ?3)",
            params![path_to_bytes(path), key, parent],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn folders(&self) -> Result<Vec<FolderRec>> {
        let mut st = self.conn.prepare("SELECT id, path, parent_id FROM folders")?;
        let rows = st.query_map([], |r| {
            let bytes: Vec<u8> = r.get(1)?;
            Ok(FolderRec {
                id: r.get(0)?,
                path: path_from_bytes(&bytes),
                parent: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Deletes a folder and everything below it (files cascade).
    pub fn delete_folder(conn: &Connection, id: FolderId) -> Result<()> {
        conn.execute("DELETE FROM folders WHERE id = ?1", [id])?;
        Ok(())
    }

    // ---- files -------------------------------------------------------------------

    pub fn stored_files(conn: &Connection, folder: FolderId) -> Result<Vec<StoredFile>> {
        let mut st = conn.prepare_cached("SELECT id, name_key, size, mtime FROM files WHERE folder_id = ?1")?;
        let rows = st.query_map([folder], |r| {
            Ok(StoredFile {
                id: r.get(0)?,
                name_key: r.get(1)?,
                size: r.get::<_, i64>(2)? as u64,
                mtime: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Inserts or updates a file. Rating, tags and other user data are kept on update.
    pub fn upsert_file(conn: &Connection, folder: FolderId, f: &DiskFile, meta: FileMeta) -> Result<FileId> {
        let key = name_key(&f.name);
        conn.prepare_cached(
            "INSERT INTO files (folder_id, name, name_key, size, mtime, width, height, taken)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(folder_id, name_key) DO UPDATE SET
                name = excluded.name, size = excluded.size, mtime = excluded.mtime,
                width = excluded.width, height = excluded.height, taken = excluded.taken,
                thumb_key = NULL",
        )?
        .execute(params![
            folder,
            path_to_bytes(Path::new(&f.name)),
            key,
            f.size as i64,
            f.mtime,
            meta.width,
            meta.height,
            meta.taken
        ])?;
        Ok(conn.query_row(
            "SELECT id FROM files WHERE folder_id = ?1 AND name_key = ?2",
            params![folder, key],
            |r| r.get(0),
        )?)
    }

    pub fn delete_file(conn: &Connection, id: FileId) -> Result<()> {
        conn.prepare_cached("DELETE FROM files WHERE id = ?1")?.execute([id])?;
        Ok(())
    }

    fn map_file(r: &rusqlite::Row<'_>) -> rusqlite::Result<FileRec> {
        let folder_path: Vec<u8> = r.get(2)?;
        let name: Vec<u8> = r.get(3)?;
        let path = path_from_bytes(&folder_path).join(path_from_bytes(&name));
        let display = platform::display_name(&path);
        Ok(FileRec {
            id: r.get(0)?,
            folder: r.get(1)?,
            kind: kind_from_path(&path).unwrap_or(FileKind::Jpeg),
            name: display,
            path,
            size: r.get::<_, i64>(4)? as u64,
            mtime: r.get(5)?,
            width: r.get(6)?,
            height: r.get(7)?,
            taken: r.get(8)?,
            rating: r.get(9)?,
            favorite: r.get::<_, i64>(10)? != 0,
            rotation: r.get(11)?,
            tags: Vec::new(),
        })
    }

    const SELECT_FILES: &'static str = "SELECT f.id, f.folder_id, d.path, f.name, f.size, f.mtime, f.width, f.height, \
         f.taken, f.rating, f.favorite, f.rotation FROM files f JOIN folders d ON d.id = f.folder_id";

    /// All files with their tags.
    pub fn all_files(&self) -> Result<Vec<FileRec>> {
        let sql = format!("{} ORDER BY f.id", Self::SELECT_FILES);
        let mut st = self.conn.prepare(&sql)?;
        let mut files: Vec<FileRec> = st
            .query_map([], Self::map_file)?
            .collect::<std::result::Result<_, _>>()?;
        let mut tags = self
            .conn
            .prepare("SELECT file_id, tag_id FROM file_tags ORDER BY file_id")?;
        let pairs: Vec<(FileId, TagId)> = tags
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let mut idx = std::collections::HashMap::with_capacity(files.len());
        for (i, f) in files.iter().enumerate() {
            idx.insert(f.id, i);
        }
        for (file, tag) in pairs {
            if let Some(&i) = idx.get(&file) {
                files[i].tags.push(tag);
            }
        }
        Ok(files)
    }

    pub fn file(&self, id: FileId) -> Result<Option<FileRec>> {
        let sql = format!("{} WHERE f.id = ?1", Self::SELECT_FILES);
        let mut rec = self
            .conn
            .prepare_cached(&sql)?
            .query_row([id], Self::map_file)
            .optional()?;
        if let Some(r) = rec.as_mut() {
            r.tags = self.file_tags(id)?;
        }
        Ok(rec)
    }

    pub fn file_by_path(&self, path: &Path) -> Result<Option<FileRec>> {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return Ok(None);
        };
        let Some(folder) = self.folder_id(dir)? else {
            return Ok(None);
        };
        let id: Option<FileId> = self
            .conn
            .query_row(
                "SELECT id FROM files WHERE folder_id = ?1 AND name_key = ?2",
                params![folder, name_key(name)],
                |r| r.get(0),
            )
            .optional()?;
        match id {
            Some(id) => self.file(id),
            None => Ok(None),
        }
    }

    pub fn set_rating(&self, ids: &[FileId], rating: u8) -> Result<()> {
        let mut st = self.conn.prepare_cached("UPDATE files SET rating = ?2 WHERE id = ?1")?;
        for id in ids {
            st.execute(params![id, rating.min(5)])?;
        }
        Ok(())
    }

    pub fn set_favorite(&self, ids: &[FileId], favorite: bool) -> Result<()> {
        let mut st = self
            .conn
            .prepare_cached("UPDATE files SET favorite = ?2 WHERE id = ?1")?;
        for id in ids {
            st.execute(params![id, favorite as i64])?;
        }
        Ok(())
    }

    pub fn set_rotation(&self, id: FileId, quarters: u8) -> Result<()> {
        self.conn.execute(
            "UPDATE files SET rotation = ?2 WHERE id = ?1",
            params![id, quarters % 4],
        )?;
        Ok(())
    }

    pub fn set_thumb_key(&self, id: FileId, key: &str) -> Result<()> {
        self.conn
            .execute("UPDATE files SET thumb_key = ?2 WHERE id = ?1", params![id, key])?;
        Ok(())
    }

    /// Moves a file record to a new path (rename / move through the app). User data follows.
    pub fn move_file(conn: &Connection, id: FileId, new_folder: FolderId, new_name: &std::ffi::OsStr) -> Result<()> {
        conn.execute(
            "UPDATE files SET folder_id = ?2, name = ?3, name_key = ?4, thumb_key = NULL WHERE id = ?1",
            params![id, new_folder, path_to_bytes(Path::new(new_name)), name_key(new_name)],
        )?;
        Ok(())
    }

    // ---- tags --------------------------------------------------------------------

    pub fn tags(&self) -> Result<Vec<TagRec>> {
        let mut st = self
            .conn
            .prepare("SELECT id, name, color FROM tags ORDER BY name_key")?;
        let rows = st.query_map([], |r| {
            Ok(TagRec {
                id: r.get(0)?,
                name: r.get(1)?,
                color: int_to_color(r.get(2)?),
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Returns the tag with this name (case-insensitive), creating it if needed.
    pub fn ensure_tag(&self, name: &str, color: [u8; 3]) -> Result<TagId> {
        let name = name.trim();
        if name.is_empty() {
            return Err(CoreError::Other("empty tag name".into()));
        }
        if let Some(id) = self
            .conn
            .query_row("SELECT id FROM tags WHERE name_key = ?1", [tag_key(name)], |r| r.get(0))
            .optional()?
        {
            return Ok(id);
        }
        self.conn.execute(
            "INSERT INTO tags (name, name_key, color) VALUES (?1, ?2, ?3)",
            params![name, tag_key(name), color_to_int(color)],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn rename_tag(&self, id: TagId, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(CoreError::Other("empty tag name".into()));
        }
        self.conn
            .execute(
                "UPDATE tags SET name = ?2, name_key = ?3 WHERE id = ?1",
                params![id, name, tag_key(name)],
            )
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
                    CoreError::Other(format!("tag \"{name}\" already exists"))
                }
                other => other.into(),
            })?;
        Ok(())
    }

    pub fn set_tag_color(&self, id: TagId, color: [u8; 3]) -> Result<()> {
        self.conn.execute(
            "UPDATE tags SET color = ?2 WHERE id = ?1",
            params![id, color_to_int(color)],
        )?;
        Ok(())
    }

    pub fn delete_tag(&self, id: TagId) -> Result<()> {
        self.conn.execute("DELETE FROM tags WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn file_tags(&self, id: FileId) -> Result<Vec<TagId>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT tag_id FROM file_tags WHERE file_id = ?1 ORDER BY tag_id")?;
        let rows = st.query_map([id], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn add_tag(&mut self, files: &[FileId], tag: TagId) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare_cached("INSERT OR IGNORE INTO file_tags (file_id, tag_id) VALUES (?1, ?2)")?;
            for f in files {
                st.execute(params![f, tag])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_tag(&mut self, files: &[FileId], tag: TagId) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare_cached("DELETE FROM file_tags WHERE file_id = ?1 AND tag_id = ?2")?;
            for f in files {
                st.execute(params![f, tag])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ---- lost files --------------------------------------------------------------

    /// Remembers user data of a file that disappeared, if it has any.
    pub fn remember_lost(conn: &Connection, id: FileId, now: i64) -> Result<bool> {
        let row: Option<LostRow> = conn
            .query_row(
                "SELECT d.path, f.name, f.size, f.mtime, f.taken, f.rating, f.favorite
                 FROM files f JOIN folders d ON d.id = f.folder_id WHERE f.id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((dir, name, size, mtime, taken, rating, favorite)) = row else {
            return Ok(false);
        };
        let mut st = conn.prepare_cached(
            "SELECT t.name FROM file_tags ft JOIN tags t ON t.id = ft.tag_id WHERE ft.file_id = ?1 ORDER BY t.name",
        )?;
        let tags: Vec<String> = st
            .query_map([id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        if tags.is_empty() && rating == 0 && favorite == 0 {
            return Ok(false);
        }
        let path = path_from_bytes(&dir).join(path_from_bytes(&name));
        conn.execute(
            "INSERT INTO lost_files (path, name, size, mtime, taken, rating, favorite, tags, lost_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                path_to_bytes(&path),
                name,
                size,
                mtime,
                taken,
                rating,
                favorite,
                tags.join("\n"),
                now
            ],
        )?;
        Ok(true)
    }

    pub fn lost_files(&self) -> Result<Vec<LostFile>> {
        let mut st = self.conn.prepare(
            "SELECT id, path, name, size, mtime, taken, rating, favorite, tags FROM lost_files ORDER BY lost_at DESC",
        )?;
        let rows = st.query_map([], |r| {
            let path: Vec<u8> = r.get(1)?;
            let name: Vec<u8> = r.get(2)?;
            let tags: String = r.get(8)?;
            Ok(LostFile {
                id: r.get(0)?,
                path: path_from_bytes(&path),
                name: path_from_bytes(&name).into_os_string(),
                size: r.get::<_, i64>(3)? as u64,
                mtime: r.get(4)?,
                taken: r.get(5)?,
                rating: r.get(6)?,
                favorite: r.get::<_, i64>(7)? != 0,
                tags: tags.lines().filter(|l| !l.is_empty()).map(String::from).collect(),
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn delete_lost(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM lost_files WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Applies a lost record to a file (tags, rating, favourite) and forgets the record.
    pub fn restore_lost(&mut self, lost: &LostFile, file: FileId) -> Result<()> {
        let mut tag_ids = Vec::new();
        for t in &lost.tags {
            tag_ids.push(self.ensure_tag(t, [120, 120, 120])?);
        }
        let tx = self.conn.transaction()?;
        for t in tag_ids {
            tx.execute(
                "INSERT OR IGNORE INTO file_tags (file_id, tag_id) VALUES (?1, ?2)",
                params![file, t],
            )?;
        }
        tx.execute(
            "UPDATE files SET rating = MAX(rating, ?2), favorite = MAX(favorite, ?3) WHERE id = ?1",
            params![file, lost.rating, lost.favorite as i64],
        )?;
        tx.execute("DELETE FROM lost_files WHERE id = ?1", [lost.id])?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn disk(name: &str, size: u64, mtime: i64) -> DiskFile {
        DiskFile {
            name: OsString::from(name),
            size,
            mtime,
        }
    }

    #[test]
    fn folders_and_files_roundtrip() {
        let mut db = Db::open_in_memory().unwrap();
        let tx = db.transaction().unwrap();
        let root = Db::ensure_folder(&tx, Path::new("/photos"), None).unwrap();
        let sub = Db::ensure_folder(&tx, Path::new("/photos/2020"), Some(root)).unwrap();
        assert_eq!(Db::ensure_folder(&tx, Path::new("/photos"), None).unwrap(), root);
        let meta = FileMeta {
            width: 400,
            height: 300,
            taken: Some(5),
        };
        let a = Db::upsert_file(&tx, sub, &disk("Фото 1.jpg", 10, 100), meta).unwrap();
        let b = Db::upsert_file(&tx, sub, &disk("b.png", 20, 200), FileMeta::default()).unwrap();
        tx.commit().unwrap();

        let files = db.all_files().unwrap();
        assert_eq!(files.len(), 2);
        let fa = files.iter().find(|f| f.id == a).unwrap();
        assert_eq!(fa.path, Path::new("/photos/2020").join("Фото 1.jpg"));
        assert_eq!((fa.width, fa.height, fa.taken), (400, 300, Some(5)));
        assert_eq!(fa.kind, FileKind::Jpeg);

        // Updating keeps user data.
        db.set_rating(&[a], 4).unwrap();
        let tx = db.transaction().unwrap();
        let a2 = Db::upsert_file(&tx, sub, &disk("Фото 1.jpg", 11, 101), meta).unwrap();
        tx.commit().unwrap();
        assert_eq!(a, a2);
        assert_eq!(db.file(a).unwrap().unwrap().rating, 4);

        let stored = Db::stored_files(db.conn(), sub).unwrap();
        assert_eq!(stored.len(), 2);

        // Deleting the folder cascades.
        Db::delete_folder(db.conn(), root).unwrap();
        assert!(db.all_files().unwrap().is_empty());
        let _ = b;
    }

    #[test]
    fn tags_follow_moves_and_survive_loss() {
        let mut db = Db::open_in_memory().unwrap();
        let tx = db.transaction().unwrap();
        let d1 = Db::ensure_folder(&tx, Path::new("/a"), None).unwrap();
        let d2 = Db::ensure_folder(&tx, Path::new("/b"), None).unwrap();
        let f = Db::upsert_file(&tx, d1, &disk("x.jpg", 1, 1), FileMeta::default()).unwrap();
        tx.commit().unwrap();
        let t = db.ensure_tag("Море", [10, 20, 30]).unwrap();
        assert_eq!(db.ensure_tag("море", [0, 0, 0]).unwrap(), t);
        db.add_tag(&[f], t).unwrap();
        db.set_favorite(&[f], true).unwrap();

        Db::move_file(db.conn(), f, d2, std::ffi::OsStr::new("y.jpg")).unwrap();
        let rec = db.file(f).unwrap().unwrap();
        assert_eq!(rec.path, Path::new("/b").join("y.jpg"));
        assert_eq!(rec.tags, vec![t]);
        assert!(db.file_by_path(&Path::new("/b").join("y.jpg")).unwrap().is_some());

        assert!(Db::remember_lost(db.conn(), f, 99).unwrap());
        Db::delete_file(db.conn(), f).unwrap();
        let lost = db.lost_files().unwrap();
        assert_eq!(lost.len(), 1);
        assert_eq!(lost[0].tags, vec!["Море".to_string()]);
        assert!(lost[0].favorite);

        let tx = db.transaction().unwrap();
        let g = Db::upsert_file(&tx, d2, &disk("z.jpg", 1, 1), FileMeta::default()).unwrap();
        tx.commit().unwrap();
        db.restore_lost(&lost[0], g).unwrap();
        assert_eq!(db.file(g).unwrap().unwrap().tags, vec![t]);
        assert!(db.lost_files().unwrap().is_empty());
    }

    #[test]
    fn tag_management() {
        let db = Db::open_in_memory().unwrap();
        let a = db.ensure_tag("a", [1, 2, 3]).unwrap();
        let b = db.ensure_tag("b", [1, 2, 3]).unwrap();
        assert!(db.rename_tag(b, "A").is_err());
        db.rename_tag(b, "c").unwrap();
        db.set_tag_color(a, [9, 8, 7]).unwrap();
        let tags = db.tags().unwrap();
        assert_eq!(tags[0].color, [9, 8, 7]);
        assert_eq!(tags[1].name, "c");
        db.delete_tag(a).unwrap();
        assert_eq!(db.tags().unwrap().len(), 1);
        assert!(db.ensure_tag("  ", [0, 0, 0]).is_err());
    }

    #[test]
    fn concurrent_first_open_does_not_fail() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("race.db");
        let handles: Vec<_> = (0..6)
            .map(|_| {
                let p = p.clone();
                std::thread::spawn(move || Db::open(&p).map(|_| ()))
            })
            .collect();
        for h in handles {
            assert!(h.join().unwrap().is_ok());
        }
    }

    #[test]
    fn reopening_keeps_data() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.db");
        {
            let db = Db::open(&p).unwrap();
            Db::ensure_folder(db.conn(), Path::new("/q"), None).unwrap();
        }
        let db = Db::open(&p).unwrap();
        assert_eq!(db.folders().unwrap().len(), 1);
    }
}
