//! Lane layout for the commit graph (in the spirit of the vscode git-graph extension).
//!
//! Each node occupies one row. Every lane is two terminal columns wide: the
//! even column carries the lane line / node, the odd column carries horizontal
//! connectors. Cells store directional connectivity and are converted to box
//! drawing glyphs when rendered, so overlapping lines merge cleanly.

use crate::git::{Node, NodeKind};

pub const UP: u8 = 1;
pub const DOWN: u8 = 2;
pub const LEFT: u8 = 4;
pub const RIGHT: u8 = 8;

/// Lane color index reserved for the dashed "uncommitted changes" line.
pub const COLOR_UNCOMMITTED: u8 = 255;

#[derive(Clone, Copy, Debug, Default)]
pub struct Cell {
    pub mask: u8,
    pub color: u8,
}

#[derive(Clone, Debug, Default)]
pub struct Row {
    /// Compact mode: one row per commit, curves drawn on the commit row.
    pub cells: Vec<Cell>,
    /// Spacious mode: the commit row holds only the node and straight lines...
    pub node: Vec<Cell>,
    /// ...and this transition row below it holds the curves (branch-outs of this
    /// commit and merges into the next one), so consecutive commits are joined by a line.
    pub trans: Vec<Cell>,
    /// Lane index of the node.
    pub lane: usize,
    pub node_color: u8,
    /// Lanes continuing below the commit row in compact mode (detail rows).
    pub after: Vec<Option<u8>>,
    /// Lanes continuing below the commit row in spacious mode (detail rows).
    pub mid: Vec<Option<u8>>,
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub rows: Vec<Row>,
    #[allow(dead_code)]
    pub width: usize,
}

#[derive(Clone)]
struct Lane {
    target: String,
    color: u8,
}

pub fn glyph(mask: u8, color: u8) -> char {
    let dashed = color == COLOR_UNCOMMITTED;
    match mask {
        0 => ' ',
        m if m == UP | DOWN || m == UP || m == DOWN => {
            if dashed {
                '┆'
            } else {
                '│'
            }
        }
        m if m == LEFT | RIGHT || m == LEFT || m == RIGHT => '─',
        m if m == UP | LEFT => '╯',
        m if m == UP | RIGHT => '╰',
        m if m == DOWN | LEFT => '╮',
        m if m == DOWN | RIGHT => '╭',
        m if m == UP | DOWN | LEFT => '┤',
        m if m == UP | DOWN | RIGHT => '├',
        m if m == UP | LEFT | RIGHT => '┴',
        m if m == DOWN | LEFT | RIGHT => '┬',
        _ => '┼',
    }
}

fn ensure(cells: &mut Vec<Cell>, n: usize) {
    if cells.len() < n {
        cells.resize(n, Cell::default());
    }
}

/// Horizontal segment strictly between lanes `a` and `b`.
fn hline(cells: &mut Vec<Cell>, a: usize, b: usize, color: u8) {
    let (lo, hi) = if a < b { (2 * a + 1, 2 * b) } else { (2 * b + 1, 2 * a) };
    ensure(cells, hi + 1);
    for c in &mut cells[lo..hi] {
        c.mask |= LEFT | RIGHT;
        if c.mask & (UP | DOWN) == 0 {
            c.color = color;
        }
    }
}

fn set(cells: &mut Vec<Cell>, lane: usize, mask: u8, color: Option<u8>) {
    ensure(cells, 2 * lane + 1);
    cells[2 * lane].mask |= mask;
    if let Some(c) = color {
        cells[2 * lane].color = c;
    }
}

fn trim(cells: &mut Vec<Cell>, keep: usize) {
    while cells.len() > keep && cells.last().map(|c| c.mask == 0).unwrap_or(false) {
        cells.pop();
    }
}

pub fn layout(nodes: &[Node]) -> Layout {
    let mut lanes: Vec<Option<Lane>> = Vec::new();
    let mut next_color: u8 = 0;
    let mut rows: Vec<Row> = Vec::with_capacity(nodes.len());
    let mut width = 0usize;
    let ncolors = 12u8;

    for node in nodes {
        let matching: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.as_ref().map(|l| l.target == node.id).unwrap_or(false))
            .map(|(i, _)| i)
            .collect();

        let (lane, color) = if let Some(&l) = matching.first() {
            let mut c = lanes[l].as_ref().unwrap().color;
            // The dashed "uncommitted" line ends at HEAD: HEAD's branch gets a real color.
            if c == COLOR_UNCOMMITTED && node.kind != NodeKind::Uncommitted {
                c = next_color;
                next_color = (next_color + 1) % ncolors;
            }
            (l, c)
        } else {
            let slot = lanes.iter().position(|l| l.is_none()).unwrap_or(lanes.len());
            if slot == lanes.len() {
                lanes.push(None);
            }
            let c = if node.kind == NodeKind::Uncommitted {
                COLOR_UNCOMMITTED
            } else {
                let c = next_color;
                next_color = (next_color + 1) % ncolors;
                c
            };
            (slot, c)
        };

        let mut compact: Vec<Cell> = Vec::new();
        ensure(&mut compact, lanes.len() * 2 + 1);

        // Lanes passing through untouched (compact row).
        for (j, l) in lanes.iter().enumerate() {
            if let Some(l) = l {
                if !matching.contains(&j) {
                    set(&mut compact, j, UP | DOWN, Some(l.color));
                }
            }
        }

        // Other lanes converging into this node: on the commit row (compact) and
        // on the previous transition row (spacious).
        for &j in matching.iter().skip(1) {
            let c = lanes[j].as_ref().unwrap().color;
            set(&mut compact, j, UP | LEFT, Some(c));
            hline(&mut compact, lane, j, c);
            if let Some(prev) = rows.last_mut() {
                ensure(&mut prev.trans, 2 * j + 1);
                prev.trans[2 * j].mask = (prev.trans[2 * j].mask & !DOWN) | UP | LEFT;
                prev.trans[2 * j].color = c;
                hline(&mut prev.trans, lane, j, c);
                set(&mut prev.trans, lane, RIGHT, None);
            }
            lanes[j] = None;
        }

        // Spacious commit row: node + straight lines.
        let mut node_row: Vec<Cell> = Vec::new();
        ensure(&mut node_row, lanes.len() * 2 + 1);
        for (j, l) in lanes.iter().enumerate() {
            if let Some(l) = l {
                if j != lane {
                    set(&mut node_row, j, UP | DOWN, Some(l.color));
                }
            }
        }

        // First parent continues in the node's lane.
        let mut freed: Vec<usize> = matching.iter().skip(1).copied().collect();
        match node.parents.first() {
            Some(p) => lanes[lane] = Some(Lane { target: p.clone(), color }),
            None => {
                lanes[lane] = None;
                freed.push(lane);
            }
        }
        let mid: Vec<Option<u8>> = lanes.iter().map(|l| l.as_ref().map(|l| l.color)).collect();

        // Additional parents branch off into new lanes (or join an existing one).
        let mut branches: Vec<(usize, u8, bool)> = vec![];
        for p in node.parents.iter().skip(1) {
            let existing = lanes.iter().position(|l| l.as_ref().map(|l| &l.target == p).unwrap_or(false));
            let (k, c, join) = match existing {
                Some(k) if k != lane => (k, lanes[k].as_ref().unwrap().color, true),
                _ => {
                    // Nearest free lane (right first), so merge lines stay short.
                    let k = (1..=lanes.len())
                        .flat_map(|d| [lane + d, lane.wrapping_sub(d)])
                        .find(|&k| k < lanes.len() && lanes[k].is_none() && !freed.contains(&k))
                        .unwrap_or_else(|| {
                            lanes.push(None);
                            lanes.len() - 1
                        });
                    let c = next_color;
                    next_color = (next_color + 1) % ncolors;
                    lanes[k] = Some(Lane { target: p.clone(), color: c });
                    (k, c, false)
                }
            };
            let side = if k > lane { LEFT } else { RIGHT };
            hline(&mut compact, lane, k, c);
            set(&mut compact, k, side | DOWN, if join { None } else { Some(c) });
            branches.push((k, c, join));
        }

        // Transition row below the commit (spacious): straight lines for every lane
        // that continues, plus this commit's branch-outs. Merges into the next
        // commit are added when that commit is processed.
        let mut trans: Vec<Cell> = Vec::new();
        ensure(&mut trans, lanes.len() * 2 + 1);
        for (j, l) in lanes.iter().enumerate() {
            if let Some(l) = l {
                let new = branches.iter().any(|(k, _, join)| *k == j && !join);
                set(&mut trans, j, if new { DOWN } else { UP | DOWN }, Some(l.color));
            }
        }
        for &(k, c, _) in &branches {
            let (side, back) = if k > lane { (LEFT, RIGHT) } else { (RIGHT, LEFT) };
            set(&mut trans, k, side, None);
            hline(&mut trans, lane, k, c);
            set(&mut trans, lane, back, None);
        }

        compact[2 * lane] = Cell { mask: 0, color };
        node_row[2 * lane] = Cell { mask: 0, color };

        while matches!(lanes.last(), Some(None)) {
            lanes.pop();
        }
        trim(&mut compact, 2 * lane + 1);
        trim(&mut node_row, 2 * lane + 1);
        width = width.max(compact.len().div_ceil(2)).max(lanes.len());
        let after = lanes.iter().map(|l| l.as_ref().map(|l| l.color)).collect();
        rows.push(Row { cells: compact, node: node_row, trans, lane, node_color: color, after, mid });
    }
    for r in &mut rows {
        trim(&mut r.trans, 0);
    }
    Layout { rows, width }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{Node, NodeKind};

    fn n(id: &str, parents: &[&str]) -> Node {
        Node {
            kind: NodeKind::Commit,
            id: id.into(),
            parents: parents.iter().map(|s| s.to_string()).collect(),
            author: String::new(),
            email: String::new(),
            time: 0,
            subject: String::new(),
            refs: vec![],
        }
    }

    fn render(l: &Layout) -> Vec<String> {
        l.rows
            .iter()
            .map(|r| {
                r.cells
                    .iter()
                    .enumerate()
                    .map(|(i, c)| if i == 2 * r.lane { '●' } else { glyph(c.mask, c.color) })
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn merge_and_branch() {
        // M merges F into A; F and A both come from B.
        let nodes = vec![n("M", &["A", "F"]), n("F", &["B"]), n("A", &["B"]), n("B", &[])];
        let l = layout(&nodes);
        let r = render(&l);
        assert_eq!(r, vec!["●─╮", "│ ●", "● │", "●─╯"]);
    }

    /// REVISOR_BENCH_REPO=/path cargo test --release bench -- --ignored --nocapture
    #[test]
    #[ignore]
    fn bench_layout() {
        let Ok(p) = std::env::var("REVISOR_BENCH_REPO") else { return };
        let t = std::time::Instant::now();
        let log = crate::git::load_log(std::path::Path::new(&p), &crate::git::LogOptions { max: 1_000_000, show_remotes: true, branch_filter: None }).unwrap();
        let t1 = t.elapsed();
        let l = layout(&log.nodes);
        println!("{} commits: git+parse {:?}, layout {:?}, width {}", log.nodes.len(), t1, t.elapsed() - t1, l.width);
    }

    fn render_spacious(l: &Layout) -> Vec<String> {
        let mut out = vec![];
        for r in &l.rows {
            out.push(r.node.iter().enumerate().map(|(i, c)| if i == 2 * r.lane { '●' } else { glyph(c.mask, c.color) }).collect::<String>().trim_end().to_string());
            out.push(r.trans.iter().map(|c| glyph(c.mask, c.color)).collect::<String>().trim_end().to_string());
        }
        out
    }

    #[test]
    fn spacious_merge() {
        let nodes = vec![n("M", &["A", "F"]), n("F", &["B"]), n("A", &["B"]), n("B", &[])];
        let r = render_spacious(&layout(&nodes));
        assert_eq!(r, vec!["●", "├─╮", "│ ●", "│ │", "● │", "├─╯", "●", ""]);
    }

    #[test]
    fn two_tips() {
        let nodes = vec![n("X", &["B"]), n("Y", &["B"]), n("B", &[])];
        let r = render(&layout(&nodes));
        assert_eq!(r, vec!["●", "│ ●", "●─╯"]);
    }
}
