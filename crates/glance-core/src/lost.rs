//! Matching files that were moved outside the application to the user data they had.
//!
//! When a file disappears during a scan, its tags, rating and favourite flag are kept as a
//! "lost" record. A file that shows up later with the same name, size and modification time
//! is almost certainly the same file moved elsewhere, so its data is restored automatically.
//! Anything less certain is left for the user to resolve.

use crate::db::LostFile;
use crate::platform::path_key;
use std::ffi::OsStr;
use std::path::Path;

/// The lost record that unambiguously matches a file, if any.
pub fn match_lost(lost: &[LostFile], name: &OsStr, size: u64, mtime: i64) -> Option<i64> {
    let key = path_key(Path::new(name));
    let mut found = lost
        .iter()
        .filter(|l| l.size == size && l.mtime == mtime && path_key(Path::new(&l.name)) == key);
    let first = found.next()?;
    // Two records with identical name, size and date: cannot tell them apart.
    if found.next().is_some() {
        return None;
    }
    Some(first.id)
}

/// Candidates for manual resolution: same name, regardless of size and date.
pub fn candidates_by_name<'a, T>(name: &OsStr, files: impl Iterator<Item = (&'a Path, T)>) -> Vec<T> {
    let key = path_key(Path::new(name));
    files
        .filter(|(p, _)| p.file_name().is_some_and(|n| path_key(Path::new(n)) == key))
        .map(|(_, t)| t)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn lost(id: i64, name: &str, size: u64, mtime: i64) -> LostFile {
        LostFile {
            id,
            path: PathBuf::from("/old").join(name),
            name: OsString::from(name),
            size,
            mtime,
            taken: None,
            rating: 3,
            favorite: false,
            tags: vec!["a".into()],
        }
    }

    #[test]
    fn exact_match_only() {
        let l = vec![lost(1, "x.jpg", 10, 100), lost(2, "y.jpg", 10, 100)];
        assert_eq!(match_lost(&l, OsStr::new("x.jpg"), 10, 100), Some(1));
        assert_eq!(match_lost(&l, OsStr::new("x.jpg"), 11, 100), None);
        assert_eq!(match_lost(&l, OsStr::new("x.jpg"), 10, 101), None);
        assert_eq!(match_lost(&l, OsStr::new("z.jpg"), 10, 100), None);
    }

    #[test]
    fn ambiguous_is_not_matched() {
        let l = vec![lost(1, "x.jpg", 10, 100), lost(2, "x.jpg", 10, 100)];
        assert_eq!(match_lost(&l, OsStr::new("x.jpg"), 10, 100), None);
    }

    #[test]
    fn name_candidates() {
        let files = [
            (Path::new("/a/x.jpg"), 1),
            (Path::new("/b/x.jpg"), 2),
            (Path::new("/b/y.jpg"), 3),
        ];
        assert_eq!(
            candidates_by_name(OsStr::new("x.jpg"), files.iter().map(|(p, i)| (*p, *i))),
            vec![1, 2]
        );
    }
}
