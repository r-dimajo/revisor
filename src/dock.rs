//! Dockable layout: a tree of splits whose leaves are groups of tabbed views.
//!
//! Every view (Repositories, Source Control, Graph, Changes, Output, Explorer,
//! Search, Terminal, Agents) lives in at most one group. Views can be dragged by their
//! tab onto another group (stacked as a tab) or onto a group's edge (split), or
//! closed; a closed view remembers its group to come back there.

use ratatui::layout::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum View {
    Repos,
    Scm,
    Graph,
    Changes,
    Output,
    Explorer,
    Search,
    Terminal,
    Agents,
    /// Pull / merge requests of the repository's GitHub or GitLab.
    Pulls,
}

/// Every view, in menu order; Output (read only) opens by itself on errors.
pub const VIEWS: [View; 10] = [View::Repos, View::Scm, View::Graph, View::Changes, View::Pulls, View::Explorer, View::Search, View::Terminal, View::Agents, View::Output];

impl View {
    /// Position in `VIEWS`.
    pub fn index(self) -> usize {
        VIEWS.iter().position(|v| *v == self).unwrap_or(0)
    }

    /// Number shown in tabs and pressed to jump there (1-9), if it has one.
    pub fn title(self) -> &'static str {
        match self {
            View::Repos => "REPOSITORIES",
            View::Scm => "SOURCE CONTROL",
            View::Graph => "GIT GRAPH",
            View::Changes => "EDITOR",
            View::Output => "OUTPUT",
            View::Explorer => "EXPLORER",
            View::Search => "SEARCH",
            View::Terminal => "TERMINAL",
            View::Agents => "AGENTS",
            View::Pulls => "PULL REQUESTS",
        }
    }

    /// Short name for the bottom bar.
    pub fn short(self) -> &'static str {
        match self {
            View::Repos => "Repos",
            View::Scm => "Source",
            View::Graph => "Graph",
            View::Changes => "Editor",
            View::Output => "Output",
            View::Explorer => "Files",
            View::Search => "Search",
            View::Terminal => "Term",
            View::Agents => "Agents",
            View::Pulls => "PRs",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            View::Repos => "repos",
            View::Scm => "scm",
            View::Graph => "graph",
            View::Changes => "changes",
            View::Output => "output",
            View::Explorer => "explorer",
            View::Search => "search",
            View::Terminal => "terminal",
            View::Agents => "agents",
            View::Pulls => "pulls",
        }
    }

    pub fn from_key(s: &str) -> Option<View> {
        VIEWS.iter().copied().find(|v| v.key() == s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// Children side by side.
    Row,
    /// Children stacked top to bottom.
    Col,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Split { id: u32, dir: Dir, kids: Vec<(f32, Node)> },
    Group(Group),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: u32,
    pub tabs: Vec<View>,
    pub active: usize,
    /// Folded to one line (or a narrow column) in place, all its tabs with it.
    pub collapsed: bool,
}

impl Group {
    pub fn view(&self) -> View {
        self.tabs[self.active.min(self.tabs.len() - 1)]
    }
}

/// Where a dragged view lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drop {
    /// As a tab of this group.
    Tab(u32),
    /// Beside this group: Left, Right, Top, Bottom.
    Side(u32, Side),
    /// Along a screen edge, the full width or height (a new side or bottom bar).
    Edge(Side),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// A draggable border: between kids `k` and `k + 1` of split `id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Border {
    pub split: u32,
    pub k: usize,
    pub dir: Dir,
    /// The border line on screen: the first kid's right / bottom frame line.
    pub rect: Rect,
    /// The second kid's left / top frame line, next to it: draggable too.
    pub rect2: Rect,
    /// 1 when grabbed by `rect2`, so the border does not jump by a cell.
    pub grab: u16,
    /// The two kids' area, to turn a mouse position into sizes.
    pub span: Rect,
}

/// Result of laying the tree out on a screen area.
#[derive(Default, Clone)]
pub struct Placed {
    pub groups: Vec<(u32, Rect)>,
    pub borders: Vec<Border>,
    /// Collapsed groups, and the direction they fold along: Col = one row,
    /// Row = a narrow column.
    pub collapsed: Vec<(u32, Dir)>,
}

/// Size of a collapsed group: a framed line in a column, a framed narrow
/// column in a row.
pub const COLLAPSED_H: u16 = 3;
pub const COLLAPSED_W: u16 = 3;

impl Placed {
    pub fn group_at(&self, x: u16, y: u16) -> Option<(u32, Rect)> {
        self.groups.iter().copied().find(|(_, r)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom())
    }
}

/// Where a closed view was, by the views around it (group ids change).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    /// A tab of the group that holds this view.
    Tab(View),
    /// Its own group, on `side` of the one holding this view, taking `size`
    /// (a fraction) of their split.
    Beside(View, Side, f32),
}

#[derive(Clone, Debug)]
pub struct Dock {
    pub root: Node,
    next_id: u32,
    /// Where each closed view was, to reopen it there.
    home: Vec<(View, Spot)>,
    /// The left column while hidden (Ctrl+B), with its size.
    stash: Option<(f32, Node)>,
}

const MIN_W: u16 = 12;
const MIN_H: u16 = 3;

impl Default for Dock {
    fn default() -> Self {
        Dock::standard()
    }
}

impl Dock {
    /// The classic layout: repositories over source control on the left, the
    /// graph over changes and output in the middle, the coding agent on the right.
    pub fn standard() -> Dock {
        let g = |id, tabs: &[View]| Node::Group(Group { id, tabs: tabs.to_vec(), active: 0, collapsed: false });
        let root = Node::Split {
            id: 100,
            dir: Dir::Row,
            kids: vec![
                (0.24, Node::Split { id: 101, dir: Dir::Col, kids: vec![(0.30, g(1, &[View::Repos])), (0.70, g(2, &[View::Scm, View::Pulls, View::Explorer, View::Search]))] }),
                (0.48, Node::Split { id: 102, dir: Dir::Col, kids: vec![(0.62, g(3, &[View::Graph])), (0.38, g(4, &[View::Changes, View::Output, View::Terminal]))] }),
                (0.28, g(5, &[View::Agents])),
            ],
        };
        Dock { root, next_id: 200, home: vec![], stash: None }
    }

    /// Workspace tab: the files, the editor over a terminal, and the agent.
    pub fn workspace() -> Dock {
        let g = |id, tabs: &[View]| Node::Group(Group { id, tabs: tabs.to_vec(), active: 0, collapsed: false });
        let root = Node::Split {
            id: 100,
            dir: Dir::Row,
            kids: vec![
                (0.194, Node::Split { id: 101, dir: Dir::Col, kids: vec![(0.5, g(1, &[View::Repos, View::Search])), (0.5, g(2, &[View::Explorer]))] }),
                (0.453, Node::Split { id: 102, dir: Dir::Col, kids: vec![(0.75, g(3, &[View::Changes])), (0.25, g(4, &[View::Terminal]))] }),
                (0.353, g(5, &[View::Agents])),
            ],
        };
        Dock { root, next_id: 200, home: vec![], stash: None }
    }

    /// Changes tab: source control, a wide graph and the diff, over the output.
    pub fn changes() -> Dock {
        let g = |id, tabs: &[View], active| Node::Group(Group { id, tabs: tabs.to_vec(), active, collapsed: false });
        let top = Node::Split { id: 101, dir: Dir::Row, kids: vec![(0.178, g(1, &[View::Repos, View::Scm], 1)), (0.597, g(2, &[View::Graph], 0)), (0.225, g(3, &[View::Changes], 0))] };
        let root = Node::Split { id: 100, dir: Dir::Col, kids: vec![(0.95, top), (0.05, g(4, &[View::Output], 0))] };
        Dock { root, next_id: 200, home: vec![], stash: None }
    }

    /// Reviews tab: the pull requests beside their files.
    pub fn reviews() -> Dock {
        let g = |id, tabs: &[View]| Node::Group(Group { id, tabs: tabs.to_vec(), active: 0, collapsed: false });
        let root = Node::Split { id: 100, dir: Dir::Row, kids: vec![(0.18, g(1, &[View::Repos])), (0.333, g(2, &[View::Pulls])), (0.487, g(3, &[View::Changes]))] };
        Dock { root, next_id: 200, home: vec![], stash: None }
    }

    /// A new tab: the repositories and an editor, to fill as you like.
    pub fn minimal() -> Dock {
        let g = |id, tabs: &[View]| Node::Group(Group { id, tabs: tabs.to_vec(), active: 0, collapsed: false });
        let root = Node::Split { id: 100, dir: Dir::Row, kids: vec![(0.2, g(1, &[View::Repos])), (0.8, g(2, &[View::Changes]))] };
        Dock { root, next_id: 200, home: vec![], stash: None }
    }

    /// Every tab has the repositories: put them back on the left if missing.
    pub fn ensure_repos(&mut self) {
        if !self.has(View::Repos) {
            self.move_to(View::Repos, Drop::Edge(Side::Left));
            if let Node::Split { kids, .. } = &mut self.root {
                if kids.len() >= 2 {
                    let total: f32 = kids.iter().map(|k| k.0).sum();
                    let rest: f32 = kids[1..].iter().map(|k| k.0).sum();
                    kids[0].0 = total * 0.18;
                    for k in &mut kids[1..] {
                        k.0 = k.0 / rest * total * 0.82;
                    }
                }
            }
        }
    }

    fn fresh_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    // --- queries ---------------------------------------------------------------

    pub fn groups(&self) -> Vec<&Group> {
        fn walk<'a>(n: &'a Node, out: &mut Vec<&'a Group>) {
            match n {
                Node::Group(g) => out.push(g),
                Node::Split { kids, .. } => kids.iter().for_each(|(_, k)| walk(k, out)),
            }
        }
        let mut out = vec![];
        walk(&self.root, &mut out);
        out
    }

    fn groups_mut(&mut self) -> Vec<&mut Group> {
        fn walk<'a>(n: &'a mut Node, out: &mut Vec<&'a mut Group>) {
            match n {
                Node::Group(g) => out.push(g),
                Node::Split { kids, .. } => kids.iter_mut().for_each(|(_, k)| walk(k, out)),
            }
        }
        let mut out = vec![];
        walk(&mut self.root, &mut out);
        out
    }

    pub fn group(&self, id: u32) -> Option<&Group> {
        self.groups().into_iter().find(|g| g.id == id)
    }

    fn group_mut(&mut self, id: u32) -> Option<&mut Group> {
        self.groups_mut().into_iter().find(|g| g.id == id)
    }

    /// The group holding a view (shown or as a background tab).
    pub fn group_of(&self, v: View) -> Option<&Group> {
        self.groups().into_iter().find(|g| g.tabs.contains(&v))
    }

    /// The view is in the layout (maybe behind another tab).
    pub fn has(&self, v: View) -> bool {
        self.group_of(v).is_some()
    }

    /// The view is on screen: the active tab of its group, which is not folded.
    pub fn shown(&self, v: View) -> bool {
        self.group_of(v).is_some_and(|g| g.view() == v && !g.collapsed)
    }

    /// Views on screen, in tree order.
    pub fn shown_views(&self) -> Vec<View> {
        self.groups().iter().map(|g| g.view()).collect()
    }

    // --- layout ----------------------------------------------------------------

    pub fn place(&self, area: Rect) -> Placed {
        let mut p = Placed::default();
        place(&self.root, area, &mut p);
        p
    }

    // --- changes ---------------------------------------------------------------

    /// Make `v` the active tab of its group (opening the group if it was
    /// collapsed). False if it is not in the layout.
    pub fn activate(&mut self, v: View) -> bool {
        for g in self.groups_mut() {
            if let Some(k) = g.tabs.iter().position(|t| *t == v) {
                g.active = k;
                g.collapsed = false;
                return true;
            }
        }
        false
    }

    /// Fold or unfold group `gid` in place. A group alone on screen (not in a
    /// split) cannot fold, nor the last unfolded one of its split.
    pub fn toggle_collapse(&mut self, gid: u32) -> bool {
        if self.group(gid).is_some_and(|g| g.collapsed) {
            self.group_mut(gid).expect("group").collapsed = false;
            return true;
        }
        let Some(siblings) = siblings_of(&self.root, gid) else { return false };
        // Something in the split must stay open to take the room.
        if !siblings.iter().any(|n| !matches!(n, Node::Group(g) if g.collapsed || g.id == gid)) {
            return false;
        }
        self.group_mut(gid).expect("group").collapsed = true;
        true
    }

    /// Take a view out of the layout (closing its group if it was alone).
    /// Returns false when it is the last view on screen.
    pub fn close(&mut self, v: View) -> bool {
        let Some(g) = self.group_of(v) else { return true };
        if self.groups().len() == 1 && g.tabs.len() == 1 {
            return false;
        }
        let spot = match g.tabs.iter().find(|t| **t != v) {
            Some(t) => Some(Spot::Tab(*t)),
            None => spot_of(&self.root, g.id),
        };
        if let Some(spot) = spot {
            self.home.retain(|(h, _)| *h != v);
            self.home.push((v, spot));
        }
        self.take(v);
        true
    }

    /// Remove `v` from its group without remembering anything.
    fn take(&mut self, v: View) {
        let Some(gid) = self.group_of(v).map(|g| g.id) else { return };
        let g = self.group_mut(gid).expect("group");
        let k = g.tabs.iter().position(|t| *t == v).expect("tab");
        g.tabs.remove(k);
        if g.active >= k && g.active > 0 {
            g.active -= 1;
        }
        if g.tabs.is_empty() {
            remove_node(&mut self.root, gid);
            normalize(&mut self.root);
        }
    }

    /// Bring a view back: into the group it was closed from, else next to
    /// `near` (the focused group), else the first group.
    pub fn open(&mut self, v: View, near: Option<u32>) {
        if self.activate(v) {
            return;
        }
        let home = self.home.iter().find(|(h, _)| *h == v).map(|(_, s)| *s);
        match home {
            Some(Spot::Tab(t)) if self.has(t) => {
                let gid = self.group_of(t).expect("group").id;
                let g = self.group_mut(gid).expect("group");
                g.tabs.push(v);
                g.active = g.tabs.len() - 1;
                return;
            }
            Some(Spot::Beside(t, side, size)) if self.has(t) => {
                let id = self.fresh_id();
                let new = Node::Group(Group { id, tabs: vec![v], active: 0, collapsed: false });
                let (dir, before) = side_dir(side);
                if let Err(new) = insert_near(&mut self.root, t, dir, before, size, new) {
                    let gid = self.group_of(t).expect("group").id;
                    let sid = self.fresh_id();
                    split_beside(&mut self.root, gid, side, new, sid);
                    resize_kid(&mut self.root, id, size);
                }
                normalize(&mut self.root);
                return;
            }
            _ => {}
        }
        let target = default_home(v).and_then(|d| self.group_of(d).map(|g| g.id)).or(near).or_else(|| self.groups().first().map(|g| g.id));
        let Some(t) = target else { return };
        let g = self.group_mut(t).expect("group");
        g.tabs.push(v);
        g.active = g.tabs.len() - 1;
    }

    /// Move a view to a drop target.
    pub fn move_to(&mut self, v: View, to: Drop) {
        // Dropping a lone view on its own group changes nothing.
        let src = self.group_of(v).map(|g| (g.id, g.tabs.len()));
        match to {
            Drop::Tab(gid) if src.map(|s| s.0) == Some(gid) => {
                self.activate(v);
                return;
            }
            Drop::Side(gid, _) if src == Some((gid, 1)) => return,
            _ => {}
        }
        if self.groups().len() == 1 && src.is_some_and(|s| s.1 == 1) {
            return;
        }
        self.take(v);
        match to {
            Drop::Tab(gid) => match self.group_mut(gid) {
                Some(g) => {
                    g.tabs.push(v);
                    g.active = g.tabs.len() - 1;
                }
                None => self.open(v, None),
            },
            Drop::Side(gid, side) => {
                let id = self.fresh_id();
                let sid = self.fresh_id();
                let new = Node::Group(Group { id, tabs: vec![v], active: 0, collapsed: false });
                if !split_beside(&mut self.root, gid, side, new.clone(), sid) {
                    self.open(v, None);
                }
            }
            Drop::Edge(side) => {
                let id = self.fresh_id();
                let sid = self.fresh_id();
                let new = Node::Group(Group { id, tabs: vec![v], active: 0, collapsed: false });
                let old = std::mem::replace(&mut self.root, Node::Group(Group { id: 0, tabs: vec![], active: 0, collapsed: false }));
                let (dir, first) = side_dir(side);
                let size = if dir == Dir::Row { 0.25 } else { 0.3 };
                let kids = if first { vec![(size, new), (1.0 - size, old)] } else { vec![(1.0 - size, old), (size, new)] };
                self.root = Node::Split { id: sid, dir, kids };
                normalize(&mut self.root);
            }
        }
    }

    /// Hide the left column (the first kid of a side-by-side root), or bring it
    /// back. False when there is nothing to hide.
    pub fn toggle_side(&mut self) -> bool {
        if let Some((size, node)) = self.stash.take() {
            match &mut self.root {
                Node::Split { dir: Dir::Row, kids, .. } => kids.insert(0, (size, node)),
                _ => {
                    let old = std::mem::replace(&mut self.root, Node::Group(Group { id: 0, tabs: vec![], active: 0, collapsed: false }));
                    let id = self.fresh_id();
                    self.root = Node::Split { id, dir: Dir::Row, kids: vec![(size, node), (1.0 - size, old)] };
                }
            }
            // A view opened meanwhile may now be twice in the layout: keep the visible copy.
            let mut seen = vec![];
            dedup(&mut self.root, &mut seen);
            normalize(&mut self.root);
            return true;
        }
        let Node::Split { dir: Dir::Row, kids, .. } = &mut self.root else { return false };
        if kids.len() < 2 {
            return false;
        }
        let total: f32 = kids.iter().map(|(s, _)| *s).sum();
        let (s, node) = kids.remove(0);
        self.stash = Some((s / total, node));
        normalize(&mut self.root);
        true
    }

    /// Set the sizes around a border from a mouse position.
    pub fn drag_border(&mut self, b: &Border, x: u16, y: u16) {
        let (pos, start, len) = match b.dir {
            Dir::Row => (x, b.span.x, b.span.width),
            Dir::Col => (y, b.span.y, b.span.height),
        };
        if len < 2 {
            return;
        }
        let frac = ((pos.saturating_sub(start + b.grab) + 1) as f32 / len as f32).clamp(0.05, 0.95);
        if let Some(Node::Split { kids, .. }) = find_split(&mut self.root, b.split) {
            if b.k + 1 < kids.len() {
                let total = kids[b.k].0 + kids[b.k + 1].0;
                kids[b.k].0 = total * frac;
                kids[b.k + 1].0 = total * (1.0 - frac);
            }
        }
    }

    /// Grow (d > 0) or shrink the group holding `v`, along `dir`.
    pub fn grow(&mut self, v: View, dir: Dir, d: f32) {
        let Some(gid) = self.group_of(v).map(|g| g.id) else { return };
        grow_in(&mut self.root, gid, dir, d);
    }

    // --- persistence -----------------------------------------------------------

    pub fn to_toml(&self) -> toml::Value {
        fn node(n: &Node) -> toml::Value {
            let mut t = toml::Table::new();
            match n {
                Node::Group(g) => {
                    t.insert("tabs".into(), toml::Value::Array(g.tabs.iter().map(|v| toml::Value::String(v.key().into())).collect()));
                    t.insert("active".into(), toml::Value::Integer(g.active as i64));
                    if g.collapsed {
                        t.insert("collapsed".into(), toml::Value::Boolean(true));
                    }
                }
                Node::Split { dir, kids, .. } => {
                    t.insert("split".into(), toml::Value::String(if *dir == Dir::Row { "row" } else { "column" }.into()));
                    t.insert("sizes".into(), toml::Value::Array(kids.iter().map(|(s, _)| toml::Value::Float((*s as f64 * 1000.0).round() / 1000.0)).collect()));
                    t.insert("kids".into(), toml::Value::Array(kids.iter().map(|(_, k)| node(k)).collect()));
                }
            }
            toml::Value::Table(t)
        }
        let mut v = node(&self.root);
        let closed: Vec<toml::Value> = self
            .home
            .iter()
            .filter(|(h, _)| !self.has(*h))
            .map(|(h, s)| {
                let mut t = toml::Table::new();
                t.insert("view".into(), toml::Value::String(h.key().into()));
                let (near, how, size) = match s {
                    Spot::Tab(n) => (*n, "tab", 0.0),
                    Spot::Beside(n, side, size) => (*n, side_key(*side), *size),
                };
                t.insert("near".into(), toml::Value::String(near.key().into()));
                t.insert("at".into(), toml::Value::String(how.into()));
                if how != "tab" {
                    t.insert("size".into(), toml::Value::Float((size as f64 * 1000.0).round() / 1000.0));
                }
                toml::Value::Table(t)
            })
            .collect();
        if let (false, toml::Value::Table(t)) = (closed.is_empty(), &mut v) {
            t.insert("closed".into(), toml::Value::Array(closed));
        }
        v
    }

    pub fn from_toml(v: &toml::Value) -> Option<Dock> {
        let mut d = Dock { root: Node::Group(Group { id: 0, tabs: vec![], active: 0, collapsed: false }), next_id: 0, home: vec![], stash: None };
        fn node(v: &toml::Value, d: &mut Dock, seen: &mut Vec<View>, depth: usize) -> Option<Node> {
            let t = v.as_table()?;
            if depth > 12 {
                return None;
            }
            if let Some(tabs) = t.get("tabs").and_then(|x| x.as_array()) {
                let tabs: Vec<View> = tabs.iter().filter_map(|x| x.as_str().and_then(View::from_key)).filter(|v| !seen.contains(v)).collect();
                if tabs.is_empty() {
                    return None;
                }
                seen.extend(&tabs);
                let active = t.get("active").and_then(|x| x.as_integer()).unwrap_or(0).clamp(0, tabs.len() as i64 - 1) as usize;
                let collapsed = t.get("collapsed").and_then(|x| x.as_bool()).unwrap_or(false);
                return Some(Node::Group(Group { id: d.fresh_id(), tabs, active, collapsed }));
            }
            let dir = if t.get("split")?.as_str()? == "row" { Dir::Row } else { Dir::Col };
            let sizes = t.get("sizes").and_then(|x| x.as_array()).cloned().unwrap_or_default();
            let kids: Vec<(f32, Node)> = t
                .get("kids")?
                .as_array()?
                .iter()
                .enumerate()
                .filter_map(|(k, kv)| {
                    let s = sizes.get(k).and_then(|x| x.as_float().or_else(|| x.as_integer().map(|i| i as f64))).unwrap_or(1.0) as f32;
                    node(kv, d, seen, depth + 1).map(|n| (s.max(0.02), n))
                })
                .collect();
            if kids.is_empty() {
                return None;
            }
            Some(Node::Split { id: d.fresh_id(), dir, kids })
        }
        let mut seen = vec![];
        d.root = node(v, &mut d, &mut seen, 0)?;
        for c in v.get("closed").and_then(|x| x.as_array()).into_iter().flatten() {
            let get = |k: &str| c.get(k).and_then(|x| x.as_str());
            let (Some(view), Some(near)) = (get("view").and_then(View::from_key), get("near").and_then(View::from_key)) else { continue };
            let size = c.get("size").and_then(|x| x.as_float()).unwrap_or(0.5).clamp(0.05, 0.95) as f32;
            let spot = match get("at") {
                Some("tab") => Spot::Tab(near),
                Some(s) => match side_from_key(s) {
                    Some(side) => Spot::Beside(near, side, size),
                    None => continue,
                },
                None => continue,
            };
            if !d.has(view) {
                d.home.push((view, spot));
            }
        }
        normalize(&mut d.root);
        d.next_id += 1000;
        Some(d)
    }
}

/// Where a view goes back by default when it was never placed.
fn default_home(v: View) -> Option<View> {
    Some(match v {
        View::Repos | View::Explorer | View::Search => View::Scm,
        View::Scm => View::Explorer,
        View::Graph | View::Output => View::Changes,
        View::Changes | View::Terminal => View::Output,
        View::Agents => View::Graph,
        View::Pulls => View::Scm,
    })
}

fn side_key(s: Side) -> &'static str {
    match s {
        Side::Left => "left",
        Side::Right => "right",
        Side::Top => "top",
        Side::Bottom => "bottom",
    }
}

fn side_from_key(s: &str) -> Option<Side> {
    Some(match s {
        "left" => Side::Left,
        "right" => Side::Right,
        "top" => Side::Top,
        "bottom" => Side::Bottom,
        _ => return None,
    })
}

fn holds(n: &Node, v: View) -> bool {
    match n {
        Node::Group(g) => g.tabs.contains(&v),
        Node::Split { kids, .. } => kids.iter().any(|(_, k)| holds(k, v)),
    }
}

fn first_view(n: &Node) -> Option<View> {
    match n {
        Node::Group(g) => g.tabs.first().copied(),
        Node::Split { kids, .. } => kids.iter().find_map(|(_, k)| first_view(k)),
    }
}

/// Where group `gid` sits: beside a neighbour in its split, with its share.
fn spot_of(n: &Node, gid: u32) -> Option<Spot> {
    let Node::Split { dir, kids, .. } = n else { return None };
    if let Some(k) = kids.iter().position(|(_, c)| matches!(c, Node::Group(g) if g.id == gid)) {
        let total: f32 = kids.iter().map(|(s, _)| *s).sum::<f32>().max(0.0001);
        let size = kids[k].0 / total;
        // Prefer the next neighbour (we were before it), else the previous one.
        let (near, before) = match kids.get(k + 1) {
            Some((_, c)) => (first_view(c)?, true),
            None => (first_view(&kids.get(k.checked_sub(1)?)?.1)?, false),
        };
        let side = match (dir, before) {
            (Dir::Row, true) => Side::Left,
            (Dir::Row, false) => Side::Right,
            (Dir::Col, true) => Side::Top,
            (Dir::Col, false) => Side::Bottom,
        };
        return Some(Spot::Beside(near, side, size));
    }
    kids.iter().find_map(|(_, c)| spot_of(c, gid))
}

/// Insert `new` into the deepest split along `dir` that holds `near`, next to
/// the kid holding it, taking the fraction `size`. Gives `new` back if there
/// is no such split.
fn insert_near(n: &mut Node, near: View, dir: Dir, before: bool, size: f32, new: Node) -> Result<(), Node> {
    let Node::Split { dir: d, kids, .. } = n else { return Err(new) };
    let Some(k) = kids.iter().position(|(_, c)| holds(c, near)) else { return Err(new) };
    let new = match insert_near(&mut kids[k].1, near, dir, before, size, new) {
        Ok(()) => return Ok(()),
        Err(new) => new,
    };
    if *d != dir {
        return Err(new);
    }
    let total: f32 = kids.iter().map(|(s, _)| *s).sum();
    let size = size.clamp(0.05, 0.95);
    let s = total * size / (1.0 - size);
    kids.insert(if before { k } else { k + 1 }, (s, new));
    Ok(())
}

/// Give group `gid` the fraction `size` of its parent split.
fn resize_kid(n: &mut Node, gid: u32, size: f32) -> bool {
    let Node::Split { kids, .. } = n else { return false };
    if let Some(k) = kids.iter().position(|(_, c)| matches!(c, Node::Group(g) if g.id == gid)) {
        let others: f32 = kids.iter().enumerate().filter(|(j, _)| *j != k).map(|(_, (s, _))| *s).sum();
        let size = size.clamp(0.05, 0.95);
        kids[k].0 = others * size / (1.0 - size);
        return true;
    }
    kids.iter_mut().any(|(_, c)| resize_kid(c, gid, size))
}

fn side_dir(s: Side) -> (Dir, bool) {
    match s {
        Side::Left => (Dir::Row, true),
        Side::Right => (Dir::Row, false),
        Side::Top => (Dir::Col, true),
        Side::Bottom => (Dir::Col, false),
    }
}

fn place(n: &Node, r: Rect, p: &mut Placed) {
    match n {
        Node::Group(g) => p.groups.push((g.id, r)),
        Node::Split { id, dir, kids } => {
            let len = if *dir == Dir::Row { r.width } else { r.height };
            let min = if *dir == Dir::Row { MIN_W } else { MIN_H };
            // Collapsed groups take a fixed size; the others share the rest.
            let fixed = if *dir == Dir::Row { COLLAPSED_W } else { COLLAPSED_H };
            let folded: Vec<bool> = kids.iter().map(|(_, k)| matches!(k, Node::Group(g) if g.collapsed)).collect();
            for (k, (_, kid)) in kids.iter().enumerate() {
                if let (true, Node::Group(g)) = (folded[k], kid) {
                    p.collapsed.push((g.id, *dir));
                }
            }
            let open = folded.iter().filter(|f| !**f).count() as u16;
            let room = len.saturating_sub(fixed * (kids.len() as u16 - open));
            let total: f32 = kids.iter().zip(&folded).filter(|(_, f)| !**f).map(|((s, _), _)| *s).sum::<f32>().max(0.0001);
            // Sizes in cells: proportional, each at least `min` when there is room.
            let mut cells: Vec<u16> = kids.iter().zip(&folded).map(|((s, _), f)| if *f { fixed } else { ((s / total) * room as f32).round() as u16 }).collect();
            if room >= min * open {
                for (c, f) in cells.iter_mut().zip(&folded) {
                    if !*f {
                        *c = (*c).max(min);
                    }
                }
            }
            // Make them add up exactly: the biggest open kid absorbs the difference.
            let sum: i32 = cells.iter().map(|c| *c as i32).sum();
            if let Some(big) = (0..cells.len()).filter(|k| !folded[*k]).max_by_key(|k| cells[*k]).or(cells.len().checked_sub(1)) {
                cells[big] = (cells[big] as i32 + len as i32 - sum).max(0) as u16;
            }
            let mut off = 0u16;
            let mut rects = vec![];
            for (k, (_, kid)) in kids.iter().enumerate() {
                let c = cells[k].min(len.saturating_sub(off));
                let kr = if *dir == Dir::Row { Rect { x: r.x + off, width: c, ..r } } else { Rect { y: r.y + off, height: c, ..r } };
                rects.push(kr);
                place(kid, kr, p);
                off += c;
            }
            for k in 0..rects.len().saturating_sub(1) {
                let (a, b) = (rects[k], rects[k + 1]);
                // No dragging next to a collapsed group: it has a fixed size.
                if a.area() == 0 || b.area() == 0 || folded[k] || folded[k + 1] {
                    continue;
                }
                // The last column / row of the first kid: its right or bottom frame line.
                let rect = if *dir == Dir::Row { Rect { x: a.right() - 1, width: 1, ..a } } else { Rect { y: a.bottom() - 1, height: 1, ..a } };
                let rect2 = if *dir == Dir::Row { Rect { width: 1, ..b } } else { Rect { height: 1, ..b } };
                p.borders.push(Border { split: *id, k, dir: *dir, rect, rect2, grab: 0, span: a.union(b) });
            }
        }
    }
}

/// The kids of the split that holds group `gid` (None at the top).
fn siblings_of(n: &Node, gid: u32) -> Option<Vec<&Node>> {
    if let Node::Split { kids, .. } = n {
        if kids.iter().any(|(_, c)| matches!(c, Node::Group(g) if g.id == gid)) {
            return Some(kids.iter().map(|(_, c)| c).collect());
        }
        return kids.iter().find_map(|(_, c)| siblings_of(c, gid));
    }
    None
}

/// Remove the group `gid` from the tree (its parent keeps the other kids).
fn remove_node(n: &mut Node, gid: u32) -> bool {
    if let Node::Split { kids, .. } = n {
        if let Some(k) = kids.iter().position(|(_, c)| matches!(c, Node::Group(g) if g.id == gid)) {
            kids.remove(k);
            return true;
        }
        return kids.iter_mut().any(|(_, c)| remove_node(c, gid));
    }
    false
}

/// Collapse single-kid splits and nested splits of the same direction.
fn normalize(n: &mut Node) {
    if let Node::Split { dir, kids, .. } = n {
        for (_, k) in kids.iter_mut() {
            normalize(k);
        }
        let d = *dir;
        let mut flat = vec![];
        for (s, k) in kids.drain(..) {
            match k {
                Node::Split { dir: kd, kids: kk, .. } if kd == d => {
                    let t: f32 = kk.iter().map(|(x, _)| *x).sum::<f32>().max(0.0001);
                    flat.extend(kk.into_iter().map(|(x, c)| (s * x / t, c)));
                }
                Node::Split { ref kids, .. } if kids.is_empty() => {}
                other => flat.push((s, other)),
            }
        }
        *kids = flat;
        if kids.len() == 1 {
            let (_, only) = kids.pop().expect("kid");
            *n = only;
        }
    }
}

/// Put `new` beside group `gid` on `side`.
fn split_beside(n: &mut Node, gid: u32, side: Side, new: Node, sid: u32) -> bool {
    let (dir, first) = side_dir(side);
    match n {
        Node::Group(g) if g.id == gid => {
            let old = std::mem::replace(n, Node::Group(Group { id: 0, tabs: vec![], active: 0, collapsed: false }));
            let kids = if first { vec![(0.5, new), (0.5, old)] } else { vec![(0.5, old), (0.5, new)] };
            *n = Node::Split { id: sid, dir, kids };
            true
        }
        Node::Group(_) => false,
        Node::Split { dir: d, kids, .. } => {
            // Same direction: become a sibling, sharing the target's size.
            if *d == dir {
                if let Some(k) = kids.iter().position(|(_, c)| matches!(c, Node::Group(g) if g.id == gid)) {
                    let half = kids[k].0 / 2.0;
                    kids[k].0 = half;
                    kids.insert(if first { k } else { k + 1 }, (half, new));
                    return true;
                }
            }
            for (_, c) in kids.iter_mut() {
                if split_beside(c, gid, side, new.clone(), sid) {
                    return true;
                }
            }
            false
        }
    }
}

/// Drop views already seen earlier in the tree (and groups left empty).
fn dedup(n: &mut Node, seen: &mut Vec<View>) {
    match n {
        Node::Group(g) => {
            g.tabs.retain(|v| !seen.contains(v));
            seen.extend(&g.tabs);
            g.active = g.active.min(g.tabs.len().saturating_sub(1));
        }
        Node::Split { kids, .. } => {
            for (_, k) in kids.iter_mut() {
                dedup(k, seen);
            }
            kids.retain(|(_, k)| !matches!(k, Node::Group(g) if g.tabs.is_empty()));
        }
    }
}

fn find_split(n: &mut Node, id: u32) -> Option<&mut Node> {
    match n {
        Node::Split { id: i, .. } if *i == id => Some(n),
        Node::Split { kids, .. } => kids.iter_mut().find_map(|(_, c)| find_split(c, id)),
        Node::Group(_) => None,
    }
}

fn contains(n: &Node, gid: u32) -> bool {
    match n {
        Node::Group(g) => g.id == gid,
        Node::Split { kids, .. } => kids.iter().any(|(_, c)| contains(c, gid)),
    }
}

/// Grow the kid holding `gid` in the nearest split of direction `dir`.
fn grow_in(n: &mut Node, gid: u32, dir: Dir, d: f32) -> bool {
    let Node::Split { dir: sd, kids, .. } = n else { return false };
    let Some(k) = kids.iter().position(|(_, c)| contains(c, gid)) else { return false };
    if grow_in(&mut kids[k].1, gid, dir, d) {
        return true;
    }
    if *sd != dir || kids.len() < 2 {
        return false;
    }
    let total: f32 = kids.iter().map(|(s, _)| *s).sum();
    let share = (kids[k].0 / total + d).clamp(0.08, 0.92);
    let rest_old = total - kids[k].0;
    let rest_new = total * (1.0 - share);
    for (j, (s, _)) in kids.iter_mut().enumerate() {
        if j == k {
            *s = total * share;
        } else if rest_old > 0.0 {
            *s *= rest_new / rest_old;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect { x: 0, y: 0, width: 120, height: 40 }
    }

    #[test]
    fn standard_layout_places_five_groups() {
        let d = Dock::standard();
        let p = d.place(area());
        assert_eq!(p.groups.len(), 5);
        assert_eq!(d.shown_views(), vec![View::Repos, View::Scm, View::Graph, View::Changes, View::Agents]);
        // Groups tile the area.
        let cells: u32 = p.groups.iter().map(|(_, r)| r.area()).sum();
        assert_eq!(cells, area().area());
        assert_eq!(p.borders.len(), 4);
    }

    #[test]
    fn close_and_reopen_where_it_was() {
        let mut d = Dock::standard();
        assert!(d.close(View::Agents));
        assert!(d.close(View::Graph));
        assert!(!d.has(View::Graph));
        // The right column is now just the changes group.
        assert_eq!(d.place(area()).groups.len(), 3);
        let before = Dock::standard().place(area());
        d.open(View::Graph, None);
        // Graph had its own group, which is gone: it comes back as its own
        // group, above the changes, with the same height.
        assert!(d.shown(View::Graph));
        assert_eq!(d.group_of(View::Graph).unwrap().tabs, vec![View::Graph]);
        let rect = |p: &Placed, d: &Dock, v| p.groups.iter().find(|(g, _)| d.group(*g).unwrap().tabs.contains(&v)).unwrap().1;
        let now = d.place(area());
        let std = Dock::standard();
        assert_eq!(rect(&now, &d, View::Graph).height, rect(&before, &std, View::Graph).height);
        assert_eq!(rect(&now, &d, View::Graph).y, rect(&before, &std, View::Graph).y);
        // It is remembered across a restart too.
        d.close(View::Graph);
        let mut saved = Dock::from_toml(&d.to_toml()).unwrap();
        saved.open(View::Graph, None);
        assert_eq!(saved.group_of(View::Graph).unwrap().tabs, vec![View::Graph]);
        // Closing a tab of a group and reopening puts it back in that group.
        d.close(View::Output);
        d.open(View::Output, None);
        assert!(d.group_of(View::Output).unwrap().tabs.contains(&View::Changes));
    }

    #[test]
    fn the_last_view_stays() {
        let mut d = Dock::standard();
        for v in VIEWS {
            d.close(v);
        }
        assert_eq!(d.groups().len(), 1);
        assert_eq!(d.groups()[0].tabs.len(), 1);
    }

    #[test]
    fn drag_to_tab_side_and_edge() {
        let mut d = Dock::standard();
        let changes = d.group_of(View::Changes).unwrap().id;
        // Graph onto the changes group: a tab.
        d.move_to(View::Graph, Drop::Tab(changes));
        assert_eq!(d.group_of(View::Graph).unwrap().id, changes);
        // Its old group is gone (Agents has a column of its own).
        assert_eq!(d.groups().len(), 4);
        // Changes to the right of the group it was in: a new column.
        d.move_to(View::Changes, Drop::Side(changes, Side::Right));
        let p = d.place(area());
        let rg = |v| p.groups.iter().find(|(g, _)| *g == d.group_of(v).unwrap().id).unwrap().1;
        assert!(rg(View::Changes).x > rg(View::Graph).x);
        assert_eq!(rg(View::Changes).y, rg(View::Graph).y);
        // Output along the bottom edge: full width.
        d.move_to(View::Output, Drop::Edge(Side::Bottom));
        let p = d.place(area());
        let out = p.groups.iter().find(|(g, _)| *g == d.group_of(View::Output).unwrap().id).unwrap().1;
        assert_eq!(out.width, 120);
        assert_eq!(out.bottom(), 40);
    }

    #[test]
    fn side_bar_hides_and_comes_back() {
        let mut d = Dock::standard();
        assert!(d.toggle_side());
        assert!(!d.has(View::Repos) && !d.has(View::Scm));
        assert_eq!(d.place(area()).groups.len(), 3);
        assert!(d.toggle_side());
        assert!(d.shown(View::Repos) && d.shown(View::Scm));
        assert_eq!(d.place(area()).groups.len(), 5);
    }

    #[test]
    fn saved_and_loaded() {
        let mut d = Dock::standard();
        d.move_to(View::Terminal, Drop::Edge(Side::Bottom));
        d.close(View::Graph);
        let t = d.to_toml();
        let back = Dock::from_toml(&t).unwrap();
        assert_eq!(back.to_toml(), t);
        assert!(!back.has(View::Graph));
        // Garbage gives None, not a broken tree.
        assert!(Dock::from_toml(&toml::Value::String("x".into())).is_none());
    }

    #[test]
    fn border_drag_and_grow() {
        let mut d = Dock::standard();
        let p = d.place(area());
        let b = p.borders.iter().find(|b| b.dir == Dir::Row).copied().unwrap();
        d.drag_border(&b, 60, 5);
        let p = d.place(area());
        let repos = p.groups.iter().find(|(g, _)| *g == d.group_of(View::Repos).unwrap().id).unwrap().1;
        assert_eq!(repos.width, 61);
        d.grow(View::Graph, Dir::Col, 0.1);
        let p2 = d.place(area());
        let gh = |p: &Placed| p.groups.iter().find(|(g, _)| *g == d.group_of(View::Graph).unwrap().id).unwrap().1.height;
        assert!(gh(&p2) > gh(&p));
    }

    #[test]
    fn tab_layouts_have_the_repositories() {
        for d in [Dock::workspace(), Dock::changes(), Dock::reviews(), Dock::minimal()] {
            assert!(d.has(View::Repos));
            assert!(d.has(View::Changes));
        }
        assert!(Dock::workspace().shown(View::Repos) && Dock::workspace().shown(View::Terminal));
        assert!(Dock::changes().shown(View::Scm));
        let mut d = Dock::from_toml(&Dock::changes().to_toml()).unwrap();
        d.close(View::Repos);
        assert!(!d.has(View::Repos));
        d.ensure_repos();
        assert!(d.has(View::Repos));
        let p = d.place(area());
        let repos = d.group_of(View::Repos).unwrap().id;
        let r = p.groups.iter().find(|(g, _)| *g == repos).unwrap().1;
        assert_eq!(r.x, 0);
    }

    #[test]
    fn collapse_in_place() {
        let mut d = Dock::standard();
        let graph = d.group_of(View::Graph).unwrap().id;
        let changes = d.group_of(View::Changes).unwrap().id;
        assert!(d.toggle_collapse(graph));
        let p = d.place(area());
        let r = p.groups.iter().find(|(g, _)| *g == graph).unwrap().1;
        assert_eq!(r.height, COLLAPSED_H);
        // The group below takes the room; the tiling stays exact.
        let below = p.groups.iter().find(|(g, _)| *g == changes).unwrap().1;
        assert_eq!(below.y, r.bottom());
        let cells: u32 = p.groups.iter().map(|(_, r)| r.area()).sum();
        assert_eq!(cells, area().area());
        // The last open group of a split cannot fold too.
        assert!(!d.toggle_collapse(changes));
        // Showing one of its views opens it again; it is saved.
        let saved = Dock::from_toml(&d.to_toml()).unwrap();
        assert!(saved.group_of(View::Graph).unwrap().collapsed);
        d.activate(View::Graph);
        assert!(!d.group(graph).unwrap().collapsed);
    }
}