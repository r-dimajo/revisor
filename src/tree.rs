//! Turn a flat list of file paths into VSCode-style tree rows.
//!
//! Folders come first (alphabetically), then files. Chains of folders that only
//! contain one sub-folder are compacted into a single row (`src/app/ui`), like
//! VSCode's "compact folders".

use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FRow {
    Dir { path: String, label: String, depth: u16 },
    /// `idx` is the index into the original list.
    File { idx: usize, depth: u16 },
}

#[derive(Default)]
struct Node {
    dirs: BTreeMap<String, Node>,
    files: Vec<(String, usize)>,
}

/// Build display rows. In list mode every file is a depth-0 row (sorted by path).
/// Folders whose path is in `collapsed` hide their content.
pub fn build(paths: &[&str], tree: bool, collapsed: &HashSet<String>) -> Vec<FRow> {
    build_with(paths, &[], tree, collapsed, &HashSet::new())
}

/// Like `build`; the folders `dirs` get a row even when no path is in them, and
/// folders in `stops` (the repositories of the workspace tree) end
/// a compacted chain, so they keep a row of their own.
pub fn build_with(paths: &[&str], dirs: &[String], tree: bool, collapsed: &HashSet<String>, stops: &HashSet<String>) -> Vec<FRow> {
    if !tree {
        let mut idx: Vec<usize> = (0..paths.len()).collect();
        idx.sort_by(|a, b| paths[*a].cmp(paths[*b]));
        return idx.into_iter().map(|idx| FRow::File { idx, depth: 0 }).collect();
    }
    let mut root = Node::default();
    for (i, p) in paths.iter().enumerate() {
        let mut parts: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
        let Some(file) = parts.pop() else { continue };
        let mut n = &mut root;
        for d in parts {
            n = n.dirs.entry(d.to_string()).or_default();
        }
        n.files.push((file.to_string(), i));
    }
    for d in dirs {
        let mut n = &mut root;
        for part in d.split('/').filter(|s| !s.is_empty()) {
            n = n.dirs.entry(part.to_string()).or_default();
        }
    }
    let mut out = vec![];
    walk(&root, "", 0, collapsed, stops, &mut out);
    out
}

fn walk(n: &Node, prefix: &str, depth: u16, collapsed: &HashSet<String>, stops: &HashSet<String>, out: &mut Vec<FRow>) {
    for (name, child) in &n.dirs {
        // Compact chains of single-folder directories.
        let mut label = name.clone();
        let mut path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        let mut node = child;
        while node.files.is_empty() && node.dirs.len() == 1 && !stops.contains(&path) {
            let (n2, c2) = node.dirs.iter().next().unwrap();
            if stops.contains(&format!("{path}/{n2}")) {
                break;
            }
            label = format!("{label}/{n2}");
            path = format!("{path}/{n2}");
            node = c2;
        }
        out.push(FRow::Dir { path: path.clone(), label, depth });
        if !collapsed.contains(&path) {
            walk(node, &path, depth + 1, collapsed, stops, out);
        }
    }
    let mut files: Vec<&(String, usize)> = n.files.iter().collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, idx) in files {
        out.push(FRow::File { idx: *idx, depth });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_compacts_and_sorts() {
        let paths = ["src/ui/a.rs", "src/ui/b.rs", "README.md", "src/main.rs", "docs/x/y/z.md"];
        let rows = build(&paths, true, &HashSet::new());
        let r: Vec<String> = rows
            .iter()
            .map(|r| match r {
                FRow::Dir { label, depth, .. } => format!("{}{}/", "  ".repeat(*depth as usize), label),
                FRow::File { idx, depth } => format!("{}{}", "  ".repeat(*depth as usize), paths[*idx].rsplit('/').next().unwrap()),
            })
            .collect();
        assert_eq!(r, vec!["docs/x/y/", "  z.md", "src/", "  ui/", "    a.rs", "    b.rs", "  main.rs", "README.md"]);
        let collapsed: HashSet<String> = ["src".to_string()].into();
        assert_eq!(build(&paths, true, &collapsed).len(), 4);
        // A repository folder keeps a row of its own: no `docs/x/y` chain through it.
        let stops: HashSet<String> = ["docs/x".to_string()].into();
        let rows = build_with(&paths, &[], true, &HashSet::new(), &stops);
        assert!(rows.contains(&FRow::Dir { path: "docs".into(), label: "docs".into(), depth: 0 }));
        assert!(rows.contains(&FRow::Dir { path: "docs/x".into(), label: "x".into(), depth: 1 }));
        assert!(rows.contains(&FRow::Dir { path: "docs/x/y".into(), label: "y".into(), depth: 2 }));
    }
}
