//! "Reviewed" marks on changed files, independent of the index.
//!
//! A mark remembers the file's content when it was ticked; once the file changes
//! (an agent edits it again) the mark goes away by itself. Marks live in
//! `<git dir>/revisor/reviewed`, so they stay out of the working tree and survive
//! restarts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mark {
    hash: u64,
    size: u64,
    mtime: u128,
}

#[derive(Default)]
pub struct Reviewed {
    file: PathBuf,
    root: PathBuf,
    marks: HashMap<String, Mark>,
}

/// FNV-1a: stable across builds (std's hasher is not).
fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Content fingerprint of a working-tree file; a deleted file has its own.
fn stamp(abs: &Path) -> Mark {
    match std::fs::metadata(abs) {
        Ok(m) => {
            let mtime = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
            let hash = std::fs::read(abs).map(|b| fnv(&b)).unwrap_or(1);
            Mark { hash, size: m.len(), mtime }
        }
        Err(_) => Mark { hash: 0, size: 0, mtime: 0 },
    }
}

impl Reviewed {
    pub fn load(root: &Path, git_dir: &Path) -> Self {
        let file = git_dir.join("revisor").join("reviewed");
        let mut marks = HashMap::new();
        if let Ok(s) = std::fs::read_to_string(&file) {
            for l in s.lines() {
                let mut it = l.splitn(4, '\t');
                let (Some(h), Some(sz), Some(mt), Some(p)) = (it.next(), it.next(), it.next(), it.next()) else { continue };
                let (Ok(hash), Ok(size), Ok(mtime)) = (u64::from_str_radix(h, 16), sz.parse(), mt.parse()) else { continue };
                marks.insert(p.to_string(), Mark { hash, size, mtime });
            }
        }
        Reviewed { file, root: root.to_path_buf(), marks }
    }

    fn save(&self) {
        let mut v: Vec<_> = self.marks.iter().collect();
        v.sort_by(|a, b| a.0.cmp(b.0));
        let text: String = v.iter().map(|(p, m)| format!("{:016x}\t{}\t{}\t{p}\n", m.hash, m.size, m.mtime)).collect();
        if let Some(d) = self.file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(&self.file, text);
    }

    pub fn is(&self, path: &str) -> bool {
        self.marks.contains_key(path)
    }

    pub fn count(&self) -> usize {
        self.marks.len()
    }

    /// Tick or untick files.
    pub fn set(&mut self, paths: &[String], on: bool) {
        for p in paths {
            if on {
                self.marks.insert(p.clone(), stamp(&self.root.join(p)));
            } else {
                self.marks.remove(p);
            }
        }
        self.save();
    }

    /// Drop marks of files that changed since they were ticked, or that have no
    /// changes any more (committed or reverted). Returns true if any went away.
    pub fn prune(&mut self, changed: &std::collections::HashSet<&str>) -> bool {
        let root = self.root.clone();
        let mut gone = false;
        let mut touched = false;
        self.marks.retain(|p, m| {
            if !changed.contains(p.as_str()) {
                gone = true;
                return false;
            }
            let abs = root.join(p);
            let meta = std::fs::metadata(&abs).ok();
            let (size, mtime) = meta.map(|m| (m.len(), m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0))).unwrap_or((0, 0));
            if size == m.size && mtime == m.mtime {
                return true;
            }
            // Touched but maybe not changed: compare the content.
            let now = stamp(&abs);
            if now.hash == m.hash {
                *m = now;
                touched = true;
                true
            } else {
                gone = true;
                false
            }
        });
        if gone || touched {
            self.save();
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_goes_away_when_the_file_changes() {
        let dir = std::env::temp_dir().join(format!("revisor-review-{}", std::process::id()));
        let gd = dir.join(".git");
        std::fs::create_dir_all(&gd).unwrap();
        std::fs::write(dir.join("a.txt"), "one").unwrap();
        std::fs::write(dir.join("b.txt"), "two").unwrap();
        let mut r = Reviewed::load(&dir, &gd);
        r.set(&["a.txt".into(), "b.txt".into()], true);
        let changed: std::collections::HashSet<&str> = ["a.txt", "b.txt"].into();
        assert!(!r.prune(&changed));
        // Survives a reload.
        let mut r = Reviewed::load(&dir, &gd);
        assert!(r.is("a.txt") && r.is("b.txt"));
        // An edit drops the mark; a file without changes any more too.
        std::fs::write(dir.join("a.txt"), "one, edited").unwrap();
        let changed: std::collections::HashSet<&str> = ["a.txt"].into();
        assert!(r.prune(&changed));
        assert!(!r.is("a.txt") && !r.is("b.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
