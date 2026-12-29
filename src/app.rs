//! Application state, background jobs, git actions and input handling.

use crate::git::{self, DetailFile, Details, DiffTarget, FileEntry, Group, LogData, LogOptions, Node, NodeKind, RefKind, RepoState, Status};
use crate::graph::{self, Layout};
use crate::editor::{Doc, Editor, Rev};
use crate::widgets::{Dialog, Field, Menu, MenuItem, TextEdit, item};
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

pub const UNCOMMITTED: &str = "*uncommitted*";
const PAGE: usize = 1000;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// The views of the layout; `Pane::Changes` is the file view / diff.
pub use crate::dock::View as Pane;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    /// A border of the dock layout.
    Dock(crate::dock::Border),
    /// Graph table column edge: 0 graph|description, 1 date, 2 author, 3 commit.
    Col(usize),
}

/// Default widths of the resizable graph columns: graph (0 = fit lanes), date, author, commit.
pub const DEFAULT_COLS: [u16; 4] = [0, 17, 16, 8];
pub const COL_NAMES: [&str; 4] = ["Graph", "Date", "Author", "Commit"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Resize,
    /// zellij-like pane mode (Ctrl+p): show/hide panes, move CHANGES, zoom.
    Pane,
}

/// Clickable entries of the bottom bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarAct {
    PaneMode,
    ResizeMode,
    Menu,
    Help,
    Quit,
    Save,
    Done,
    Close,
    SideBar,
    Zoom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScmBtn {
    Stage,
    Unstage,
    Discard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Branches,
    Remotes,
    Compact,
    Find,
    Refresh,
    Fetch,
    Pull,
    Push,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutBtn {
    Verbose,
    Clear,
    Follow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutKind {
    Ok,
    Failed,
    Background,
    Stdout,
    Stderr,
    StderrFailed,
}

#[derive(Clone, Debug)]
pub struct OutLine {
    pub kind: OutKind,
    pub time: String,
    pub repo: String,
    pub text: String,
    pub meta: String,
}

#[derive(Default)]
pub struct OutputView {
    pub lines: Vec<OutLine>,
    pub scroll: usize,
    /// Stick to the bottom as new output arrives.
    pub follow: bool,
    /// Also show background (refresh) commands.
    pub verbose: bool,
    pub built_seq: u64,
    pub built_verbose: bool,
    /// Failed user commands not seen yet (badge on the OUTPUT tab).
    pub unseen_errors: usize,
    pub seen_seq: u64,
    /// Selected lines (anchor, cursor), indices into `lines`.
    pub sel: Option<(usize, usize)>,
    /// The mouse is selecting lines.
    pub dragging: bool,
}

impl OutLine {
    /// The line as plain text, for copying.
    pub fn plain(&self) -> String {
        match self.kind {
            OutKind::Ok | OutKind::Failed | OutKind::Background => {
                let icon = match self.kind {
                    OutKind::Ok => "✓",
                    OutKind::Failed => "✗",
                    _ => "·",
                };
                format!("{} {icon} [{}] {}  ({})", self.time, self.repo, self.text, self.meta)
            }
            _ => format!("    {}", self.text),
        }
    }

    pub fn is_command(&self) -> bool {
        matches!(self.kind, OutKind::Ok | OutKind::Failed | OutKind::Background)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateBtn {
    Continue,
    Skip,
    Abort,
}

/// What can be done to one change (hunk) in the file view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkAct {
    Stage,
    Unstage,
    Revert,
}

/// A scrollbar on screen: its column, and the list it scrolls.
#[derive(Clone, Copy, Debug)]
pub struct Bar {
    pub rect: Rect,
    pub total: usize,
    pub visible: usize,
    pub offset: usize,
}

/// Buttons of the PULL REQUESTS view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrAct {
    Back,
    Refresh,
    Browser,
    Comment,
    Approve,
    RequestChanges,
    Reply(usize),
    Resolve(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    Pane(Pane),
    /// A session tab of the TERMINAL / AGENTS view, its close button, "+".
    SessTab(Pane, usize),
    SessClose(Pane, usize),
    SessNew(Pane),
    /// A line of the agent launcher.
    Launch(usize),
    /// "⇄ Change agent" on the AGENTS border.
    AgentChange,
    /// The screen of a terminal session (Ctrl+click opens links); its origin.
    TermText(Pane, u16, u16),
    /// A file tab of the editor, and its close button.
    EdTab(usize),
    EdTabClose(usize),
    ExpRow(usize),
    /// The Workspace / Repository switch on the FILES border.
    ExpMode,
    SearchRow(usize),
    SearchField(crate::explore::SField),
    /// Search options: 0 case, 1 whole word, 2 regex, 3 all repositories.
    SearchOpt(u8),
    Splitter(Split),
    RepoRow(usize),
    AddRepo,
    MsgBox,
    /// A row of the PULL REQUESTS view; its reviewed checkbox; a button.
    PrRow(usize),
    PrCheck(usize),
    PrAct(PrAct),
    Inline(IAct),
    /// "_" on a group's border: fold it in place.
    Collapse(u32),
    /// A folded group: open it (on that view, if one was clicked).
    Expand(u32, Option<Pane>),
    /// "✦" in the commit message box: ask the agent to write the message.
    AskCommitMsg,
    CommitBtn,
    CommitDrop,
    State(StateBtn),
    ScmRow(usize),
    ScmRowBtn(usize, ScmBtn),
    /// The "reviewed" checkbox of a Source Control row.
    ScmReviewed(usize),
    Tool(Tool),
    GraphRow(usize),
    GraphRef(usize, usize),
    DetailFile(usize),
    DetailDir(String),
    DetailClose,
    DetailArea,
    LoadMore,
    FindBox,
    /// A tab of a group: click focuses it, dragging moves the view.
    Tab(Pane),
    Out(OutBtn),
    MenuItem(usize),
    MenuArea,
    DialogField(usize),
    DialogBtn(bool),
    DialogArea,
    Help,
    GraphHeader,
    /// Text area of the built-in editor.
    EditorText,
    /// Clickable label in the editor title (toggle inline diff).
    EditorInline,
    /// "Collapse unchanged" toggle in the editor title.
    EditorFold,
    /// "Patch" toggle: show the change as a classic patch.
    EditorPatch,
    /// Action button on the change under the cursor.
    EditorHunk(HunkAct),
    /// The theme button at the right of the status bar.
    Theme,
    /// "⬆ 0.5.0" on the tab bar: a new release is out, click to install.
    Update,
    /// A row of the Settings panel.
    Setting(usize),
    /// A tab of the tab bar, its +, and the agent drawer button.
    LTab(usize),
    LTabNew,
    SettingsArea,
    /// A key hint in the bottom bar.
    Bar(BarAct),
    /// Text of the OUTPUT panel (select lines with the mouse).
    OutputBody,
    /// The "×" of a group: close its view.
    CloseView(Pane),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScmRow {
    Header(Group),
    /// Folder in tree view: full path, compacted label, depth.
    Dir(Group, String, String, u16),
    /// File: index in the status group, depth.
    File(Group, usize, u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DRow {
    Node(usize),
    Detail(usize),
    /// Connector row under a commit (spacious graph).
    Trans(usize),
    LoadMore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    Meta,
    Hunk,
    Add,
    Del,
    Ctx,
}

#[derive(Clone, Debug)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
    /// Syntax highlighting of `text` (empty = plain).
    pub spans: crate::syntax::Spans,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    Nothing,
    ClearMessage,
    /// Reload the base of the file view (the index changed).
    ReloadBase,
}

pub enum Msg {
    /// Output of the TERMINAL view's shell (None: it exited).
    /// Output of a terminal session (None: it exited).
    Term { id: u64, chunk: crate::term::Chunk },
    Files { stamp: u64, result: Result<crate::explore::Listing, String> },
    /// The forge of a repository (or why there is none), and its open requests.
    PrList { repo: u64, result: Result<(crate::forge::Forge, Result<Vec<crate::forge::Pr>, String>), String> },
    PrOpened { repo: u64, number: u64, result: Result<crate::forge::Opened, String> },
    PrThreads { repo: u64, number: u64, result: Result<Vec<crate::forge::Thread>, String> },
    PrDone { repo: u64, number: u64, what: String, result: Result<(), String> },
    Grep { generation: u64, result: Result<(Vec<crate::explore::FileHits>, bool), String> },
    Status { repo: u64, result: Result<Status, String> },
    Log { repo: u64, generation: u64, result: Result<LogData, String> },
    Details { repo: u64, id: String, result: Result<Details, String> },
    Diff { generation: u64, result: Result<Vec<DiffLine>, String> },
    OpDone { repo: u64, label: String, result: Result<String, String>, after: After },
    /// Base version of the file open in the editor (None = it does not exist there),
    /// and the new contents of a read-only index buffer.
    EditorBase { repo: u64, path: String, generation: u64, base: Option<Vec<u8>>, src: Option<Vec<u8>> },
    UpdateCheck { manual: bool, result: Result<Option<crate::update::Release>, String> },
    UpdateDone(Result<PathBuf, String>),
    /// A tool call of the agent's MCP server (`revisor mcp`).
    Mcp(crate::mcp::Call),
    /// A commit message the agent wrote in the background.
    CommitMsg { repo: u64, result: Result<String, String> },
}

#[derive(Default)]
pub struct GraphView {
    pub sel: usize,
    pub sel_id: Option<String>,
    pub scroll: usize,
    pub expanded: Option<String>,
    pub details: Option<Details>,
    pub details_err: Option<String>,
    pub detail_sel: Option<usize>,
    pub detail_scroll: usize,
    pub show_remotes: bool,
    pub branch_filter: Option<String>,
    pub max: usize,
    pub find: Option<TextEdit>,
    pub find_query: String,
    /// Collapsed folders in the commit details file tree.
    pub detail_collapsed: std::collections::HashSet<String>,
}

pub struct ScmView {
    /// Collapsed folders in tree view, keyed "<group>/<path>".
    pub dir_collapsed: std::collections::HashSet<String>,
    pub msg: TextEdit,
    pub sel: usize,
    pub scroll: usize,
    pub collapsed: [bool; 3],
}

pub struct Repo {
    pub id: u64,
    pub path: PathBuf,
    pub name: String,
    pub git_dir: PathBuf,
    pub status: Option<Status>,
    pub status_pending: bool,
    pub last_status: Option<Instant>,
    pub status_err: Option<String>,
    pub log: Option<LogData>,
    pub log_pending: bool,
    pub log_generation: u64,
    pub log_fp: Option<u64>,
    pub log_stale: bool,
    pub log_err: Option<String>,
    pub nodes: Vec<Node>,
    pub layout: Layout,
    pub layout_dirty_count: Option<usize>,
    pub view: GraphView,
    pub scm: ScmView,
    pub busy: Vec<String>,
    /// Files ticked as reviewed (Source Control checkboxes).
    pub reviewed: crate::review::Reviewed,
}

impl Repo {
    fn new(id: u64, path: PathBuf) -> Self {
        let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned());
        let git_dir = git::absolute_git_dir(&path).unwrap_or_else(|| path.join(".git"));
        let reviewed = crate::review::Reviewed::load(&path, &git_dir);
        Repo {
            reviewed,
            id,
            path,
            name,
            git_dir,
            status: None,
            status_pending: false,
            last_status: None,
            status_err: None,
            log: None,
            log_pending: false,
            log_generation: 0,
            log_fp: None,
            log_stale: true,
            log_err: None,
            nodes: vec![],
            layout: Layout::default(),
            layout_dirty_count: None,
            view: GraphView { show_remotes: true, max: PAGE, ..Default::default() },
            scm: ScmView { dir_collapsed: Default::default(), msg: TextEdit::new(true), sel: 0, scroll: 0, collapsed: [false; 3] },
            busy: vec![],
        }
    }
    pub fn branch_label(&self) -> String {
        match &self.status {
            Some(s) => match (&s.branch, &s.head_oid) {
                (Some(b), _) => b.clone(),
                (None, Some(o)) => format!("{}…", &o[..8.min(o.len())]),
                (None, None) => "—".into(),
            },
            None => "…".into(),
        }
    }
    pub fn current_branch(&self) -> Option<String> {
        self.status.as_ref().and_then(|s| s.branch.clone())
    }
    pub fn remotes(&self) -> Vec<String> {
        self.log.as_ref().map(|l| l.remotes.clone()).unwrap_or_default()
    }
}

/// How far a list is scrolled sideways, and how much further it can go.
#[derive(Default, Clone, Copy)]
pub struct Side {
    pub off: u16,
    pub room: u16,
}

#[derive(Default, Clone, Copy)]
pub struct Areas {
    pub main: Rect,
    /// The tab bar.
    pub tabbar: Rect,
    /// The Settings panel, when open.
    pub settings: Rect,
    /// Group rectangle of each view on screen (empty when not shown), by `View::index()`.
    pub views: [Rect; crate::dock::VIEWS.len()],
    pub repos: Rect,
    pub scm: Rect,
    pub graph: Rect,
    pub diff: Rect,
    pub status: Rect,
    /// Rows of the graph list (excluding toolbar/header).
    pub graph_list: Rect,
    pub scm_list: Rect,
    pub msg_box: Rect,
    pub diff_body: Rect,
    pub find_box: Rect,
    /// Graph table columns as (x, width): graph, description, date, author, commit.
    pub gcols: [(u16, u16); 5],
    /// Editor text area (right of the gutter).
    pub editor_text: Rect,
    /// Text area of the OUTPUT panel.
    pub out_body: Rect,
}

#[derive(Default)]
pub struct DiffView {
    pub title: String,
    pub repo: Option<u64>,
    pub target: Option<DiffTarget>,
    pub lines: Vec<DiffLine>,
    pub scroll: usize,
    pub hscroll: usize,
    pub generation: u64,
    pub loading: bool,
    pub error: Option<String>,
}

pub struct Foreground {
    pub dir: PathBuf,
    pub program: String,
    pub args: Vec<String>,
    pub pause: bool,
    pub repo: u64,
}

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub at: Instant,
    /// How long it stays.
    pub secs: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Editing {
    None,
    Message,
    Find,
    /// Writing in a review comment box in the editor.
    Compose,
}

/// A comment being written in the editor: a reply to a thread, or a new
/// thread on lines `from..=to` (1-based) of `path`.
#[derive(Clone, Debug)]
pub struct Compose {
    pub thread: Option<usize>,
    pub path: String,
    pub from: u32,
    pub to: u32,
    pub edit: TextEdit,
}

impl Compose {
    /// The line (0-based) the box shows under.
    pub fn line(&self) -> usize {
        self.to.saturating_sub(1) as usize
    }
}

/// Clicks on a thread shown in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IAct {
    Toggle(usize),
    Reply(usize),
    Resolve(usize),
    Focus,
    Send,
    Cancel,
}

pub struct App {
    pub repos: Vec<Repo>,
    pub active: usize,
    next_id: u64,
    pub focus: Pane,
    pub repos_scroll: usize,
    /// One row per commit (no connector rows between commits).
    pub graph_compact: bool,
    /// Show file lists as a folder tree (else a flat list).
    pub tree_view: bool,
    /// User widths of the graph columns (see DEFAULT_COLS); 0 hides date/author/commit.
    pub graph_cols: [u16; 4],
    /// Column adjusted by the keyboard in resize mode (Graph pane).
    pub col_target: usize,
    pub mode: Mode,
    pub editing: Editing,
    /// The pane layout of the tab shown: groups of tabbed views (see dock.rs).
    pub dock: crate::dock::Dock,
    /// The tabs (Workspace, Changes, Reviews…); the one shown keeps its
    /// layout in `dock` and its editor in the editor fields.
    pub tabs: Vec<TabSlot>,
    pub tab: usize,
    /// Where the groups are on screen (set while drawing).
    pub placed: crate::dock::Placed,
    /// A tab being dragged: view, where the press was, and whether it moved yet.
    pub tab_drag: Option<(Pane, u16, u16, bool)>,
    /// Where the dragged tab would land, and the area to highlight.
    pub drop_target: Option<(crate::dock::Drop, Rect)>,
    /// While drawing a group: the x where its tabs end (views add their title after).
    pub tabs_end: u16,
    /// First line shown in the help popup.
    pub help_scroll: u16,
    pub maximized: Option<Pane>,
    pub areas: Areas,
    pub hits: Vec<(Rect, Hit)>,
    pub hover: Option<(u16, u16)>,
    hover_hit: Option<Hit>,
    pub drag: Option<Split>,
    pub menu: Option<Menu>,
    pub dialog: Option<Dialog>,
    pub help: bool,
    /// The Settings panel, open, with its selected row.
    pub settings: Option<usize>,
    pub diff: DiffView,
    pub toast: Option<Toast>,
    pub foreground: Option<Foreground>,
    pub out: OutputView,
    pub should_quit: bool,
    /// Theme active before the picker opened (restored on cancel).
    pub theme_orig: Option<String>,
    /// Re-read this theme after the foreground editor exits.
    pub reload_theme_after_fg: Option<String>,
    /// Icon set to restore if the icon picker is cancelled.
    pub icons_orig: Option<String>,
    pub dirty: bool,
    pub spinner: usize,
    pub root: PathBuf,
    last_click: Option<(Instant, u16, u16)>,
    /// Lists scrolled sideways, by `View::index()`.
    pub side: [Side; crate::dock::VIEWS.len()],
    /// The last turn of the wheel up or down.
    last_wheel: Option<Instant>,
    tx: Sender<Msg>,
    /// Shells of the TERMINAL view (the first starts when the view first shows).
    pub shells: crate::sessions::Sessions,
    /// Coding agents of the AGENTS view.
    pub agents: crate::sessions::Sessions,
    next_session: u64,
    /// Files changed since an agent of the AGENTS view started, per repository.
    pub agent_touched: HashMap<u64, HashSet<String>>,
    /// PULL REQUESTS view, per repository.
    pub pulls: HashMap<u64, crate::pulls::Pulls>,
    /// The review comment being written in the editor.
    pub compose: Option<Compose>,
    /// Modification time of files saved from revisor's editor: not the agent's doing.
    user_saves: HashMap<(u64, String), std::time::SystemTime>,
    pub explorer: crate::explore::Explorer,
    pub search: crate::explore::Search,
    rx: Receiver<Msg>,
    diff_generation: u64,
    /// The file view (shown in the CHANGES tab while open).
    pub editor: Option<Editor>,
    /// Working-tree buffers with unsaved edits that are not on screen.
    pub parked: Vec<Editor>,
    /// Show changes as a classic patch instead of the file view.
    pub patch_view: bool,
    /// The editor shows a file opened to read it (Files, Search) rather than to
    /// review its changes (Source Control, Graph): each way keeps its own view
    /// settings, remembered across files and repositories.
    pub browsing: bool,
    /// Set by the Files and Search views just before opening a file.
    open_browse: bool,
    pub view_prefs: [ViewPrefs; 2],
    /// Files open in the editor, as tabs; `ed_tab` is the one shown.
    pub ed_tabs: Vec<EdTab>,
    pub ed_tab: usize,
    /// Pane that Esc returns to from the file view.
    editor_back: Pane,
    /// Mouse drag selecting text in the editor.
    editor_drag: bool,
    /// A click given to the program of a terminal (it asked for the mouse):
    /// its view and the screen's origin, for the drag and the release.
    term_press: Option<(Pane, u16, u16)>,
    /// Selecting text in a terminal; the origin of its screen.
    term_select: Option<(Pane, u16, u16)>,
    /// Selecting in the commit message with the mouse.
    msg_drag: bool,
    /// Scrollbars on screen, and the one being dragged (with the offset set).
    pub bars: Vec<Bar>,
    bar_drag: Option<(Bar, usize)>,
    /// The repository whose commit message the agent is writing.
    pub commit_gen: Option<u64>,
    /// Text copied or cut in the editor.
    clipboard: String,
    /// A file or folder copied (false) or cut (true) in the Files view.
    file_clip: Option<(PathBuf, bool)>,
    base_generation: u64,
    last_disk_check: Instant,
    /// A newer release found on GitHub.
    pub update: Option<crate::update::Release>,
    /// When the last automatic update check started (one at a time, hourly).
    update_try: Option<Instant>,
    /// The check made at start: a new release found by it opens the update dialog.
    update_popup: bool,
    pub update_running: bool,
    /// Re-exec revisor after quitting (after a self-update).
    pub restart: bool,
}

fn a(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

// ---------------------------------------------------------------------------
// Core
// ---------------------------------------------------------------------------

impl App {
    pub fn new(paths: Vec<PathBuf>, root: PathBuf) -> Self {
        let (tx, rx) = channel();
        let mut app = App {
            repos: vec![],
            active: 0,
            next_id: 1,
            focus: Pane::Graph,
            repos_scroll: 0,
            graph_compact: crate::theme::config_get("compact_graph").and_then(|v| v.as_bool()).unwrap_or(false),
            graph_cols: crate::theme::config_get("graph_columns")
                .and_then(|v| {
                    let a = v.as_array()?;
                    let mut c = DEFAULT_COLS;
                    for (i, x) in a.iter().take(4).enumerate() {
                        c[i] = x.as_integer()?.clamp(0, 200) as u16;
                    }
                    Some(c)
                })
                .unwrap_or(DEFAULT_COLS),
            col_target: 1,
            tree_view: crate::theme::config_get("file_view").and_then(|v| v.as_str().map(|s| s != "list")).unwrap_or(true),
            mode: Mode::Normal,
            editing: Editing::None,
            dock: crate::dock::Dock::workspace(),
            tabs: default_tabs(),
            tab: 0,
            placed: Default::default(),
            tab_drag: None,
            drop_target: None,
            tabs_end: 0,
            shells: Default::default(),
            agents: Default::default(),
            next_session: 1,
            agent_touched: HashMap::new(),
            pulls: HashMap::new(),
            compose: None,
            user_saves: HashMap::new(),
            explorer: crate::explore::Explorer {
                repo_mode: crate::theme::config_get("files_view").and_then(|v| v.as_str().map(|s| s == "repo")).unwrap_or(false),
                ..Default::default()
            },
            search: Default::default(),
            help_scroll: 0,
            maximized: None,
            areas: Areas::default(),
            hits: vec![],
            hover: None,
            hover_hit: None,
            drag: None,
            menu: None,
            dialog: None,
            help: false,
            settings: None,
            diff: DiffView { title: String::new(), repo: None, target: None, lines: vec![], scroll: 0, hscroll: 0, generation: 0, loading: false, error: None },
            toast: None,
            foreground: None,
            out: OutputView { follow: true, ..Default::default() },
            should_quit: false,
            theme_orig: None,
            reload_theme_after_fg: None,
            icons_orig: None,
            dirty: true,
            spinner: 0,
            root: root.clone(),
            last_click: None,
            side: Default::default(),
            last_wheel: None,
            tx,
            rx,
            diff_generation: 0,
            editor: None,
            parked: vec![],
            patch_view: false,
            browsing: false,
            open_browse: false,
            view_prefs: ViewPrefs::load(),
            ed_tabs: vec![],
            ed_tab: 0,
            editor_back: Pane::Scm,
            editor_drag: false,
            term_press: None,
            term_select: None,
            msg_drag: false,
            bars: vec![],
            bar_drag: None,
            commit_gen: None,
            clipboard: String::new(),
            file_clip: None,
            base_generation: 0,
            last_disk_check: Instant::now(),
            update: None,
            update_try: None,
            update_popup: false,
            update_running: false,
            restart: false,
        };
        app.load_layout();
        // The first start: where things are, once.
        if crate::theme::config_get("welcomed").is_none() {
            crate::theme::config_set("welcomed", toml::Value::Boolean(true));
            app.toast_long("Welcome! F1 lists the keys · m opens a menu · , or ⚙ Settings for theme, icons, agent", 20);
        }
        for p in paths {
            app.add_repo(p);
        }
        // Start on the repo that contains the working directory, if any.
        if let Ok(cwd) = std::env::current_dir().map(|c| crate::git::canonical(&c)) {
            if let Some(i) = app.repos.iter().enumerate().filter(|(_, r)| cwd.starts_with(&r.path)).max_by_key(|(_, r)| r.path.as_os_str().len()).map(|(i, _)| i) {
                app.active = i;
            }
        }
        for i in 0..app.repos.len() {
            app.request_status(i);
        }
        app.request_log(app.active);
        // At every start, whenever the last check was.
        if crate::update::checks_enabled() {
            app.update_try = Some(Instant::now());
            app.update_popup = true;
            app.check_updates(false);
        }
        app
    }

    /// The hourly check for a new release, at start and while revisor stays open.
    fn auto_update_check(&mut self) {
        if self.update.is_some() || self.update_try.is_some_and(|t| t.elapsed() < Duration::from_secs(3600)) {
            return;
        }
        if crate::update::should_check_now() {
            self.update_try = Some(Instant::now());
            self.check_updates(false);
        }
    }

    pub fn add_repo(&mut self, p: PathBuf) -> Option<usize> {
        let p = crate::git::canonical(&p);
        if self.repos.iter().any(|r| r.path == p) {
            return self.repos.iter().position(|r| r.path == p);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.repos.push(Repo::new(id, p));
        Some(self.repos.len() - 1)
    }

    fn idx(&self, id: u64) -> Option<usize> {
        self.repos.iter().position(|r| r.id == id)
    }

    pub fn repo(&self) -> Option<&Repo> {
        self.repos.get(self.active)
    }
    pub fn repo_mut(&mut self) -> Option<&mut Repo> {
        self.repos.get_mut(self.active)
    }

    pub fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some(Toast { text: text.into(), error, at: Instant::now(), secs: if error { 8 } else { 4 } });
        self.dirty = true;
    }

    /// A message that stays a while (a tip worth reading).
    pub fn toast_long(&mut self, text: impl Into<String>, secs: u64) {
        self.toast = Some(Toast { text: text.into(), error: false, at: Instant::now(), secs });
        self.dirty = true;
    }

    pub fn is_busy(&self) -> bool {
        self.repos.iter().any(|r| !r.busy.is_empty())
    }

    /// Periodic work: refresh statuses, expire toasts, animate spinner.
    pub fn tick(&mut self) {
        let now = Instant::now();
        self.auto_update_check();
        if self.dock.shown(Pane::Pulls) {
            let i = self.active;
            if self.repos.get(i).is_some_and(|r| self.pulls.get(&r.id).is_none_or(|p| !p.loaded && !p.loading)) {
                self.pulls_load(i);
            }
        }
        for i in 0..self.repos.len() {
            let r = &self.repos[i];
            let every = if i == self.active { Duration::from_millis(2000) } else { Duration::from_secs(8) };
            if !r.status_pending && r.busy.is_empty() && r.last_status.map(|t| now - t > every).unwrap_or(true) {
                self.request_status(i);
            }
        }
        if let Some(t) = &self.toast {
            if now - t.at > Duration::from_secs(t.secs) {
                self.toast = None;
                self.dirty = true;
            }
        }
        if self.is_busy() {
            self.spinner = self.spinner.wrapping_add(1);
            self.dirty = true;
        }
        if now - self.last_disk_check > Duration::from_millis(1000) {
            self.last_disk_check = now;
            self.editor_check_disk();
        }
    }

    pub fn drain(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            self.on_msg(m);
            self.dirty = true;
        }
        if git::log_seq() != self.out.built_seq {
            self.rebuild_output();
        }
        if self.editor.as_ref().is_some_and(|e| e.hl_pending) {
            self.dirty = true;
        }
    }

    // --- job requests -----------------------------------------------------

    pub fn request_status(&mut self, i: usize) {
        let Some(r) = self.repos.get_mut(i) else { return };
        if r.status_pending {
            return;
        }
        r.status_pending = true;
        let (id, path, gd, tx) = (r.id, r.path.clone(), r.git_dir.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let result = git::load_status(&path, &gd).map_err(|e| e.to_string());
            let _ = tx.send(Msg::Status { repo: id, result });
        });
    }

    pub fn request_log(&mut self, i: usize) {
        let Some(r) = self.repos.get_mut(i) else { return };
        r.log_generation += 1;
        r.log_pending = true;
        r.log_stale = false;
        let opts = LogOptions { max: r.view.max, show_remotes: r.view.show_remotes, branch_filter: r.view.branch_filter.clone() };
        let (id, generation, path, tx) = (r.id, r.log_generation, r.path.clone(), self.tx.clone());
        let fp = r.status.as_ref().map(|s| s.fingerprint);
        r.log_fp = fp;
        std::thread::spawn(move || {
            let result = git::load_log(&path, &opts).map_err(|e| e.to_string());
            let _ = tx.send(Msg::Log { repo: id, generation, result });
        });
    }

    fn request_details(&mut self, i: usize, node: &Node) {
        let r = &mut self.repos[i];
        r.view.details = None;
        r.view.details_err = None;
        r.view.detail_sel = None;
        r.view.detail_scroll = 0;
        if node.kind == NodeKind::Uncommitted {
            r.view.details = r.status.as_ref().map(uncommitted_details);
            return;
        }
        let (id, path, cid, tx) = (r.id, r.path.clone(), node.id.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let result = git::load_details(&path, &cid, None).map_err(|e| e.to_string());
            let _ = tx.send(Msg::Details { repo: id, id: cid, result });
        });
    }

    pub fn open_diff(&mut self, repo_idx: usize, target: DiffTarget, title: String) {
        let Some(r) = self.repos.get(repo_idx) else { return };
        let same = self.diff.repo == Some(r.id) && self.diff.target.as_ref().map(|t| format!("{t:?}")) == Some(format!("{target:?}"));
        self.diff_generation += 1;
        self.diff.generation = self.diff_generation;
        if !same {
            self.diff.scroll = 0;
            self.diff.hscroll = 0;
        }
        self.diff.title = title;
        self.diff.repo = Some(r.id);
        self.diff.target = Some(target.clone());
        self.diff.loading = true;
        let (path, tx, generation) = (r.path.clone(), self.tx.clone(), self.diff_generation);
        std::thread::spawn(move || {
            let result = git::load_diff(&path, &target)
                .map(|s| {
                    let mut lines = parse_diff(&s);
                    highlight_diff(target.path(), &mut lines);
                    lines
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::Diff { generation, result });
        });
    }

    fn refresh_diff(&mut self) {
        if let (Some(rid), Some(t)) = (self.diff.repo, self.diff.target.clone()) {
            if let Some(i) = self.idx(rid) {
                if !matches!(t, DiffTarget::Revs { .. }) {
                    let title = self.diff.title.clone();
                    self.open_diff(i, t, title);
                }
            }
        }
    }

    /// Run a sequence of git invocations in the background for repo `i`.
    pub fn op(&mut self, i: usize, label: &str, steps: Vec<(Vec<String>, Option<String>)>, after: After) {
        let Some(r) = self.repos.get_mut(i) else { return };
        r.busy.push(label.to_string());
        let (id, path, tx, label) = (r.id, r.path.clone(), self.tx.clone(), label.to_string());
        std::thread::spawn(move || {
            git::mark_user_thread();
            let mut out = String::new();
            let mut result = Ok(String::new());
            for (args, input) in steps {
                let argv: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
                match git::run_codes(&path, &argv, input.as_deref(), &[0]) {
                    Ok(s) => out.push_str(&s),
                    Err(e) => {
                        result = Err(e.to_string());
                        break;
                    }
                }
            }
            let result = result.map(|_| out);
            let _ = tx.send(Msg::OpDone { repo: id, label, result, after });
        });
        self.dirty = true;
    }

    fn op_active(&mut self, label: &str, args: Vec<String>) {
        self.op(self.active, label, vec![(args, None)], After::Nothing);
    }

    fn op_steps(&mut self, label: &str, steps: Vec<Vec<String>>) {
        self.op(self.active, label, steps.into_iter().map(|s| (s, None)).collect(), After::Nothing);
    }

    // --- message handling -------------------------------------------------

    fn on_msg(&mut self, m: Msg) {
        match m {
            Msg::Term { id, chunk } => {
                let s = match self.shells.by_id(id) {
                    Some(s) => Some(s),
                    None => self.agents.by_id(id),
                };
                if let Some(t) = s.and_then(|s| s.term.as_mut()) {
                    match chunk {
                        Some(bytes) => t.feed(&bytes),
                        None => t.exited = true,
                    }
                    if let Some(text) = t.take_copied() {
                        crate::copy_to_clipboard(&text);
                        self.clipboard = text;
                    }
                }
            }
            Msg::PrList { repo, result } => {
                let p = self.pulls.entry(repo).or_default();
                p.loading = false;
                p.loaded = true;
                match result {
                    Ok((f, list)) => {
                        p.forge = Some(Ok(f));
                        match list {
                            Ok(list) => {
                                p.list = list;
                                p.error = None;
                                p.sel = p.sel.min(p.list.len().saturating_sub(1));
                            }
                            Err(e) => p.error = Some(e),
                        }
                    }
                    Err(e) => p.forge = Some(Err(e)),
                }
            }
            Msg::PrOpened { repo, number, result } => {
                let Some(i) = self.idx(repo) else { return };
                let (path, gd) = (self.repos[i].path.clone(), self.repos[i].git_dir.clone());
                let p = self.pulls.entry(repo).or_default();
                if p.opening != Some(number) {
                    return;
                }
                p.opening = None;
                match result {
                    Ok(o) => {
                        let key = pr_key(p, number);
                        p.open = Some(crate::pulls::Review::new(o, &path, &gd, &key));
                        self.pr_threads(i);
                    }
                    Err(e) => {
                        let d = Dialog::info("Could not open the request", e);
                        self.dialog = Some(d);
                    }
                }
            }
            Msg::PrThreads { repo, number, result } => {
                let Some(rv) = self.pulls.get_mut(&repo).and_then(|p| p.open.as_mut()).filter(|r| r.o.pr.number == number) else { return };
                rv.threads_loading = false;
                match result {
                    Ok(t) => {
                        rv.threads = t;
                        rv.threads_err = None;
                        rv.expanded.retain(|k| *k < rv.threads.len());
                    }
                    Err(e) => rv.threads_err = Some(e),
                }
            }
            Msg::PrDone { repo, number, what, result } => {
                if let Some(rv) = self.pulls.get_mut(&repo).and_then(|p| p.open.as_mut()).filter(|r| r.o.pr.number == number) {
                    rv.busy = None;
                }
                match result {
                    Ok(()) => {
                        self.toast(what, false);
                        if let Some(i) = self.idx(repo) {
                            self.pr_threads(i);
                        }
                    }
                    Err(e) => self.dialog = Some(Dialog::info("The forge refused it", e)),
                }
            }
            Msg::CommitMsg { repo, result } => {
                self.commit_gen = None;
                let Some(i) = self.idx(repo) else { return };
                match result {
                    Ok(m) => {
                        let msg = &mut self.repos[i].scm.msg;
                        msg.set_text(&m);
                        (msg.row, msg.col) = (0, 0);
                        self.toast(format!("Commit message written for {}", self.repos[i].name), false);
                    }
                    Err(e) => self.toast(e, true),
                }
            }
            Msg::Mcp(call) => {
                let r = self.mcp_call(&call.tool, &call.args);
                let _ = call.reply.send(r);
            }
            Msg::Files { stamp, result } => {
                self.explorer.loading = false;
                self.explorer.stamp = stamp;
                match result {
                    Ok(f) => {
                        self.explorer.error = None;
                        self.explorer.set_files(f);
                    }
                    Err(e) => self.explorer.error = Some(e),
                }
            }
            Msg::Grep { generation, result } => {
                if generation == self.search.generation {
                    self.search.running = false;
                    match result {
                        Ok((f, cut)) => {
                            self.search.error = None;
                            self.search.set_results(f, cut);
                        }
                        Err(e) => {
                            self.search.error = Some(e);
                            self.search.set_results(vec![], false);
                        }
                    }
                }
            }
            Msg::Status { repo, result } => {
                let Some(i) = self.idx(repo) else { return };
                let r = &mut self.repos[i];
                r.status_pending = false;
                r.last_status = Some(Instant::now());
                match result {
                    Ok(st) => {
                        let fp_changed = r.log_fp != Some(st.fingerprint);
                        let changed = r.status.as_ref().map(|o| o.staged != st.staged || o.unstaged != st.unstaged || o.conflicts != st.conflicts).unwrap_or(true);
                        if st.state.is_some() && r.scm.msg.is_empty() {
                            if let Ok(m) = std::fs::read_to_string(r.git_dir.join("MERGE_MSG")) {
                                let m: String = m.lines().filter(|l| !l.starts_with('#')).collect::<Vec<_>>().join("\n");
                                r.scm.msg.set_text(m.trim_end());
                            }
                        }
                        // Reviewed marks end when the file changes again or has no changes left.
                        if r.reviewed.count() > 0 {
                            let changed: std::collections::HashSet<&str> = st.staged.iter().chain(&st.unstaged).chain(&st.conflicts).map(|f| f.path.as_str()).collect();
                            r.reviewed.prune(&changed);
                        }
                        r.status = Some(st);
                        r.status_err = None;
                        if fp_changed {
                            r.log_stale = true;
                        }
                        self.rebuild_graph(i);
                        self.update_agent_touched(i);
                        if r_is_active(i, self.active) && self.repos[i].log_stale && !self.repos[i].log_pending {
                            self.request_log(i);
                        }
                        if changed && self.editor.as_ref().map(|e| e.repo) == Some(repo) {
                            self.request_base();
                        }
                        if changed && i == self.active {
                            self.clamp_scm();
                            self.refresh_diff();
                            if self.repos[i].view.expanded.as_deref() == Some(UNCOMMITTED) {
                                let st = self.repos[i].status.as_ref().map(uncommitted_details);
                                self.repos[i].view.details = st;
                            }
                        }
                    }
                    Err(e) => r.status_err = Some(e),
                }
            }
            Msg::Log { repo, generation, result } => {
                let Some(i) = self.idx(repo) else { return };
                let r = &mut self.repos[i];
                if generation != r.log_generation {
                    return;
                }
                r.log_pending = false;
                match result {
                    Ok(l) => {
                        r.log = Some(l);
                        r.log_err = None;
                        r.layout_dirty_count = None;
                        self.rebuild_graph(i);
                    }
                    Err(e) => r.log_err = Some(e),
                }
            }
            Msg::Details { repo, id, result } => {
                let Some(i) = self.idx(repo) else { return };
                let r = &mut self.repos[i];
                if r.view.expanded.as_deref() != Some(&id) {
                    return;
                }
                match result {
                    Ok(d) => r.view.details = Some(d),
                    Err(e) => r.view.details_err = Some(e),
                }
                if i == self.active {
                    self.ensure_graph_visible();
                }
            }
            Msg::Diff { generation, result } => {
                if generation != self.diff.generation {
                    return;
                }
                self.diff.loading = false;
                match result {
                    Ok(lines) => {
                        self.diff.lines = lines;
                        self.diff.error = None;
                        self.diff.scroll = self.diff.scroll.min(self.diff.lines.len().saturating_sub(1));
                    }
                    Err(e) => {
                        self.diff.lines.clear();
                        self.diff.error = Some(e);
                    }
                }
            }
            Msg::EditorBase { repo, path, generation, base, src } => {
                if generation != self.base_generation {
                    return;
                }
                if let Some(e) = self.editor.as_mut().filter(|e| e.repo == repo && e.path == path) {
                    let first = e.base.is_none();
                    if let Some(text) = src {
                        e.set_text(text);
                    }
                    e.set_base(base);
                    if first {
                        e.center();
                    }
                }
            }
            Msg::UpdateCheck { manual, result } => match result {
                Ok(Some(r)) => {
                    self.update = Some(r.clone());
                    if manual || (std::mem::take(&mut self.update_popup) && self.dialog.is_none()) {
                        self.update_dialog();
                    } else {
                        self.toast(format!("revisor {} is available: press U to update", r.version), false);
                    }
                }
                Ok(None) if manual => self.toast(format!("revisor {} is up to date", crate::update::current_version()), false),
                Err(e) if manual => self.toast(format!("Update check failed: {e}"), true),
                _ => {}
            },
            Msg::UpdateDone(result) => {
                self.update_running = false;
                match result {
                    Ok(path) => {
                        let v = self.update.take().map(|r| r.version).unwrap_or_default();
                        let msg = format!("revisor {v} was installed to {}.\nRestart now to use it? (Unsaved editor changes are asked about first.)", path.display());
                        self.dialog = Some(Dialog::new("Update installed", msg).ok("Restart", |app, _| {
                            app.restart = true;
                            app.quit();
                        }));
                    }
                    Err(e) => {
                        let mut d = Dialog::info("Update failed", e);
                        d.ok_label = "Close".into();
                        self.dialog = Some(d);
                    }
                }
            }
            Msg::OpDone { repo, label, result, after } => {
                let Some(i) = self.idx(repo) else { return };
                let r = &mut self.repos[i];
                if let Some(p) = r.busy.iter().position(|b| *b == label) {
                    r.busy.remove(p);
                }
                let name = r.name.clone();
                match result {
                    Ok(out) => {
                        if after == After::ClearMessage {
                            r.scm.msg.clear();
                        }
                        let _ = out;
                        self.toast(format!("✓ {label} ({name})"), false);
                    }
                    Err(e) => {
                        self.toast(format!("✗ {label} failed ({name})"), true);
                        let mut d = Dialog::new(format!("Git: {label} failed ({name})"), e).ok("Show Output", |app, _| app.show_output());
                        d.cancel_label = "Close".into();
                        self.dialog = Some(d);
                    }
                }
                if after == After::ReloadBase {
                    self.request_base();
                }
                self.repos[i].last_status = None;
                self.repos[i].status_pending = false;
                self.request_status(i);
                self.repos[i].log_stale = true;
                if i == self.active {
                    self.request_log(i);
                }
            }
        }
    }

    /// Rebuild graph nodes (log + uncommitted node) and the lane layout.
    pub fn rebuild_graph(&mut self, i: usize) {
        let r = &mut self.repos[i];
        let dirty = r.status.as_ref().map(|s| s.change_count()).unwrap_or(0);
        let Some(log) = &r.log else { return };
        if r.layout_dirty_count == Some(dirty) && !r.nodes.is_empty() {
            return;
        }
        let mut nodes = Vec::with_capacity(log.nodes.len() + 1);
        if dirty > 0 && r.view.branch_filter.is_none() {
            nodes.push(Node {
                kind: NodeKind::Uncommitted,
                id: UNCOMMITTED.into(),
                parents: log.head.iter().cloned().collect(),
                author: "*".into(),
                email: String::new(),
                time: chrono::Utc::now().timestamp(),
                subject: format!("Uncommitted Changes ({dirty})"),
                refs: vec![],
            });
        }
        nodes.extend(log.nodes.iter().cloned());
        r.layout = graph::layout(&nodes);
        r.nodes = nodes;
        r.layout_dirty_count = Some(dirty);
        // Keep the selection on the same commit.
        let target = r.view.sel_id.clone();
        if let Some(t) = target {
            if let Some(p) = r.nodes.iter().position(|n| n.id == t) {
                r.view.sel = p;
            }
        }
        r.view.sel = r.view.sel.min(r.nodes.len().saturating_sub(1));
        if let Some(e) = &r.view.expanded {
            if !r.nodes.iter().any(|n| &n.id == e) {
                r.view.expanded = None;
                r.view.details = None;
            }
        }
    }

    pub fn set_active(&mut self, i: usize) {
        if i >= self.repos.len() {
            return;
        }
        if i != self.active && self.editing == Editing::Message {
            self.editing = Editing::None;
        }
        self.active = i;
        let h = self.areas.repos.height.saturating_sub(2) as usize;
        if i < self.repos_scroll {
            self.repos_scroll = i;
        } else if h > 0 && i >= self.repos_scroll + h {
            self.repos_scroll = i + 1 - h;
        }
        if self.repos[i].log.is_none() || self.repos[i].log_stale {
            self.request_log(i);
        }
        self.repos[i].last_status = None;
        self.request_status(i);
        self.dirty = true;
    }

    // -----------------------------------------------------------------------
    // Derived view data
    // -----------------------------------------------------------------------

    pub fn scm_rows(&self) -> Vec<ScmRow> {
        let mut rows = vec![];
        let Some(r) = self.repo() else { return rows };
        let Some(st) = &r.status else { return rows };
        for (gi, g) in [Group::Merge, Group::Staged, Group::Changes].into_iter().enumerate() {
            let files = st.group(g);
            if files.is_empty() {
                continue;
            }
            rows.push(ScmRow::Header(g));
            if !r.scm.collapsed[gi] {
                let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
                let prefix = format!("{g:?}/");
                let collapsed: std::collections::HashSet<String> = r.scm.dir_collapsed.iter().filter_map(|k| k.strip_prefix(&prefix).map(|s| s.to_string())).collect();
                for fr in crate::tree::build(&paths, self.tree_view, &collapsed) {
                    rows.push(match fr {
                        crate::tree::FRow::Dir { path, label, depth } => ScmRow::Dir(g, path, label, depth),
                        crate::tree::FRow::File { idx, depth } => ScmRow::File(g, idx, depth),
                    });
                }
            }
        }
        rows
    }

    pub fn scm_entry(&self, row: &ScmRow) -> Option<(Group, FileEntry)> {
        match *row {
            ScmRow::File(g, k, _) => self.repo()?.status.as_ref()?.group(g).get(k).cloned().map(|e| (g, e)),
            _ => None,
        }
    }

    fn clamp_scm(&mut self) {
        let n = self.scm_rows().len();
        if let Some(r) = self.repo_mut() {
            r.scm.sel = r.scm.sel.min(n.saturating_sub(1));
        }
    }

    pub fn detail_height(&self) -> usize {
        let Some(r) = self.repo() else { return 0 };
        match &r.view.details {
            None => 3,
            Some(d) => {
                let left = 7 + d.body.lines().count();
                let right = self.detail_rows().len().max(d.files.len().min(1)) + 1;
                left.max(right).clamp(6, 20) + 2
            }
        }
    }

    pub fn drows(&self) -> Vec<DRow> {
        let Some(r) = self.repo() else { return vec![] };
        let mut v = Vec::with_capacity(r.nodes.len() + 20);
        let dh = self.detail_height();
        for (i, n) in r.nodes.iter().enumerate() {
            v.push(DRow::Node(i));
            if r.view.expanded.as_deref() == Some(&n.id) {
                v.extend((0..dh).map(DRow::Detail));
            }
            if !self.graph_compact && r.layout.rows.get(i).map(|l| !l.trans.is_empty()).unwrap_or(false) {
                v.push(DRow::Trans(i));
            }
        }
        if r.log.as_ref().map(|l| l.more).unwrap_or(false) {
            v.push(DRow::LoadMore);
        }
        v
    }

    fn ensure_graph_visible(&mut self) {
        let h = self.areas.graph_list.height as usize;
        if h == 0 {
            return;
        }
        let rows = self.drows();
        let dh = self.detail_height();
        let extra = if self.graph_compact { 0 } else { 1 };
        let Some(r) = self.repo_mut() else { return };
        let sel = r.view.sel;
        let Some(pos) = rows.iter().position(|d| *d == DRow::Node(sel)) else { return };
        let expanded = r.nodes.get(sel).map(|n| Some(&n.id) == r.view.expanded.as_ref()).unwrap_or(false);
        let end = if expanded { pos + dh } else { pos } + extra;
        if end >= r.view.scroll + h {
            r.view.scroll = (end + 1).saturating_sub(h);
        }
        if pos < r.view.scroll {
            r.view.scroll = pos;
        }
        let max = rows.len().saturating_sub(h);
        r.view.scroll = r.view.scroll.min(max.max(0));
    }

    fn ensure_scm_visible(&mut self) {
        let h = self.areas.scm_list.height as usize;
        if let Some(r) = self.repo_mut() {
            if h > 0 {
                if r.scm.sel >= r.scm.scroll + h {
                    r.scm.scroll = r.scm.sel + 1 - h;
                }
                if r.scm.sel < r.scm.scroll {
                    r.scm.scroll = r.scm.sel;
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Graph interactions
    // -----------------------------------------------------------------------

    /// Load the next page of commits when the view reaches the end (git-graph style).
    fn maybe_load_more(&mut self, near_end: bool) {
        let i = self.active;
        let Some(r) = self.repos.get_mut(i) else { return };
        if near_end && !r.log_pending && r.log.as_ref().map(|l| l.more).unwrap_or(false) {
            r.view.max += PAGE;
            self.request_log(i);
        }
    }

    pub fn graph_select(&mut self, sel: usize) {
        let Some(r) = self.repo_mut() else { return };
        if r.nodes.is_empty() {
            return;
        }
        let near_end = sel + 1 >= r.nodes.len();
        if near_end {
            self.maybe_load_more(true);
        }
        let Some(r) = self.repo_mut() else { return };
        let sel = sel.min(r.nodes.len() - 1);
        r.view.sel = sel;
        r.view.sel_id = Some(r.nodes[sel].id.clone());
        // Like git-graph: with details open, keyboard navigation moves them along.
        if r.view.expanded.is_some() && r.view.expanded.as_deref() != Some(&r.nodes[sel].id) {
            self.toggle_expand(sel);
            return;
        }
        self.ensure_graph_visible();
    }

    pub fn toggle_expand(&mut self, sel: usize) {
        let i = self.active;
        let Some(r) = self.repos.get_mut(i) else { return };
        let Some(node) = r.nodes.get(sel).cloned() else { return };
        r.view.sel = sel;
        r.view.sel_id = Some(node.id.clone());
        if r.view.expanded.as_deref() == Some(&node.id) {
            r.view.expanded = None;
            r.view.details = None;
        } else {
            r.view.expanded = Some(node.id.clone());
            self.request_details(i, &node);
        }
        self.ensure_graph_visible();
    }

    pub fn open_detail_file(&mut self, k: usize) {
        let i = self.active;
        let Some(r) = self.repos.get_mut(i) else { return };
        let Some(d) = &r.view.details else { return };
        let Some(f) = d.files.get(k).cloned() else { return };
        r.view.detail_sel = Some(k);
        let target = if d.id == UNCOMMITTED {
            DiffTarget::Uncommitted { path: f.path.clone(), untracked: f.code == 'U' }
        } else {
            DiffTarget::Revs { base: d.base.clone(), rev: d.id.clone(), path: f.path.clone(), orig: f.orig.clone() }
        };
        let title = if d.id == UNCOMMITTED { format!("{} (Uncommitted)", f.path) } else { format!("{} ({})", f.path, short(&d.id)) };
        self.show_beside(Pane::Changes);
        self.show_file(i, target, f.code, title, None);
    }

    /// Rows of the changed-files list in the expanded commit (tree or list).
    pub fn detail_rows(&self) -> Vec<crate::tree::FRow> {
        let Some(r) = self.repo() else { return vec![] };
        let Some(d) = &r.view.details else { return vec![] };
        let paths: Vec<&str> = d.files.iter().map(|f| f.path.as_str()).collect();
        crate::tree::build(&paths, self.tree_view, &r.view.detail_collapsed)
    }

    pub fn toggle_detail_dir(&mut self, path: &str) {
        if let Some(r) = self.repo_mut() {
            if !r.view.detail_collapsed.remove(path) {
                r.view.detail_collapsed.insert(path.to_string());
            }
        }
    }

    fn move_detail_sel(&mut self, d: i32) {
        use crate::tree::FRow;
        let rows = self.detail_rows();
        let files: Vec<(usize, usize)> = rows.iter().enumerate().filter_map(|(ri, r)| if let FRow::File { idx, .. } = r { Some((ri, *idx)) } else { None }).collect();
        if files.is_empty() {
            return;
        }
        let cur = self.repo().and_then(|r| r.view.detail_sel).and_then(|s| files.iter().position(|(_, i)| *i == s)).map(|p| p as i32).unwrap_or(-1);
        let p = (cur + d).clamp(0, files.len() as i32 - 1) as usize;
        let (row, next) = files[p];
        self.open_detail_file(next);
        // keep the file visible in the details pane
        let dh = self.detail_height().saturating_sub(3);
        if let Some(r) = self.repo_mut() {
            if row >= r.view.detail_scroll + dh {
                r.view.detail_scroll = row + 1 - dh;
            }
            if row < r.view.detail_scroll {
                r.view.detail_scroll = row;
            }
        }
    }

    fn find_update(&mut self, from_next: bool, dir: i32) {
        let Some(r) = self.repo_mut() else { return };
        let q = r.view.find.as_ref().map(|f| f.text()).unwrap_or_else(|| r.view.find_query.clone()).to_lowercase();
        r.view.find_query = q.clone();
        if q.is_empty() || r.nodes.is_empty() {
            return;
        }
        let n = r.nodes.len();
        let start = r.view.sel;
        for step in 0..n {
            let k = if from_next { step + 1 } else { step };
            let idx = (start as i64 + dir as i64 * k as i64).rem_euclid(n as i64) as usize;
            if node_matches(&r.nodes[idx], &q) {
                self.graph_select(idx);
                return;
            }
        }
        self.toast("No matches", true);
    }

    // -----------------------------------------------------------------------
    // SCM actions
    // -----------------------------------------------------------------------

    fn stage(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        let mut args = a(&["add", "-A", "--"]);
        args.extend(paths);
        self.op_active("Stage", args);
    }

    fn unstage(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        let unborn = self.repo().and_then(|r| r.status.as_ref()).map(|s| s.head_oid.is_none()).unwrap_or(false);
        let mut args = if unborn { a(&["rm", "--cached", "-r", "-q", "--"]) } else { a(&["reset", "-q", "--"]) };
        args.extend(paths);
        self.op_active("Unstage", args);
    }

    fn discard(&mut self, entries: Vec<FileEntry>) {
        if entries.is_empty() {
            return;
        }
        let (untracked, tracked): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| e.code == 'U');
        let what = if untracked.len() + tracked.len() == 1 {
            let e = untracked.first().or(tracked.first()).unwrap();
            if e.code == 'U' { format!("Are you sure you want to DELETE '{}'?\nThis is IRREVERSIBLE! This file will be FOREVER LOST.", e.path) } else { format!("Are you sure you want to discard changes in '{}'?", e.path) }
        } else {
            format!("Are you sure you want to discard ALL changes in {} files?\nThis is IRREVERSIBLE!", untracked.len() + tracked.len())
        };
        let d = Dialog::new("Discard Changes", what).danger().ok("Discard", move |app, _| {
            let mut steps = vec![];
            if !tracked.is_empty() {
                let mut s = a(&["checkout", "-q", "--"]);
                s.extend(tracked.into_iter().map(|e| e.path));
                steps.push(s);
            }
            if !untracked.is_empty() {
                let mut s = a(&["clean", "-f", "-q", "--"]);
                s.extend(untracked.into_iter().map(|e| e.path));
                steps.push(s);
            }
            app.op_steps("Discard", steps);
        });
        self.dialog = Some(d);
    }

    /// Paths of the files a Source Control row stands for (a group, a folder, a file).
    fn scm_row_paths(&self, row: &ScmRow) -> Vec<String> {
        let Some(st) = self.repo().and_then(|r| r.status.as_ref()) else { return vec![] };
        match row {
            ScmRow::Header(g) => st.group(*g).iter().map(|f| f.path.clone()).collect(),
            ScmRow::Dir(g, p, _, _) => {
                let prefix = format!("{p}/");
                st.group(*g).iter().filter(|f| f.path.starts_with(&prefix)).map(|f| f.path.clone()).collect()
            }
            ScmRow::File(g, k, _) => st.group(*g).get(*k).map(|f| vec![f.path.clone()]).unwrap_or_default(),
        }
    }

    /// Tick or untick "reviewed" on a row (all its files: ticked unless all already are).
    fn toggle_reviewed(&mut self, row: &ScmRow) {
        let paths = self.scm_row_paths(row);
        self.set_reviewed(paths);
    }

    fn set_reviewed(&mut self, paths: Vec<String>) {
        let Some(r) = self.repo_mut() else { return };
        if paths.is_empty() {
            return;
        }
        let on = !paths.iter().all(|p| r.reviewed.is(p));
        r.reviewed.set(&paths, on);
        self.dirty = true;
    }

    /// Alt+V in the file view: tick the open file and go to the next one not reviewed.
    fn editor_mark_reviewed(&mut self) {
        // A file of the open request: its own checkbox, then its next file.
        if self.pr_file_open() {
            let path = self.editor.as_ref().map(|e| e.path.clone()).unwrap_or_default();
            let Some(gd) = self.repo().map(|r| r.git_dir.clone()) else { return };
            let Some(p) = self.pulls_here_mut() else { return };
            let Some(n) = p.open.as_ref().map(|rv| rv.o.pr.number) else { return };
            let key = pr_key(p, n);
            let rv = p.open.as_mut().expect("open");
            rv.toggle_reviewed(&gd, &key, &path);
            if !rv.reviewed.contains(&path) {
                return self.toast(format!("{path}: no longer reviewed"), false);
            }
            self.toast(format!("✓ {path} reviewed"), false);
            return self.pr_step_file(&path, true, true);
        }
        let Some(e) = self.editor.as_ref() else { return };
        if !matches!(e.src, Rev::Work | Rev::Index) {
            return self.toast("Only changed files can be marked as reviewed", false);
        }
        let (repo, path) = (e.repo, e.path.clone());
        let Some(i) = self.idx(repo) else { return };
        let r = &mut self.repos[i];
        let on = !r.reviewed.is(&path);
        r.reviewed.set(std::slice::from_ref(&path), on);
        if !on {
            return self.toast(format!("{path}: no longer reviewed"), false);
        }
        // Next file not reviewed yet, across repositories, after this one.
        let files = self.review_files();
        let cur = files.iter().position(|(k, p, _)| self.repos[*k].id == repo && *p == path).unwrap_or(0);
        let n = files.len();
        let next = (1..=n).map(|d| files[(cur + d) % n.max(1)].clone()).find(|(k, p, _)| !self.repos[*k].reviewed.is(p));
        match next {
            Some((k, p, code)) => {
                self.toast(format!("✓ {path} reviewed"), false);
                if self.active != k {
                    self.set_active(k);
                }
                let target = DiffTarget::Working { path: p.clone(), staged: false, untracked: code == 'U' };
                self.show_file(k, target, code, format!("{p} (Working Tree)"), None);
                self.scm_reveal(&p);
                if let Some(e) = self.editor.as_mut().filter(|e| e.path == p && e.base.is_none()) {
                    e.land = Some(true);
                }
            }
            None => self.toast(format!("✓ {path} reviewed · nothing left to review"), false),
        }
    }

    pub fn scm_button(&mut self, row: ScmRow, btn: ScmBtn) {
        let Some(st) = self.repo().and_then(|r| r.status.clone()) else { return };
        match row {
            ScmRow::Header(_) | ScmRow::Dir(..) => {
                let (g, prefix) = match &row {
                    ScmRow::Dir(g, p, _, _) => (*g, Some(format!("{p}/"))),
                    ScmRow::Header(g) => (*g, None),
                    _ => unreachable!(),
                };
                let files: Vec<FileEntry> = st.group(g).iter().filter(|f| prefix.as_ref().is_none_or(|p| f.path.starts_with(p.as_str()))).cloned().collect();
                let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
                match btn {
                    ScmBtn::Stage => self.stage(paths),
                    ScmBtn::Unstage => self.unstage(paths),
                    ScmBtn::Discard => self.discard(files),
                }
            }
            ScmRow::File(g, k, _) => {
                let Some(f) = st.group(g).get(k).cloned() else { return };
                match btn {
                    ScmBtn::Stage => self.stage(vec![f.path]),
                    ScmBtn::Unstage => self.unstage(vec![f.path]),
                    ScmBtn::Discard => self.discard(vec![f]),
                }
            }
        }
    }

    /// Show a Source Control file in the file view (without moving the focus).
    pub fn open_scm_diff(&mut self, row: &ScmRow) {
        let Some((g, f)) = self.scm_entry(row) else { return };
        self.show_beside(Pane::Changes);
        let staged = g == Group::Staged;
        let title = format!("{} ({})", f.path, if staged { "Index" } else if f.code == 'U' { "Untracked" } else { "Working Tree" });
        let target = DiffTarget::Working { path: f.path.clone(), staged, untracked: f.code == 'U' };
        let code = if g == Group::Merge { '!' } else { f.code };
        self.show_file(self.active, target, code, title, None);
    }

    fn scm_select(&mut self, sel: usize) {
        let rows = self.scm_rows();
        if rows.is_empty() {
            return;
        }
        let sel = sel.min(rows.len() - 1);
        if let Some(r) = self.repo_mut() {
            r.scm.sel = sel;
        }
        self.ensure_scm_visible();
        if matches!(rows[sel], ScmRow::File(..)) {
            self.open_scm_diff(&rows[sel]);
        }
    }

    pub fn commit(&mut self, amend: bool, then: Option<&'static str>) {
        let i = self.active;
        let Some(r) = self.repos.get(i) else { return };
        let Some(st) = r.status.clone() else { return };
        let msg = r.scm.msg.text().trim().to_string();
        if !st.conflicts.is_empty() {
            self.dialog = Some(Dialog::info("Commit", "Resolve all merge conflicts (and stage the files) before committing."));
            return;
        }
        if msg.is_empty() && !amend {
            self.editing = Editing::Message;
            self.focus = Pane::Scm;
            self.toast("Please provide a commit message", true);
            return;
        }
        let build = move |stage_all: bool| {
            let mut steps: Vec<(Vec<String>, Option<String>)> = vec![];
            if stage_all {
                steps.push((a(&["add", "-A"]), None));
            }
            let mut c = a(&["commit"]);
            if amend {
                c.push("--amend".into());
            }
            if msg.is_empty() {
                c.push("--no-edit".into());
                steps.push((c, None));
            } else {
                c.extend(a(&["-F", "-"]));
                steps.push((c, Some(msg.clone())));
            }
            match then {
                Some("push") => steps.push((a(&["push"]), None)),
                Some("sync") => {
                    steps.push((a(&["pull"]), None));
                    steps.push((a(&["push"]), None));
                }
                _ => {}
            }
            steps
        };
        let label = if amend { "Commit (Amend)" } else { "Commit" };
        if st.staged.is_empty() && !amend && st.state.is_none() {
            if st.unstaged.is_empty() {
                self.toast("There are no changes to commit", true);
                return;
            }
            let d = Dialog::new("Commit", "There are no staged changes to commit.\n\nWould you like to stage all your changes and commit them directly?").ok("Yes", move |app, _| {
                app.editing = Editing::None;
                app.op(i, label, build(true), After::ClearMessage);
            });
            self.dialog = Some(d);
            return;
        }
        self.op(i, label, build(false), After::ClearMessage);
        self.editing = Editing::None;
    }

    pub fn primary_button(&self) -> (String, &'static str) {
        let Some(r) = self.repo() else { return ("✓ Commit".into(), "commit") };
        let Some(st) = &r.status else { return ("✓ Commit".into(), "commit") };
        if st.is_dirty() || st.state.is_some() || !r.scm.msg.is_empty() {
            let b = st.branch.clone().map(|b| format!(" on '{b}'")).unwrap_or_default();
            let _ = b;
            return ("✓ Commit".into(), "commit");
        }
        if st.branch.is_some() && st.upstream.is_none() && !r.remotes().is_empty() {
            return ("☁ Publish Branch".into(), "publish");
        }
        if st.ahead > 0 || st.behind > 0 {
            return (format!("⟳ Sync Changes {}↓ {}↑", st.behind, st.ahead), "sync");
        }
        ("✓ Commit".into(), "commit")
    }

    pub fn press_primary(&mut self) {
        match self.primary_button().1 {
            "publish" => self.push(self.active),
            "sync" => self.sync(self.active),
            _ => self.commit(false, None),
        }
    }

    pub fn fetch(&mut self, i: usize) {
        self.op(i, "Fetch", vec![(a(&["fetch", "--all", "--prune"]), None)], After::Nothing);
    }
    pub fn pull(&mut self, i: usize) {
        self.op(i, "Pull", vec![(a(&["pull"]), None)], After::Nothing);
    }
    pub fn sync(&mut self, i: usize) {
        self.op(i, "Sync", vec![(a(&["pull"]), None), (a(&["push"]), None)], After::Nothing);
    }
    pub fn push(&mut self, i: usize) {
        let Some(r) = self.repos.get(i) else { return };
        let st = r.status.clone().unwrap_or_default();
        match (&st.branch, &st.upstream) {
            (Some(b), None) => {
                let remotes = r.remotes();
                if remotes.is_empty() {
                    self.dialog = Some(Dialog::info("Publish Branch", "This repository has no remotes configured."));
                    return;
                }
                let b = b.clone();
                if remotes.len() == 1 {
                    let rem = remotes[0].clone();
                    self.op(i, "Publish Branch", vec![(a(&["push", "-u", &rem, &b]), None)], After::Nothing);
                } else {
                    let opts: Vec<&str> = remotes.iter().map(|s| s.as_str()).collect();
                    let d = Dialog::new("Publish Branch", format!("Select a remote to publish the branch '{b}' to:")).select("Remote", &opts, 0).ok("Publish", move |app, d| {
                        let rem = remotes[d.selected(0)].clone();
                        app.op(i, "Publish Branch", vec![(a(&["push", "-u", &rem, &b]), None)], After::Nothing);
                    });
                    self.dialog = Some(d);
                }
            }
            _ => self.op(i, "Push", vec![(a(&["push"]), None)], After::Nothing),
        }
    }

    // -----------------------------------------------------------------------
    // Menus
    // -----------------------------------------------------------------------

    fn copy(&mut self, text: String) {
        crate::copy_to_clipboard(&text);
        self.toast(format!("Copied: {}", text.chars().take(40).collect::<String>()), false);
    }

    pub fn repo_menu(&mut self, i: usize, x: u16, y: u16) {
        let path = self.repos[i].path.to_string_lossy().into_owned();
        let shell = crate::term::user_shell();
        let id = self.repos[i].id;
        let dir = self.repos[i].path.clone();
        let items = vec![
            item("Fetch", move |app| app.fetch(i)),
            item("Pull", move |app| app.pull(i)),
            item("Push", move |app| app.push(i)),
            item("Sync", move |app| app.sync(i)),
            MenuItem::sep(),
            item("Open Terminal Here", move |app| app.foreground = Some(Foreground { dir, program: shell, args: vec![], pause: false, repo: id })),
            item("Copy Path", move |app| app.copy(path)),
            MenuItem::sep(),
            item("Close Repository", move |app| app.close_repo(i)),
        ];
        self.menu = Some(Menu::new(x, y, items).titled(self.repos[i].name.clone()));
    }

    fn close_repo(&mut self, i: usize) {
        if i >= self.repos.len() {
            return;
        }
        self.repos.remove(i);
        if self.active >= self.repos.len() {
            self.active = self.repos.len().saturating_sub(1);
        } else if self.active > i {
            self.active -= 1;
        }
        if !self.repos.is_empty() {
            self.set_active(self.active);
        }
    }

    pub fn add_repo_dialog(&mut self) {
        let root = self.root.to_string_lossy().into_owned();
        let d = Dialog::new("Add Repository", "Path of a Git repository, or of a folder to scan for repositories:").text("Path", &format!("{root}/"), "").ok("Add", |app, d| {
            let p = PathBuf::from(shellexpand(&d.get_text(0)));
            let mut found = vec![];
            git::discover(&p, 3, &mut found);
            if found.is_empty() {
                app.toast(format!("No repositories found in {}", p.display()), true);
                return;
            }
            let mut last = None;
            for f in found {
                last = app.add_repo(f);
                if let Some(i) = last {
                    app.request_status(i);
                }
            }
            if let Some(i) = last {
                app.set_active(i);
            }
        });
        self.dialog = Some(d);
    }

    pub fn commit_dropdown(&mut self, x: u16, y: u16) {
        let i = self.active;
        let has_head = self.repo().and_then(|r| r.status.as_ref()).and_then(|s| s.head_oid.clone()).is_some();
        let mut items = vec![
            item("Commit", |app| app.commit(false, None)),
            item("Commit (Amend)", |app| app.commit(true, None)),
            item("Commit & Push", |app| app.commit(false, Some("push"))),
            item("Commit & Sync", |app| app.commit(false, Some("sync"))),
            MenuItem::sep(),
        ];
        if has_head {
            items.push(item("Undo Last Commit", move |app| {
                let d = Dialog::new("Undo Last Commit", "Undo the last commit? Its changes will be kept as staged changes.").ok("Undo", move |app, _| app.op(i, "Undo Last Commit", vec![(a(&["reset", "--soft", "HEAD~1"]), None)], After::Nothing));
                app.dialog = Some(d);
            }));
        }
        items.extend([
            MenuItem::sep(),
            item("Stage All Changes", |app| app.scm_group_action(Group::Changes, ScmBtn::Stage)),
            item("Unstage All Changes", |app| app.scm_group_action(Group::Staged, ScmBtn::Unstage)),
            item("Discard All Changes", |app| app.scm_group_action(Group::Changes, ScmBtn::Discard)),
            MenuItem::sep(),
            item("Stash…", |app| app.dlg_stash()),
            item("Pop Latest Stash", move |app| app.op(i, "Pop Stash", vec![(a(&["stash", "pop"]), None)], After::Nothing)),
            MenuItem::sep(),
            item("Pull", move |app| app.pull(i)),
            item("Push", move |app| app.push(i)),
            item("Fetch", move |app| app.fetch(i)),
        ]);
        self.menu = Some(Menu::new(x, y, items));
    }

    fn scm_group_action(&mut self, g: Group, b: ScmBtn) {
        if let Some(st) = self.repo().and_then(|r| r.status.as_ref()) {
            if !st.group(g).is_empty() {
                self.scm_button(ScmRow::Header(g), b);
            }
        }
    }

    pub fn scm_menu(&mut self, row: ScmRow, x: u16, y: u16) {
        let view_label = if self.tree_view { "View as List" } else { "View as Tree" };
        let paths = self.scm_row_paths(&row);
        let all_reviewed = !paths.is_empty() && self.repo().is_some_and(|r| paths.iter().all(|p| r.reviewed.is(p)));
        let rv = MenuItem { checked: Some(all_reviewed), hint: "r".into(), enabled: !paths.is_empty(), ..item("Reviewed", move |app| app.set_reviewed(paths)) };
        match row.clone() {
            ScmRow::Header(g) | ScmRow::Dir(g, ..) => {
                let what = if matches!(row, ScmRow::Dir(..)) { "in Folder" } else { "All Changes" };
                let mut items = vec![];
                let (r1, r2, r3) = (row.clone(), row.clone(), row.clone());
                match g {
                    Group::Staged => items.push(item(format!("Unstage {what}"), move |app| app.scm_button(r1, ScmBtn::Unstage))),
                    _ => {
                        items.push(item(format!("Stage {what}"), move |app| app.scm_button(r2, ScmBtn::Stage)));
                        if g == Group::Changes {
                            items.push(item(format!("Discard {what}"), move |app| app.scm_button(r3, ScmBtn::Discard)));
                        }
                    }
                }
                if let ScmRow::Dir(_, p, _, _) = &row {
                    let p = p.clone();
                    items.push(MenuItem::sep());
                    items.push(item("Copy Path", move |app| app.copy(p)));
                }
                items.push(MenuItem::sep());
                items.push(rv);
                items.push(item(view_label, |app| app.toggle_tree_view()));
                self.menu = Some(Menu::new(x, y, items));
            }
            ScmRow::File(g, _, _) => {
                let Some((_, f)) = self.scm_entry(&row) else { return };
                let (r0, r1, r2, r3, r4, r5) = (row.clone(), row.clone(), row.clone(), row.clone(), row.clone(), row.clone());
                let path = f.path.clone();
                let abs = self.repo().map(|r| r.path.join(&f.path)).unwrap_or_default();
                let (dir, id) = self.repo().map(|r| (r.path.clone(), r.id)).unwrap_or_default();
                let deleted = f.code == 'D';
                let r6 = row.clone();
                let mut items = vec![
                    item("Open Changes", move |app| app.open_scm_diff(&r0)),
                    MenuItem { hint: "e".into(), ..item("Open and Focus", move |app| {
                        app.open_scm_diff(&r6);
                        app.pin_tab();
                        app.focus_editor();
                    }) },
                    MenuItem { enabled: !deleted, ..item("Open in External Editor", move |app| app.open_external(dir, id, abs, 1, 1)) },
                    MenuItem::sep(),
                ];
                match g {
                    Group::Staged => items.push(item("Unstage Changes", move |app| app.scm_button(r1, ScmBtn::Unstage))),
                    Group::Merge => items.push(item("Stage Changes (Mark Resolved)", move |app| app.scm_button(r2, ScmBtn::Stage))),
                    Group::Changes => {
                        items.push(item("Stage Changes", move |app| app.scm_button(r3, ScmBtn::Stage)));
                        items.push(item("Discard Changes", move |app| app.scm_button(r4, ScmBtn::Discard)));
                    }
                }
                let _ = r5;
                if f.code == 'U' {
                    let p = path.clone();
                    items.push(item("Add to .gitignore", move |app| app.add_to_gitignore(&p)));
                }
                items.push(MenuItem::sep());
                items.push(rv);
                items.push(item("Copy Path", move |app| app.copy(path)));
                items.push(item(view_label, |app| app.toggle_tree_view()));
                self.menu = Some(Menu::new(x, y, items));
            }
        }
    }

    fn add_to_gitignore(&mut self, path: &str) {
        let Some(r) = self.repo() else { return };
        let gi = r.path.join(".gitignore");
        let mut s = std::fs::read_to_string(&gi).unwrap_or_default();
        if !s.is_empty() && !s.ends_with('\n') {
            s.push('\n');
        }
        s.push_str(&format!("/{path}\n"));
        match std::fs::write(&gi, s) {
            Ok(_) => self.toast(format!("Added '{path}' to .gitignore"), false),
            Err(e) => self.toast(format!("Failed: {e}"), true),
        }
        let i = self.active;
        self.repos[i].last_status = None;
    }

    pub fn graph_menu(&mut self, ni: usize, x: u16, y: u16) {
        let Some(r) = self.repo() else { return };
        let Some(node) = r.nodes.get(ni).cloned() else { return };
        let items = match &node.kind {
            NodeKind::Uncommitted => vec![
                item("Stash uncommitted changes…", |app| app.dlg_stash()),
                item("Reset uncommitted changes…", |app| {
                    let d = Dialog::new("Reset Uncommitted Changes", "Are you sure you want to reset the uncommitted changes to HEAD?")
                        .select("Mode", &["Mixed - Keep working tree, but reset index", "Hard - Discard all changes"], 0)
                        .danger()
                        .ok("Yes, reset", |app, d| {
                            let mode = if d.selected(0) == 0 { "--mixed" } else { "--hard" };
                            app.op_active("Reset", a(&["reset", mode, "HEAD"]));
                        });
                    app.dialog = Some(d);
                }),
                item("Clean untracked files…", |app| {
                    let d = Dialog::new("Clean Untracked Files", "Are you sure you want to clean all untracked files?").check("Clean untracked directories", false).danger().ok("Yes, clean", |app, d| {
                        app.op_active("Clean", if d.checked(0) { a(&["clean", "-f", "-d"]) } else { a(&["clean", "-f"]) });
                    });
                    app.dialog = Some(d);
                }),
                MenuItem::sep(),
                item("Stage All Changes", |app| app.scm_group_action(Group::Changes, ScmBtn::Stage)),
                item("Unstage All Changes", |app| app.scm_group_action(Group::Staged, ScmBtn::Unstage)),
                item("Open Source Control", |app| {
                    app.focus = Pane::Scm;
                    app.editing = Editing::Message;
                }),
            ],
            NodeKind::Stash { selector } => {
                let (s1, s2, s3, s4, s5) = (selector.clone(), selector.clone(), selector.clone(), selector.clone(), selector.clone());
                let hash = node.id.clone();
                vec![
                    item("Apply Stash…", move |app| app.dlg_stash_apply(s1, false)),
                    item("Create Branch from Stash…", move |app| {
                        let d = Dialog::new("Create Branch from Stash", format!("Create a branch from stash '{s2}':")).text("Name", "", "branch-name").ok("Create Branch", move |app, d| {
                            let n = d.get_text(0);
                            app.op_active("Stash Branch", a(&["stash", "branch", &n, &s2]));
                        });
                        app.dialog = Some(d);
                    }),
                    item("Pop Stash…", move |app| app.dlg_stash_apply(s3, true)),
                    item("Drop Stash…", move |app| {
                        let d = Dialog::new("Drop Stash", format!("Are you sure you want to drop the stash '{s4}'?")).danger().ok("Yes, drop", move |app, _| app.op_active("Drop Stash", a(&["stash", "drop", &s4])));
                        app.dialog = Some(d);
                    }),
                    MenuItem::sep(),
                    item("Copy Stash Name to Clipboard", move |app| app.copy(s5)),
                    item("Copy Stash Hash to Clipboard", move |app| app.copy(hash)),
                ]
            }
            NodeKind::Commit => self.commit_items(&node),
        };
        let title = match &node.kind {
            NodeKind::Commit => format!("Commit {}", short(&node.id)),
            NodeKind::Stash { selector } => selector.clone(),
            NodeKind::Uncommitted => "Uncommitted Changes".into(),
        };
        self.menu = Some(Menu::new(x, y, items).titled(title));
    }

    fn commit_items(&self, node: &Node) -> Vec<MenuItem> {
        let id = node.id.clone();
        let subject = node.subject.clone();
        let merge = node.parents.len() > 1;
        let parents = node.parents.clone();
        let (i1, i2, i3, i4, i5, i6, i7, i8, i9) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        let p2 = parents.clone();
        vec![
            item("Add Tag…", move |app| app.dlg_add_tag(i1)),
            item("Create Branch…", move |app| app.dlg_create_branch(i2)),
            MenuItem::sep(),
            item("Checkout…", move |app| {
                let d = Dialog::new("Checkout Commit", format!("Are you sure you want to checkout commit '{}'? This will result in a 'detached HEAD' state.", short(&i3))).ok("Yes, checkout", move |app, _| app.op_active("Checkout", a(&["checkout", &i3])));
                app.dialog = Some(d);
            }),
            item("Cherry Pick…", move |app| {
                let mut d = Dialog::new("Cherry Pick", format!("Are you sure you want to cherry pick commit '{}'?", short(&i4)));
                if merge {
                    let opts: Vec<String> = parents.iter().enumerate().map(|(k, p)| format!("{}: {}", k + 1, short(p))).collect();
                    let o: Vec<&str> = opts.iter().map(|s| s.as_str()).collect();
                    d = d.select("Parent (mainline)", &o, 0);
                }
                let off = if merge { 1 } else { 0 };
                d = d.check("Record Origin (-x)", false).check("No Commit", false).ok("Yes, cherry pick", move |app, d| {
                    let mut args = a(&["cherry-pick"]);
                    if merge {
                        args.extend(["-m".into(), (d.selected(0) + 1).to_string()]);
                    }
                    if d.checked(off) {
                        args.push("-x".into());
                    }
                    if d.checked(off + 1) {
                        args.push("--no-commit".into());
                    }
                    args.push(i4.clone());
                    app.op_active("Cherry Pick", args);
                });
                app.dialog = Some(d);
            }),
            item("Revert…", move |app| {
                let mut d = Dialog::new("Revert", format!("Are you sure you want to revert commit '{}'?", short(&i5)));
                if merge {
                    let opts: Vec<String> = p2.iter().enumerate().map(|(k, p)| format!("{}: {}", k + 1, short(p))).collect();
                    let o: Vec<&str> = opts.iter().map(|s| s.as_str()).collect();
                    d = d.select("Parent (mainline)", &o, 0);
                }
                d = d.ok("Yes, revert", move |app, d| {
                    let mut args = a(&["revert", "--no-edit"]);
                    if merge {
                        args.extend(["-m".into(), (d.selected(0) + 1).to_string()]);
                    }
                    args.push(i5.clone());
                    app.op_active("Revert", args);
                });
                app.dialog = Some(d);
            }),
            MenuItem::sep(),
            item("Merge into current branch…", move |app| app.dlg_merge(i6, "commit")),
            item("Rebase current branch on this Commit…", move |app| app.dlg_rebase(i7, "commit")),
            item("Reset current branch to this Commit…", move |app| app.dlg_reset(i8)),
            MenuItem::sep(),
            item("Copy Commit Hash to Clipboard", move |app| app.copy(i9)),
            item("Copy Commit Subject to Clipboard", move |app| app.copy(subject)),
        ]
    }

    pub fn ref_menu(&mut self, ni: usize, ri: usize, x: u16, y: u16) {
        let Some(r) = self.repo() else { return };
        let Some(node) = r.nodes.get(ni) else { return };
        let Some(rf) = node.refs.get(ri).cloned() else { return };
        let cur = r.current_branch();
        let commit = node.id.clone();
        let name = rf.name.clone();
        let items = match &rf.kind {
            RefKind::Local => {
                let is_cur = cur.as_deref() == Some(&name);
                let upstream = r.log.as_ref().and_then(|l| l.upstreams.get(&name).cloned());
                let (n1, n2, n3, n4, n5, n6, n7) = (name.clone(), name.clone(), name.clone(), name.clone(), name.clone(), name.clone(), name.clone());
                let mut v = vec![];
                if !is_cur {
                    v.push(item("Checkout Branch", move |app| app.op_active("Checkout", a(&["checkout", &n1]))));
                }
                v.push(item("Rename Branch…", move |app| {
                    let d = Dialog::new("Rename Branch", format!("Enter the new name for branch '{n2}':")).text("Name", &n2, "").ok("Rename Branch", move |app, d| {
                        let new = d.get_text(0);
                        app.op_active("Rename Branch", a(&["branch", "-m", &n2, &new]));
                    });
                    app.dialog = Some(d);
                }));
                if !is_cur {
                    v.push(item("Delete Branch…", move |app| {
                        let mut d = Dialog::new("Delete Branch", format!("Are you sure you want to delete the branch '{n3}'?")).check("Force Delete", false);
                        let up = upstream.clone();
                        if let Some(u) = &up {
                            d = d.check(&format!("Delete this branch on the remote ({u})"), false);
                        }
                        d = d.danger().ok("Yes, delete", move |app, d| {
                            let mut steps = vec![a(&["branch", if d.checked(0) { "-D" } else { "-d" }, &n3])];
                            if let Some(u) = &up {
                                if d.checked(1) {
                                    if let Some((rem, b)) = u.split_once('/') {
                                        steps.push(a(&["push", rem, "--delete", b]));
                                    }
                                }
                            }
                            app.op_steps("Delete Branch", steps);
                        });
                        app.dialog = Some(d);
                    }));
                    v.push(item("Merge into current branch…", move |app| app.dlg_merge(n4, "branch")));
                    v.push(item("Rebase current branch on Branch…", move |app| app.dlg_rebase(n5, "branch")));
                }
                v.push(item("Push Branch…", move |app| app.dlg_push_branch(n6)));
                v.push(item("Create Branch from here…", move |app| app.dlg_create_branch(commit)));
                v.push(MenuItem::sep());
                v.push(item("Copy Branch Name to Clipboard", move |app| app.copy(n7)));
                v
            }
            RefKind::Remote { remote } => {
                let remote = remote.clone();
                let bname = name.strip_prefix(&format!("{remote}/")).unwrap_or(&name).to_string();
                let (n1, n3, n4, n5, n6) = (name.clone(), name.clone(), name.clone(), name.clone(), name.clone());
                let (b1, b2, b3) = (bname.clone(), bname.clone(), bname.clone());
                let (r1, r2) = (remote.clone(), remote.clone());
                vec![
                    item("Checkout Branch…", move |app| app.dlg_checkout_remote(n1, b1)),
                    item("Delete Remote Branch…", move |app| {
                        let d = Dialog::new("Delete Remote Branch", format!("Are you sure you want to delete the remote branch '{r1}/{b2}'?")).danger().ok("Yes, delete", move |app, _| {
                            app.op_active("Delete Remote Branch", a(&["push", &r1, "--delete", &b2]));
                        });
                        app.dialog = Some(d);
                    }),
                    item("Merge into current branch…", move |app| app.dlg_merge(n3, "remote branch")),
                    item("Rebase current branch on Branch…", move |app| app.dlg_rebase(n4, "remote branch")),
                    item("Pull into current branch…", move |app| {
                        let d = Dialog::new("Pull into current branch", format!("Are you sure you want to pull '{n5}' into the current branch?")).check("Create a new commit even if fast-forward is possible", false).ok("Yes, pull", move |app, d| {
                            let mut args = a(&["pull", &r2, &b3]);
                            if d.checked(0) {
                                args.push("--no-ff".into());
                            }
                            app.op_active("Pull", args);
                        });
                        app.dialog = Some(d);
                    }),
                    MenuItem::sep(),
                    item("Copy Branch Name to Clipboard", move |app| app.copy(n6)),
                ]
            }
            RefKind::Tag => {
                let (t1, t2, t3) = (name.clone(), name.clone(), name.clone());
                let remotes = r.remotes();
                let rem2 = remotes.clone();
                vec![
                    item("Delete Tag…", move |app| {
                        let mut d = Dialog::new("Delete Tag", format!("Are you sure you want to delete the tag '{t1}'?"));
                        let first = remotes.first().cloned();
                        if let Some(r) = &first {
                            d = d.check(&format!("Also delete on remote ({r})"), false);
                        }
                        d = d.danger().ok("Yes, delete", move |app, d| {
                            let mut steps = vec![a(&["tag", "-d", &t1])];
                            if let Some(r) = &first {
                                if d.checked(0) {
                                    steps.push(a(&["push", r, "--delete", &format!("refs/tags/{t1}")]));
                                }
                            }
                            app.op_steps("Delete Tag", steps);
                        });
                        app.dialog = Some(d);
                    }),
                    item("Push Tag…", move |app| {
                        if rem2.is_empty() {
                            app.toast("No remotes configured", true);
                            return;
                        }
                        let opts: Vec<&str> = rem2.iter().map(|s| s.as_str()).collect();
                        let rems = rem2.clone();
                        let d = Dialog::new("Push Tag", format!("Push tag '{t2}' to remote:")).select("Remote", &opts, 0).ok("Push Tag", move |app, d| {
                            let rem = rems[d.selected(0)].clone();
                            app.op_active("Push Tag", a(&["push", &rem, &t2]));
                        });
                        app.dialog = Some(d);
                    }),
                    MenuItem::sep(),
                    item("Copy Tag Name to Clipboard", move |app| app.copy(t3)),
                ]
            }
        };
        self.menu = Some(Menu::new(x, y, items).titled(name));
    }

    pub fn branches_menu(&mut self, x: u16, y: u16) {
        let Some(r) = self.repo() else { return };
        let Some(log) = &r.log else { return };
        let cur = r.view.branch_filter.clone();
        let mut items = vec![MenuItem { checked: Some(cur.is_none()), ..item("Show All", |app| app.set_branch_filter(None)) }, MenuItem::sep()];
        let mut names = log.local_branches.clone();
        if r.view.show_remotes {
            names.extend(log.remote_branches.iter().cloned());
        }
        for b in names {
            let c = cur.as_deref() == Some(&b);
            let b2 = b.clone();
            items.push(MenuItem { checked: Some(c), ..item(b, move |app| app.set_branch_filter(Some(b2))) });
        }
        self.menu = Some(Menu::new(x, y, items).titled("Branches"));
    }

    fn set_branch_filter(&mut self, f: Option<String>) {
        let i = self.active;
        if let Some(r) = self.repos.get_mut(i) {
            r.view.branch_filter = f;
            r.view.expanded = None;
            r.view.scroll = 0;
            r.view.max = PAGE;
            self.request_log(i);
        }
    }

    // -----------------------------------------------------------------------
    // Dialogs (git-graph style)
    // -----------------------------------------------------------------------

    fn cur_branch_label(&self) -> String {
        self.repo().and_then(|r| r.current_branch()).unwrap_or_else(|| "HEAD".into())
    }

    fn dlg_add_tag(&mut self, id: String) {
        let remotes = self.repo().map(|r| r.remotes()).unwrap_or_default();
        let mut d = Dialog::new("Add Tag", format!("Add tag to commit {}:", short(&id)))
            .text("Name", "", "v1.0.0")
            .select("Type", &["Annotated", "Lightweight"], 0)
            .text("Message", "", "Optional");
        let first = remotes.first().cloned();
        if let Some(r) = &first {
            d = d.check(&format!("Push to remote ({r})"), false);
        }
        self.dialog = Some(d.ok("Add Tag", move |app, d| {
            let name = d.get_text(0);
            if name.is_empty() {
                app.toast("Tag name is required", true);
                return;
            }
            let msg = d.get_text(2);
            let mut steps = vec![if d.selected(1) == 0 {
                a(&["tag", "-a", &name, "-m", if msg.is_empty() { &name } else { &msg }, &id])
            } else {
                a(&["tag", &name, &id])
            }];
            if let Some(r) = &first {
                if d.checked(3) {
                    steps.push(a(&["push", r, &name]));
                }
            }
            app.op_steps("Add Tag", steps);
        }));
    }

    fn dlg_create_branch(&mut self, id: String) {
        let d = Dialog::new("Create Branch", format!("Create branch at {}:", short(&id))).text("Name", "", "feature/my-branch").check("Check out", true).ok("Create Branch", move |app, d| {
            let name = d.get_text(0);
            if name.is_empty() {
                app.toast("Branch name is required", true);
                return;
            }
            let args = if d.checked(1) { a(&["checkout", "-b", &name, &id]) } else { a(&["branch", &name, &id]) };
            app.op_active("Create Branch", args);
        });
        self.dialog = Some(d);
    }

    fn dlg_checkout_remote(&mut self, full: String, bname: String) {
        let exists = self.repo().and_then(|r| r.log.as_ref()).map(|l| l.local_branches.contains(&bname)).unwrap_or(false);
        let d = Dialog::new("Checkout Remote Branch", format!("Enter the name of the new branch you would like to create when checking out '{full}':")).text("Name", &bname, "").ok("Checkout Branch", move |app, d| {
            let name = d.get_text(0);
            if exists && name == bname {
                app.op_steps("Checkout", vec![a(&["checkout", &name]), a(&["merge", "--ff-only", &full])]);
            } else {
                app.op_active("Checkout", a(&["checkout", "-b", &name, "--track", &full]));
            }
        });
        self.dialog = Some(d);
    }

    fn dlg_merge(&mut self, target: String, kind: &'static str) {
        let cur = self.cur_branch_label();
        let shown = if kind == "commit" { short(&target) } else { target.clone() };
        let d = Dialog::new("Merge", format!("Are you sure you want to merge {kind} '{shown}' into '{cur}'?"))
            .check("Create a new commit even if fast-forward is possible", true)
            .check("Squash Commits", false)
            .check("No Commit", false)
            .ok("Yes, merge", move |app, d| {
                let mut args = a(&["merge"]);
                if d.checked(1) {
                    args.push("--squash".into());
                } else if d.checked(0) {
                    args.push("--no-ff".into());
                }
                if d.checked(2) {
                    args.push("--no-commit".into());
                }
                if !d.checked(1) && !d.checked(2) {
                    args.push("--no-edit".into());
                }
                args.push(target.clone());
                app.op_active("Merge", args);
            });
        self.dialog = Some(d);
    }

    fn dlg_rebase(&mut self, target: String, kind: &'static str) {
        let cur = self.cur_branch_label();
        let shown = if kind == "commit" { short(&target) } else { target.clone() };
        let d = Dialog::new("Rebase", format!("Are you sure you want to rebase '{cur}' on {kind} '{shown}'?"))
            .check("Launch Interactive Rebase in the terminal", false)
            .check("Ignore Date (non-interactive only)", false)
            .ok("Yes, rebase", move |app, d| {
                if d.checked(0) {
                    if let Some(r) = app.repo() {
                        app.foreground = Some(Foreground { dir: r.path.clone(), program: "git".into(), args: a(&["rebase", "-i", &target]), pause: true, repo: r.id });
                    }
                } else {
                    let mut args = a(&["rebase"]);
                    if d.checked(1) {
                        args.push("--ignore-date".into());
                    }
                    args.push(target.clone());
                    app.op_active("Rebase", args);
                }
            });
        self.dialog = Some(d);
    }

    fn dlg_reset(&mut self, id: String) {
        let cur = self.cur_branch_label();
        let d = Dialog::new("Reset", format!("Are you sure you want to reset '{cur}' to commit '{}'?", short(&id)))
            .select("Mode", &["Soft - Keep all changes, but reset head", "Mixed - Keep working tree, but reset index", "Hard - Discard all changes"], 1)
            .danger()
            .ok("Yes, reset", move |app, d| {
                let m = ["--soft", "--mixed", "--hard"][d.selected(0)];
                app.op_active("Reset", a(&["reset", m, &id]));
            });
        self.dialog = Some(d);
    }

    fn dlg_push_branch(&mut self, name: String) {
        let remotes = self.repo().map(|r| r.remotes()).unwrap_or_default();
        if remotes.is_empty() {
            self.toast("No remotes configured", true);
            return;
        }
        let opts: Vec<&str> = remotes.iter().map(|s| s.as_str()).collect();
        let rems = remotes.clone();
        let d = Dialog::new("Push Branch", format!("Are you sure you want to push the branch '{name}'?"))
            .select("Remote", &opts, 0)
            .check("Set Upstream", true)
            .check("Force Push (with lease)", false)
            .ok("Yes, push", move |app, d| {
                let mut args = a(&["push"]);
                if d.checked(1) {
                    args.push("-u".into());
                }
                if d.checked(2) {
                    args.push("--force-with-lease".into());
                }
                args.push(rems[d.selected(0)].clone());
                args.push(name.clone());
                app.op_active("Push Branch", args);
            });
        self.dialog = Some(d);
    }

    pub fn dlg_stash(&mut self) {
        let d = Dialog::new("Stash Uncommitted Changes", "Are you sure you want to stash the uncommitted changes?").text("Message", "", "Optional").check("Include Untracked", true).ok("Yes, stash", |app, d| {
            let mut args = a(&["stash", "push"]);
            if d.checked(1) {
                args.push("--include-untracked".into());
            }
            let m = d.get_text(0);
            if !m.is_empty() {
                args.extend(["-m".into(), m]);
            }
            app.op_active("Stash", args);
        });
        self.dialog = Some(d);
    }

    fn dlg_stash_apply(&mut self, sel: String, pop: bool) {
        let verb = if pop { "pop" } else { "apply" };
        let d = Dialog::new(if pop { "Pop Stash" } else { "Apply Stash" }, format!("Are you sure you want to {verb} the stash '{sel}'?")).check("Reinstate Index", false).ok(if pop { "Yes, pop" } else { "Yes, apply" }, move |app, d| {
            let mut args = a(&["stash", verb]);
            if d.checked(0) {
                args.push("--index".into());
            }
            args.push(sel.clone());
            app.op_active(if pop { "Pop Stash" } else { "Apply Stash" }, args);
        });
        self.dialog = Some(d);
    }

    pub fn state_action(&mut self, b: StateBtn) {
        let Some(st) = self.repo().and_then(|r| r.status.as_ref()).and_then(|s| s.state) else { return };
        let cmd = st.command();
        match b {
            StateBtn::Abort => {
                let d = Dialog::new(format!("Abort {}", st.label()), format!("Are you sure you want to abort the {cmd}?")).danger().ok("Yes, abort", move |app, _| {
                    app.op_active("Abort", a(&[cmd, "--abort"]));
                });
                self.dialog = Some(d);
            }
            StateBtn::Continue => {
                if st == RepoState::Merging {
                    self.commit(false, None);
                } else {
                    let i = self.active;
                    self.op(i, "Continue", vec![(a(&["-c", "core.editor=true", cmd, "--continue"]), None)], After::ClearMessage);
                }
            }
            StateBtn::Skip => self.op_active("Skip", a(&[cmd, "--skip"])),
        }
    }

    // -----------------------------------------------------------------------
    // Input: keyboard
    // -----------------------------------------------------------------------

    pub fn on_event(&mut self, ev: Event) {
        self.dirty = true;
        match ev {
            Event::Key(k) if k.kind != KeyEventKind::Release => self.on_key(k),
            Event::Mouse(m) => self.on_mouse(m),
            Event::Paste(s) => self.on_paste(&s),
            Event::Resize(..) => {}
            _ => self.dirty = false,
        }
    }

    fn on_paste(&mut self, s: &str) {
        if let Some(d) = &mut self.dialog {
            if let Some(Field::Text { edit, .. }) = d.fields.get_mut(d.focus) {
                edit.insert_str(s);
            }
            return;
        }
        if self.focus == Pane::Search && self.menu.is_none() {
            if let Some(f) = self.search.field {
                let e = match f {
                    crate::explore::SField::Query => &mut self.search.query,
                    crate::explore::SField::Include => &mut self.search.include,
                };
                e.insert_str(&s.replace('\n', " "));
                self.run_search();
                return;
            }
        }
        if matches!(self.focus, Pane::Terminal | Pane::Agents) && self.menu.is_none() {
            if let Some(t) = self.sessions_mut(self.focus).current_mut().and_then(|s| s.term.as_mut()) {
                t.paste(s);
            }
            return;
        }
        if self.editor_focused() && self.menu.is_none() {
            if let Some(e) = self.editor.as_mut() {
                match e.find.as_mut() {
                    Some(f) => {
                        f.insert_str(&s.replace('\n', " "));
                        e.find_query = f.text();
                        e.find_next(true, true);
                    }
                    None => {
                        e.insert_text(s);
                        e.ensure_visible();
                    }
                }
            }
            return;
        }
        match self.editing {
            Editing::Message => {
                if let Some(r) = self.repo_mut() {
                    r.scm.msg.insert_str(s);
                }
            }
            Editing::Find => {
                if let Some(f) = self.repo_mut().and_then(|r| r.view.find.as_mut()) {
                    f.insert_str(s);
                }
                self.find_update(false, 1);
            }
            Editing::Compose => {
                if let Some(c) = self.compose.as_mut() {
                    c.edit.insert_str(&s.replace('\n', " "));
                }
            }
            Editing::None => {}
        }
    }

    fn on_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);

        if self.dialog.is_some() {
            return self.dialog_key(k);
        }
        if self.menu.is_some() {
            return self.menu_key(k);
        }
        if let Some(sel) = self.settings {
            let n = SETTINGS.len();
            match k.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char(',') => self.settings = None,
                KeyCode::Up | KeyCode::Char('k') => self.settings = Some((sel + n - 1) % n),
                KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => self.settings = Some((sel + 1) % n),
                KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Right | KeyCode::Char('l') => self.setting_activate(sel),
                _ => {}
            }
            return;
        }
        if self.help {
            // Scroll keys move the help, anything else closes it.
            let page = self.areas.main.height.saturating_sub(4) as i32;
            match k.code {
                KeyCode::Char('j') | KeyCode::Down => self.help_scroll += 1,
                KeyCode::Char('k') | KeyCode::Up => self.help_scroll = self.help_scroll.saturating_sub(1),
                KeyCode::PageDown | KeyCode::Char(' ') => self.help_scroll += page as u16,
                KeyCode::PageUp => self.help_scroll = self.help_scroll.saturating_sub(page as u16),
                KeyCode::Home | KeyCode::Char('g') => self.help_scroll = 0,
                KeyCode::End | KeyCode::Char('G') => self.help_scroll = u16::MAX,
                _ => self.help = false,
            }
            return;
        }
        // Shells of the TERMINAL view: Alt+N new, Alt+W close, Alt+, / Alt+. switch.
        if self.focus == Pane::Terminal && self.mode == Mode::Normal && self.menu.is_none() && self.dialog.is_none() {
            let p = self.focus;
            match k.code {
                KeyCode::Char('n') if alt => return self.new_session(p),
                KeyCode::Char('w') if alt => {
                    let k = self.sessions(p).active;
                    return self.close_session(p, k);
                }
                KeyCode::Char(',') if alt => return self.sessions_mut(p).cycle(-1),
                KeyCode::Char('.') if alt => return self.sessions_mut(p).cycle(1),
                KeyCode::PageUp if ctrl => return self.sessions_mut(p).cycle(-1),
                KeyCode::PageDown if ctrl => return self.sessions_mut(p).cycle(1),
                _ => {}
            }
        }
        // Editor tabs: Ctrl+PageUp / Ctrl+PageDown (Alt+, / Alt+. where the terminal eats those).
        match k.code {
            KeyCode::PageUp if ctrl => return self.cycle_tab(-1),
            KeyCode::PageDown if ctrl => return self.cycle_tab(1),
            KeyCode::Char(',') if alt => return self.cycle_tab(-1),
            KeyCode::Char('.') if alt => return self.cycle_tab(1),
            _ => {}
        }
        // A review comment being written in the editor takes the keys first.
        if self.editing == Editing::Compose && self.mode == Mode::Normal {
            return self.compose_key(k);
        }
        if self.editor_focused() && self.mode == Mode::Normal && !self.editor_global_key(&k) {
            return self.editor_key(k);
        }
        // Typing in the search fields: only Alt+1-9 (tabs), Alt+arrows and F12 leave.
        let escape = alt && matches!(k.code, KeyCode::Char('1'..='9') | KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down);
        if self.focus == Pane::Search && self.search.field.is_some() && self.mode == Mode::Normal {
            if !escape && !(ctrl && k.code == KeyCode::Char('c')) {
                return self.search_key(k);
            }
        }
        // Terminals get every key but Alt+1-9 (tabs), Alt+arrows (focus) and
        // F12 (the agent drawer).
        if matches!(self.focus, Pane::Terminal | Pane::Agents) && self.mode == Mode::Normal {
            if !escape {
                return self.session_key(self.focus, k);
            }
        }
        if ctrl && k.code == KeyCode::Char('c') {
            if self.editing == Editing::Message {
                self.editing = Editing::None;
                return;
            }
            if self.focus == Pane::Output && self.out.sel.is_some() {
                return self.copy_output(None);
            }
            return self.quit();
        }
        if self.mode == Mode::Resize {
            return self.resize_key(k);
        }
        if self.mode == Mode::Pane {
            return self.pane_key(k);
        }
        if ctrl && k.code == KeyCode::Char('p') {
            self.mode = Mode::Pane;
            return;
        }
        if let KeyCode::F(n) = k.code {
            if self.fkey(n) {
                return;
            }
        }
        // zellij-style global bindings (work even while typing)
        if alt {
            match k.code {
                KeyCode::Char(c @ '1'..='9') => return self.goto_tab((c as u8 - b'1') as usize),
                KeyCode::Left => return self.focus_dir('h'),
                KeyCode::Right => return self.focus_dir('l'),
                KeyCode::Down => return self.focus_dir('j'),
                KeyCode::Up => return self.focus_dir('k'),
                KeyCode::Char('=') | KeyCode::Char('+') => return self.grow(0.03),
                KeyCode::Char('-') => return self.grow(-0.03),
                KeyCode::Char('f') => return self.toggle_max(),
                KeyCode::Char('n') => {
                    if self.repos.len() > 1 {
                        self.set_active((self.active + 1) % self.repos.len());
                    }
                    return;
                }
                KeyCode::Char('p') => {
                    if self.repos.len() > 1 {
                        self.set_active((self.active + self.repos.len() - 1) % self.repos.len());
                    }
                    return;
                }
                KeyCode::Enter if self.editing == Editing::Message => return self.commit(false, None),
                _ => {}
            }
        }
        if ctrl && k.code == KeyCode::Char('b') {
            return self.toggle_sidebar();
        }
        if ctrl && k.code == KeyCode::Char('n') {
            self.mode = Mode::Resize;
            self.editing = Editing::None;
            return;
        }

        match self.editing {
            Editing::Message => return self.message_key(k),
            Editing::Find => return self.find_key(k),
            Editing::Compose => return self.compose_key(k),
            Editing::None => {}
        }

        // Letters Files and Search use for themselves.
        let own = !alt
            && !ctrl
            && match self.focus {
                Pane::Explorer => matches!(k.code, KeyCode::Char('.' | '-' | '/')),
                Pane::Search => matches!(k.code, KeyCode::Char('i' | '/' | 'v' | '-')),
                _ => false,
            };
        if own {
            return if self.focus == Pane::Explorer { self.explorer_key(k) } else { self.search_key(k) };
        }
        match k.code {
            KeyCode::Char('q') => self.quit(),
            KeyCode::Char('?') => self.open_help(),
            KeyCode::Char(c @ '1'..='9') => self.goto_tab((c as u8 - b'1') as usize),
            KeyCode::Char('m') | KeyCode::Char('.') | KeyCode::Menu => self.context_menu(),
            KeyCode::Char('v') if self.focus != Pane::Changes => self.toggle_tree_view(),
            KeyCode::Char('I') => self.icon_menu(self.areas.main.x + 2, self.areas.main.y + 1),
            KeyCode::Tab => self.cycle_focus(1),
            KeyCode::BackTab => self.cycle_focus(-1),
            KeyCode::Char('[') => {
                if !self.repos.is_empty() {
                    self.set_active((self.active + self.repos.len() - 1) % self.repos.len());
                }
            }
            KeyCode::Char(']') => {
                if !self.repos.is_empty() {
                    self.set_active((self.active + 1) % self.repos.len());
                }
            }
            KeyCode::Char('i') => {
                self.focus = Pane::Scm;
                self.editing = Editing::Message;
            }
            KeyCode::Char('f') => self.fetch(self.active),
            KeyCode::Char('p') => self.pull(self.active),
            KeyCode::Char('P') => self.push(self.active),
            KeyCode::Char('S') => self.sync(self.active),
            KeyCode::Char('R') => self.refresh_all(),
            KeyCode::Char('z') => self.toggle_max(),
            KeyCode::Char('O') => {
                if self.focus == Pane::Output {
                    self.set_focus(Pane::Changes);
                } else {
                    self.show_output();
                }
            }
            KeyCode::Char('T') => self.theme_menu(self.areas.main.x + 2, self.areas.main.y + 1),
            KeyCode::Char(',') => self.open_settings(),
            KeyCode::Char('U') => match self.update {
                Some(_) => self.update_dialog(),
                None => {
                    self.toast("Checking for updates…", false);
                    self.check_updates(true);
                }
            },
            KeyCode::Char('/') => self.open_find(),
            KeyCode::Char('n') if self.focus == Pane::Graph => self.find_update(true, 1),
            KeyCode::Char('N') if self.focus == Pane::Graph => self.find_update(true, -1),
            _ => match self.focus {
                Pane::Repos => self.repos_key(k),
                Pane::Scm => self.scm_key(k),
                Pane::Graph => self.graph_key(k),
                Pane::Output => self.output_key(k),
                Pane::Changes if self.show_editor() => {}
                Pane::Changes => self.diff_key(k),
                Pane::Explorer => self.explorer_key(k),
                Pane::Search => self.search_key(k),
                p @ (Pane::Terminal | Pane::Agents) => self.session_key(p, k),
                Pane::Pulls => self.pulls_key(k),
            },
        }
    }

    pub fn refresh_all(&mut self) {
        for i in 0..self.repos.len() {
            self.repos[i].last_status = None;
            self.request_status(i);
        }
        let i = self.active;
        self.request_log(i);
        self.refresh_diff();
        self.toast("Refreshed", false);
    }

    fn open_find(&mut self) {
        self.focus = Pane::Graph;
        self.editing = Editing::Find;
        if let Some(r) = self.repo_mut() {
            let q = r.view.find_query.clone();
            r.view.find = Some(TextEdit::with_text(&q, false));
        }
    }

    fn find_key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Esc => {
                self.editing = Editing::None;
                if let Some(r) = self.repo_mut() {
                    r.view.find = None;
                }
            }
            KeyCode::Enter | KeyCode::Down => self.find_update(true, 1),
            KeyCode::Up => self.find_update(true, -1),
            _ => {
                if let Some(f) = self.repo_mut().and_then(|r| r.view.find.as_mut()) {
                    if f.handle_key(&k) {
                        self.find_update(false, 1);
                    }
                }
            }
        }
    }

    fn message_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => self.editing = Editing::None,
            KeyCode::Tab => {
                self.editing = Editing::None;
            }
            KeyCode::Enter if ctrl => self.commit(false, None),
            KeyCode::Char('s') if ctrl => self.commit(false, None),
            KeyCode::Down if !k.modifiers.contains(KeyModifiers::SHIFT) && self.repo().map(|r| r.scm.msg.row + 1 >= r.scm.msg.lines.len()).unwrap_or(true) => {
                self.editing = Editing::None;
            }
            KeyCode::Char(c @ ('c' | 'x')) if ctrl => {
                let Some(r) = self.repo_mut() else { return };
                let Some(text) = r.scm.msg.selected_text() else { return };
                if c == 'x' {
                    r.scm.msg.delete_selection();
                }
                crate::copy_to_clipboard(&text);
                self.clipboard = text;
            }
            KeyCode::Char('v') if ctrl => {
                let text = self.clipboard.clone();
                if let Some(r) = self.repo_mut() {
                    r.scm.msg.insert_str(&text);
                }
            }
            _ => {
                if let Some(r) = self.repo_mut() {
                    r.scm.msg.handle_key(&k);
                }
            }
        }
    }

    fn repos_key(&mut self, k: KeyEvent) {
        let n = self.repos.len();
        if n == 0 {
            if k.code == KeyCode::Char('a') {
                self.add_repo_dialog();
            }
            return;
        }
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => self.set_active((self.active + 1).min(n - 1)),
            KeyCode::Char('k') | KeyCode::Up => self.set_active(self.active.saturating_sub(1)),
            KeyCode::Home | KeyCode::Char('g') => self.set_active(0),
            KeyCode::End | KeyCode::Char('G') => self.set_active(n - 1),
            KeyCode::Enter | KeyCode::Char('l') => self.focus = Pane::Graph,
            KeyCode::Char('a') => self.add_repo_dialog(),
            KeyCode::Char('m') | KeyCode::Char('.') | KeyCode::Menu => {
                let y = self.areas.repos.y + 1 + self.active as u16;
                self.repo_menu(self.active, self.areas.repos.x + 4, y + 1);
            }
            _ => {}
        }
    }

    fn scm_key(&mut self, k: KeyEvent) {
        let rows = self.scm_rows();
        let sel = self.repo().map(|r| r.scm.sel).unwrap_or(0);
        let cur = rows.get(sel).cloned();
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => self.scm_select(sel + 1),
            KeyCode::Char('k') | KeyCode::Up => {
                if sel == 0 {
                    self.editing = Editing::Message;
                } else {
                    self.scm_select(sel - 1)
                }
            }
            KeyCode::Char('g') | KeyCode::Home => self.scm_select(0),
            KeyCode::Char('G') | KeyCode::End => self.scm_select(rows.len().saturating_sub(1)),
            KeyCode::Char('s') if ctrl => self.commit(false, None),
            KeyCode::Enter if ctrl => self.commit(false, None),
            KeyCode::Char('c') => self.press_primary(),
            KeyCode::Char('e') | KeyCode::Enter if !ctrl && matches!(cur, Some(ScmRow::File(..))) => {
                if let Some(row) = cur {
                    self.open_scm_diff(&row);
                    self.pin_tab();
                    self.focus_editor();
                }
            }
            KeyCode::Char('E') => {
                if let Some(row @ ScmRow::File(..)) = cur {
                    if let (Some((_, f)), Some(r)) = (self.scm_entry(&row), self.repo()) {
                        let (dir, id, abs) = (r.path.clone(), r.id, r.path.join(&f.path));
                        self.open_external(dir, id, abs, 1, 1);
                    }
                }
            }
            KeyCode::Char('a') => self.scm_group_action(Group::Changes, ScmBtn::Stage),
            KeyCode::Char('r') => {
                if let Some(row) = cur.clone() {
                    self.toggle_reviewed(&row);
                }
            }
            KeyCode::Char('u') => self.scm_group_action(Group::Staged, ScmBtn::Unstage),
            KeyCode::Enter => match cur {
                Some(ScmRow::Header(g)) => self.toggle_group(g),
                Some(ScmRow::Dir(g, p, _, _)) => self.toggle_dir(g, &p),
                Some(row) => self.open_scm_diff(&row),
                None => self.editing = Editing::Message,
            },
            KeyCode::Char(' ') | KeyCode::Char('s') => match cur {
                Some(row) => {
                    let g = match &row {
                        ScmRow::Header(g) | ScmRow::Dir(g, ..) | ScmRow::File(g, ..) => *g,
                    };
                    self.scm_button(row, if g == Group::Staged { ScmBtn::Unstage } else { ScmBtn::Stage });
                }
                None => {}
            },
            KeyCode::Char('d') | KeyCode::Delete => {
                if let Some(row @ (ScmRow::File(Group::Changes, ..) | ScmRow::Header(Group::Changes) | ScmRow::Dir(Group::Changes, ..))) = cur {
                    self.scm_button(row, ScmBtn::Discard);
                }
            }
            KeyCode::Char('m') | KeyCode::Char('.') | KeyCode::Menu => {
                if let Some(row) = cur {
                    let y = self.areas.scm_list.y + (sel.saturating_sub(self.repo().map(|r| r.scm.scroll).unwrap_or(0))) as u16;
                    self.scm_menu(row, self.areas.scm_list.x + 4, y + 1);
                }
            }
            KeyCode::Char('h') | KeyCode::Left => match cur {
                Some(ScmRow::Header(g)) => self.set_group_collapsed(g, true),
                Some(ScmRow::Dir(g, p, _, _)) => self.set_dir_collapsed(g, &p, true),
                // On a file: jump to its parent folder / group header (like VSCode).
                Some(ScmRow::File(_, _, depth)) => {
                    if let Some(parent) = rows[..sel].iter().rposition(|r| match r {
                        ScmRow::Dir(_, _, _, d) => *d < depth,
                        ScmRow::Header(_) => true,
                        _ => false,
                    }) {
                        self.scm_select(parent);
                    }
                }
                None => {}
            },
            KeyCode::Char('l') | KeyCode::Right => match cur {
                Some(ScmRow::Header(g)) => self.set_group_collapsed(g, false),
                Some(ScmRow::Dir(g, p, _, _)) => self.set_dir_collapsed(g, &p, false),
                _ => {}
            },
            _ => {}
        }
    }

    pub fn toggle_tree_view(&mut self) {
        self.tree_view = !self.tree_view;
        crate::theme::config_set("file_view", toml::Value::String(if self.tree_view { "tree" } else { "list" }.into()));
        self.clamp_scm();
        self.toast(if self.tree_view { "Files shown as a tree" } else { "Files shown as a list" }, false);
    }

    /// File icon set picker, with live preview like the color theme picker.
    pub fn icon_menu(&mut self, x: u16, y: u16) {
        let cur = crate::icons::style();
        self.icons_orig = Some(cur.to_string());
        let items: Vec<MenuItem> = crate::icons::STYLES
            .iter()
            .zip(crate::icons::STYLE_DESC)
            .map(|(name, desc)| {
                let n = name.to_string();
                MenuItem {
                    hint: format!("{}  {desc}", crate::icons::sample(name)),
                    checked: Some(*name == cur),
                    ..item(*name, move |app| {
                        crate::icons::set_style(&n);
                        crate::theme::config_set("icons", toml::Value::String(n.clone()));
                        app.icons_orig = None;
                        app.toast(format!("File icons: {n}"), false);
                    })
                }
            })
            .collect();
        let sel = items.iter().position(|i| i.checked == Some(true)).unwrap_or(0);
        let mut m = Menu::new(x, y, items).titled("File Icon Theme");
        m.sel = sel;
        m.theme_preview = true;
        self.menu = Some(m);
    }

    pub fn toggle_dir(&mut self, g: Group, path: &str) {
        let key = format!("{g:?}/{path}");
        let c = self.repo().map(|r| r.scm.dir_collapsed.contains(&key)).unwrap_or(false);
        self.set_dir_collapsed(g, path, !c);
    }

    fn set_dir_collapsed(&mut self, g: Group, path: &str, c: bool) {
        let key = format!("{g:?}/{path}");
        if let Some(r) = self.repo_mut() {
            if c {
                r.scm.dir_collapsed.insert(key);
            } else {
                r.scm.dir_collapsed.remove(&key);
            }
        }
        self.clamp_scm();
    }

    fn group_index(g: Group) -> usize {
        match g {
            Group::Merge => 0,
            Group::Staged => 1,
            Group::Changes => 2,
        }
    }

    pub fn toggle_group(&mut self, g: Group) {
        if let Some(r) = self.repo_mut() {
            let gi = Self::group_index(g);
            r.scm.collapsed[gi] = !r.scm.collapsed[gi];
        }
        self.clamp_scm();
    }

    fn set_group_collapsed(&mut self, g: Group, c: bool) {
        if let Some(r) = self.repo_mut() {
            r.scm.collapsed[Self::group_index(g)] = c;
        }
        self.clamp_scm();
    }

    fn graph_key(&mut self, k: KeyEvent) {
        let Some(r) = self.repo() else { return };
        let sel = r.view.sel;
        let n = r.nodes.len();
        let page = (self.areas.graph_list.height as usize).max(2) - 1;
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => self.graph_select(sel + 1),
            KeyCode::Char('k') | KeyCode::Up => self.graph_select(sel.saturating_sub(1)),
            KeyCode::Char('d') if ctrl => self.graph_select(sel + page / 2),
            KeyCode::Char('u') if ctrl => self.graph_select(sel.saturating_sub(page / 2)),
            KeyCode::PageDown => self.graph_select(sel + page),
            KeyCode::PageUp => self.graph_select(sel.saturating_sub(page)),
            KeyCode::Char('g') | KeyCode::Home => self.graph_select(0),
            KeyCode::Char('G') | KeyCode::End => self.graph_select(n.saturating_sub(1)),
            KeyCode::Enter | KeyCode::Char(' ') => {
                // On an expanded commit with a file selected, Enter opens that file's diff.
                let open_file = self.repo().filter(|r| r.view.expanded.is_some() && r.nodes.get(sel).map(|n| &n.id) == r.view.expanded.as_ref()).and_then(|r| r.view.detail_sel);
                match (k.code, open_file) {
                    (KeyCode::Enter, Some(f)) => {
                        self.open_detail_file(f);
                        self.pin_tab();
                        self.focus_editor();
                    }
                    _ => self.toggle_expand(sel),
                }
            }
            KeyCode::Char('l') | KeyCode::Right => {
                if self.repo().is_some_and(|r| r.view.expanded.is_some() && r.nodes.get(sel).map(|n| &n.id) == r.view.expanded.as_ref()) {
                    self.move_detail_sel(1);
                } else {
                    self.toggle_expand(sel);
                }
            }
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left => {
                if let Some(r) = self.repo_mut() {
                    r.view.expanded = None;
                    r.view.details = None;
                    r.view.detail_sel = None;
                }
                self.ensure_graph_visible();
            }
            KeyCode::Char('y') => {
                if let Some(id) = self.repo().and_then(|r| r.nodes.get(sel)).filter(|n| n.kind == NodeKind::Commit).map(|n| n.id.clone()) {
                    self.copy(id);
                }
            }
            KeyCode::Char('J') => self.move_detail_sel(1),
            KeyCode::Char('K') => self.move_detail_sel(-1),
            KeyCode::Char('b') => {
                if let Some(id) = self.repo().and_then(|r| r.nodes.get(sel)).filter(|n| n.kind == NodeKind::Commit).map(|n| n.id.clone()) {
                    self.dlg_create_branch(id);
                }
            }
            KeyCode::Char('t') => {
                if let Some(id) = self.repo().and_then(|r| r.nodes.get(sel)).filter(|n| n.kind == NodeKind::Commit).map(|n| n.id.clone()) {
                    self.dlg_add_tag(id);
                }
            }
            KeyCode::Char('o') => self.checkout_node(sel),
            KeyCode::Char('c') => self.toggle_compact(),
            KeyCode::Char('r') => {
                let i = self.active;
                if let Some(r) = self.repos.get_mut(i) {
                    r.view.show_remotes = !r.view.show_remotes;
                }
                self.request_log(i);
            }
            _ => {}
        }
    }

    pub fn toggle_compact(&mut self) {
        self.graph_compact = !self.graph_compact;
        crate::theme::config_set("compact_graph", toml::Value::Boolean(self.graph_compact));
        self.ensure_graph_visible();
    }

    /// Checkout the first local branch on a node, falling back to the commit.
    fn checkout_node(&mut self, ni: usize) {
        let Some(node) = self.repo().and_then(|r| r.nodes.get(ni)).cloned() else { return };
        if node.kind != NodeKind::Commit {
            return;
        }
        if let Some(b) = node.refs.iter().find(|r| r.kind == RefKind::Local) {
            self.op_active("Checkout", a(&["checkout", &b.name]));
        } else if let Some(rb) = node.refs.iter().find(|r| matches!(r.kind, RefKind::Remote { .. })) {
            let RefKind::Remote { remote } = &rb.kind else { return };
            let b = rb.name.strip_prefix(&format!("{remote}/")).unwrap_or(&rb.name).to_string();
            self.dlg_checkout_remote(rb.name.clone(), b);
        } else {
            let id = node.id.clone();
            let d = Dialog::new("Checkout Commit", format!("Are you sure you want to checkout commit '{}'? This will result in a 'detached HEAD' state.", short(&id))).ok("Yes, checkout", move |app, _| app.op_active("Checkout", a(&["checkout", &id])));
            self.dialog = Some(d);
        }
    }

    fn diff_key(&mut self, k: KeyEvent) {
        if matches!(k.code, KeyCode::Char('e') | KeyCode::Enter | KeyCode::Char('x')) {
            return self.edit_from_diff();
        }
        let page = (self.areas.diff_body.height as usize).max(2) - 1;
        let n = self.diff.lines.len();
        let d = &mut self.diff;
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => d.scroll = (d.scroll + 1).min(n.saturating_sub(1)),
            KeyCode::Char('k') | KeyCode::Up => d.scroll = d.scroll.saturating_sub(1),
            KeyCode::Char('h') | KeyCode::Left => self.diff_side(-4),
            KeyCode::Char('l') | KeyCode::Right => self.diff_side(4),
            KeyCode::PageDown | KeyCode::Char(' ') => d.scroll = (d.scroll + page).min(n.saturating_sub(1)),
            KeyCode::PageUp => d.scroll = d.scroll.saturating_sub(page),
            KeyCode::Char('g') | KeyCode::Home => d.scroll = 0,
            KeyCode::Char('G') | KeyCode::End => d.scroll = n.saturating_sub(page),
            KeyCode::Char('}') => {
                if let Some(p) = d.lines.iter().enumerate().skip(d.scroll + 1).find(|(_, l)| l.kind == DiffKind::Hunk).map(|(i, _)| i) {
                    d.scroll = p;
                }
            }
            KeyCode::Char('{') => {
                if let Some(p) = d.lines.iter().enumerate().take(d.scroll).rev().find(|(_, l)| l.kind == DiffKind::Hunk).map(|(i, _)| i) {
                    d.scroll = p;
                }
            }
            _ => {}
        }
    }

    fn menu_key(&mut self, k: KeyEvent) {
        let Some(m) = &mut self.menu else { return };
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => self.close_menu(),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                m.move_sel(1);
                self.preview_theme();
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                m.move_sel(-1);
                self.preview_theme();
            }
            KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Char('l') => {
                let s = m.sel;
                self.run_menu_item(s);
            }
            KeyCode::Home | KeyCode::Char('g') => {
                m.select_edge(false);
                self.preview_theme();
            }
            KeyCode::End | KeyCode::Char('G') => {
                m.select_edge(true);
                self.preview_theme();
            }
            // 1-9 run the n-th entry (numbers are shown in the menu).
            KeyCode::Char(c @ '1'..='9') => {
                if let Some(i) = m.numbered().get((c as u8 - b'1') as usize).copied() {
                    self.run_menu_item(i);
                }
            }
            // Other letters jump to the next entry starting with that letter.
            KeyCode::Char(c) if c.is_alphabetic() => {
                let n = m.items.len();
                let lc = c.to_lowercase().next().unwrap_or(c);
                if let Some(i) = (1..=n).map(|d| (m.sel + d) % n).find(|&i| m.items[i].enabled && !m.items[i].is_sep() && m.items[i].label.to_lowercase().starts_with(lc)) {
                    m.sel = i;
                    self.preview_theme();
                }
            }
            _ => {}
        }
    }

    fn run_menu_item(&mut self, i: usize) {
        let Some(mut m) = self.menu.take() else { return };
        if let Some(it) = m.items.get_mut(i) {
            if it.enabled {
                if let Some(f) = it.action.take() {
                    f(self);
                    return;
                }
            }
        }
        self.menu = Some(m);
    }

    fn dialog_key(&mut self, k: KeyEvent) {
        let Some(d) = &mut self.dialog else { return };
        let n = d.n_focus();
        match k.code {
            KeyCode::Esc => self.dialog = None,
            KeyCode::Tab | KeyCode::Down => d.focus = (d.focus + 1) % n,
            KeyCode::BackTab | KeyCode::Up => d.focus = (d.focus + n - 1) % n,
            KeyCode::Enter => {
                if d.cancel && d.focus == d.ok_index() + 1 {
                    self.dialog = None;
                } else {
                    self.dialog_ok();
                }
            }
            _ => {
                let focus = d.focus;
                match d.fields.get_mut(focus) {
                    Some(Field::Text { edit, .. }) => {
                        edit.handle_key(&k);
                    }
                    Some(Field::Check { checked, .. }) => {
                        if k.code == KeyCode::Char(' ') {
                            *checked = !*checked;
                        }
                    }
                    Some(Field::Select { options, sel, .. }) => match k.code {
                        KeyCode::Left | KeyCode::Char('h') => *sel = (*sel + options.len() - 1) % options.len(),
                        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => *sel = (*sel + 1) % options.len(),
                        _ => {}
                    },
                    None => {
                        if matches!(k.code, KeyCode::Left | KeyCode::Right) && d.cancel {
                            d.focus = if d.focus == d.ok_index() { d.ok_index() + 1 } else { d.ok_index() };
                        }
                    }
                }
            }
        }
    }

    fn dialog_ok(&mut self) {
        let Some(mut d) = self.dialog.take() else { return };
        if let Some(f) = d.on_ok.take() {
            f(self, &d);
        }
    }

    fn resize_key(&mut self, k: KeyEvent) {
        use crate::dock::Dir;
        let step = 0.02;
        match k.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('n') | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                self.save_layout();
            }
            // Move the focused group's right / bottom border (its left / top one at the edge).
            KeyCode::Char('h') | KeyCode::Left => self.dock.grow(self.focus, Dir::Row, -step),
            KeyCode::Char('l') | KeyCode::Right => self.dock.grow(self.focus, Dir::Row, step),
            KeyCode::Char('k') | KeyCode::Up => self.dock.grow(self.focus, Dir::Col, -step),
            KeyCode::Char('j') | KeyCode::Down => self.dock.grow(self.focus, Dir::Col, step),
            KeyCode::Char('+') | KeyCode::Char('=') => self.grow(step),
            KeyCode::Char('-') => self.grow(-step),
            KeyCode::Tab => self.cycle_focus(1),
            // Graph table columns: c picks the column, < > narrow / widen it.
            KeyCode::Char('c') => {
                self.focus = Pane::Graph;
                self.col_target = (self.col_target + 1) % 4;
                self.toast(format!("Resizing the {} column with < >", COL_NAMES[self.col_target]), false);
            }
            KeyCode::Char('<') | KeyCode::Char(',') => self.resize_column(self.col_target, -1),
            KeyCode::Char('>') | KeyCode::Char('.') => self.resize_column(self.col_target, 1),
            KeyCode::Char('0') => {
                self.graph_cols = DEFAULT_COLS;
                self.save_columns();
            }
            _ => {}
        }
    }

    /// Grow (or shrink) the focused pane in both directions.
    fn grow(&mut self, d: f32) {
        self.dock.grow(self.focus, crate::dock::Dir::Row, d);
        self.dock.grow(self.focus, crate::dock::Dir::Col, d);
        if self.mode != Mode::Resize {
            self.save_layout();
        }
    }

    fn toggle_max(&mut self) {
        self.maximized = if self.maximized == Some(self.focus) { None } else { Some(self.focus) };
    }

    fn set_focus(&mut self, p: Pane) {
        if p != Pane::Scm && self.editing == Editing::Message {
            self.editing = Editing::None;
        }
        if p != Pane::Graph && self.editing == Editing::Find {
            self.editing = Editing::None;
        }
        if !self.visible(p) {
            self.reveal(p);
        }
        self.focus = p;
        if let Some(m) = self.maximized {
            if m != p {
                self.maximized = Some(p);
            }
        }
    }

    /// Move the focus to the visible pane in direction `d` (h j k l), by position on screen.
    fn focus_dir(&mut self, d: char) {
        let rects: Vec<(Pane, Rect)> = self.placed.groups.iter().filter_map(|(g, r)| self.dock.group(*g).map(|g| (g.view(), *r))).collect();
        let Some(cur) = rects.iter().find(|(p, _)| *p == self.focus).map(|(_, r)| *r) else { return };
        let (cx, cy) = (cur.x as i32 + cur.width as i32 / 2, cur.y as i32 + cur.height as i32 / 2);
        let mut best: Option<(i32, Pane)> = None;
        for (p, r) in rects {
            if p == self.focus || r.area() == 0 {
                continue;
            }
            let ok = match d {
                'h' => r.right() <= cur.x + 1,
                'l' => r.x + 1 >= cur.right(),
                'k' => r.bottom() <= cur.y + 1,
                _ => r.y + 1 >= cur.bottom(),
            };
            if !ok {
                continue;
            }
            // Nearest along the direction, then the most overlapping across it.
            let (rx, ry) = (r.x as i32 + r.width as i32 / 2, r.y as i32 + r.height as i32 / 2);
            let dist = if matches!(d, 'h' | 'l') { (rx - cx).abs() * 4 + (ry - cy).abs() } else { (ry - cy).abs() * 4 + (rx - cx).abs() };
            if best.is_none_or(|(b, _)| dist < b) {
                best = Some((dist, p));
            }
        }
        if let Some((_, p)) = best {
            self.set_focus(p);
        }
    }

    /// Set a graph column edge to screen column `x` while dragging.
    fn drag_column(&mut self, k: usize, x: u16) {
        let c = self.areas.gcols;
        let desc_room = c[1].1.saturating_sub(20);
        if k == 0 {
            let w = (x + self.side[Pane::Graph.index()].off).saturating_sub(c[0].0).max(4);
            self.graph_cols[0] = w.min(c[0].1 + desc_room);
        } else {
            let (cx, cw) = c[k + 1];
            if cw == 0 {
                return;
            }
            let right = cx + cw;
            let w = right.saturating_sub(x + 1).max(4);
            self.graph_cols[k] = w.min(cw + desc_room);
        }
    }

    fn save_columns(&mut self) {
        let v = self.graph_cols.iter().map(|w| toml::Value::Integer(*w as i64)).collect();
        crate::theme::config_set("graph_columns", toml::Value::Array(v));
    }

    /// Grow/shrink a graph column from the keyboard.
    fn resize_column(&mut self, k: usize, d: i32) {
        let cur = if k == 0 && self.graph_cols[0] == 0 { self.areas.gcols[0].1 } else { self.graph_cols[k] };
        let min = if k == 0 { 4 } else { 0 };
        self.graph_cols[k] = (cur as i32 + d).clamp(min, 120) as u16;
        self.save_columns();
        let w = self.graph_cols[k];
        self.toast(format!("{} column: {}", COL_NAMES[k], if w == 0 { "hidden".to_string() } else { format!("{w} cols") }), false);
    }

    pub fn header_menu(&mut self, x: u16, y: u16) {
        let mut items = vec![];
        for k in 1..4 {
            let on = self.graph_cols[k] > 0;
            let mut it = item(COL_NAMES[k], move |app: &mut App| {
                app.graph_cols[k] = if on { 0 } else { DEFAULT_COLS[k] };
                app.save_columns();
            });
            it.checked = Some(on);
            items.push(it);
        }
        items.push(MenuItem::sep());
        items.push(item("Fit Graph Column to Lanes", |app: &mut App| {
            app.graph_cols[0] = 0;
            app.save_columns();
        }));
        items.push(item("Reset Column Widths", |app: &mut App| {
            app.graph_cols = DEFAULT_COLS;
            app.save_columns();
        }));
        let mut m = Menu::new(x, y, items);
        m.title = Some("Columns".into());
        self.menu = Some(m);
    }

    /// Open the context menu of whatever is selected in the focused pane.
    fn context_menu(&mut self) {
        match self.focus {
            Pane::Repos => {
                let y = self.areas.repos.y + 1 + self.active.saturating_sub(self.repos_scroll) as u16;
                self.repo_menu(self.active, self.areas.repos.x + 4, y + 1);
            }
            Pane::Scm => {
                let sel = self.repo().map(|r| r.scm.sel).unwrap_or(0);
                if let Some(row) = self.scm_rows().get(sel).cloned() {
                    let y = self.areas.scm_list.y + (sel.saturating_sub(self.repo().map(|r| r.scm.scroll).unwrap_or(0))) as u16;
                    self.scm_menu(row, self.areas.scm_list.x + 4, y + 1);
                }
            }
            Pane::Graph => {
                let Some(sel) = self.repo().map(|r| r.view.sel) else { return };
                let rows = self.drows();
                let scroll = self.repo().map(|r| r.view.scroll).unwrap_or(0);
                let pos = rows.iter().position(|d| *d == DRow::Node(sel)).unwrap_or(0);
                let y = self.areas.graph_list.y + pos.saturating_sub(scroll) as u16;
                self.graph_menu(sel, self.areas.graph_list.x + 10, y + 1);
            }
            Pane::Output => {
                let r = self.areas.of(Pane::Output);
                self.output_menu(r.x + 4, r.y + 2);
            }
            Pane::Explorer | Pane::Search | Pane::Terminal | Pane::Agents => {}
            Pane::Pulls => self.pulls_menu(),
            Pane::Changes if self.show_editor() => {
                let (x, y) = (self.areas.editor_text.x + 2, self.areas.editor_text.y + 1);
                self.editor_menu(x, y);
            }
            Pane::Changes => {
                if self.editor.is_some() {
                    let items = vec![MenuItem { hint: "x".into(), ..item("Show File View", |app| app.toggle_patch_view()) }];
                    self.menu = Some(Menu::new(self.areas.diff.x + 4, self.areas.diff.y + 2, items));
                }
            }
        }
    }

    /// Click or drag in the OUTPUT text at screen row `y`. A double click on a
    /// command selects it with its output.
    fn output_mouse(&mut self, y: u16, drag: bool, dbl: bool) {
        let body = self.areas.out_body;
        let n = self.out.lines.len();
        if n == 0 {
            return;
        }
        if drag {
            // Dragging past the edges scrolls.
            if y < body.y {
                self.out.follow = false;
                self.out.scroll = self.out.scroll.saturating_sub(1);
            } else if y >= body.bottom() {
                self.out.scroll += 1;
            }
        }
        let row = (y.clamp(body.y, body.bottom().saturating_sub(1)) - body.y) as usize;
        let i = (self.out.scroll + row).min(n - 1);
        if drag {
            if let Some(s) = self.out.sel.as_mut() {
                s.1 = i;
            }
            return;
        }
        if dbl {
            let start = self.out.lines[..=i].iter().rposition(|l| l.is_command()).unwrap_or(i);
            let end = self.out.lines[start + 1..].iter().position(|l| l.is_command()).map(|p| start + p).unwrap_or(n - 1);
            self.out.sel = Some((start, end));
            self.out.dragging = false;
            return self.copy_output(None);
        }
        self.out.follow = false;
        self.out.sel = Some((i, i));
        self.out.dragging = true;
    }

    /// Copy lines of the OUTPUT panel (the selection when `range` is None).
    fn copy_output(&mut self, range: Option<(usize, usize)>) {
        let Some((a, b)) = range.or(self.out.sel) else {
            return self.toast("Select lines with the mouse first (or use the menu: m)", false);
        };
        let (a, b) = (a.min(b), a.max(b).min(self.out.lines.len().saturating_sub(1)));
        let text: Vec<String> = self.out.lines[a..=b].iter().map(|l| l.plain()).collect();
        let n = text.len();
        let text = text.join("\n") + "\n";
        crate::copy_to_clipboard(&text);
        self.clipboard = text;
        self.toast(format!("Copied {n} line{}", if n == 1 { "" } else { "s" }), false);
    }

    /// Menu of the OUTPUT panel.
    fn output_menu(&mut self, x: u16, y: u16) {
        let (verbose, follow) = (self.out.verbose, self.out.follow);
        let has_sel = self.out.sel.is_some();
        let items = vec![
            MenuItem { enabled: has_sel, hint: "y".into(), ..item("Copy Selection", |app| app.copy_output(None)) },
            item("Copy Last Command and Output", |app| {
                let start = app.out.lines.iter().rposition(|l| l.is_command());
                if let Some(s) = start {
                    let end = app.out.lines.len() - 1;
                    app.copy_output(Some((s, end)));
                }
            }),
            item("Copy All", |app| {
                let n = app.out.lines.len();
                if n > 0 {
                    app.copy_output(Some((0, n - 1)));
                }
            }),
            MenuItem::sep(),
            MenuItem { checked: Some(verbose), hint: "v".into(), ..item("Show Background Commands", |app| app.out_button(OutBtn::Verbose)) },
            MenuItem { checked: Some(follow), hint: "G".into(), ..item("Follow New Output", |app| app.out_button(OutBtn::Follow)) },
            MenuItem { hint: "x".into(), ..item("Clear", |app| app.out_button(OutBtn::Clear)) },
            MenuItem::sep(),
            MenuItem { hint: "c".into(), ..item("Back to Changes", |app| app.set_focus(Pane::Changes)) },
        ];
        self.menu = Some(Menu::new(x, y, items).titled("Output"));
    }

    /// Function keys, htop style. Work everywhere except inside dialogs/menus.
    fn fkey(&mut self, n: u8) -> bool {
        match n {
            1 if self.help => self.help = false,
            1 => self.open_help(),
            2 => {
                self.set_focus(Pane::Scm);
                self.editing = Editing::Message;
            }
            3 => self.open_find(),
            4 => self.toggle_tree_view(),
            5 => self.refresh_all(),
            6 => {
                let (x, y) = (self.areas.graph.x + 2, self.areas.graph.y + 2);
                self.focus = Pane::Graph;
                self.branches_menu(x, y);
            }
            7 => self.pull(self.active),
            8 => self.push(self.active),
            9 => {
                self.editing = Editing::None;
                self.context_menu();
            }
            10 => self.quit(),
            _ => return false,
        }
        true
    }

    fn cycle_focus(&mut self, d: i32) {
        let order = self.dock.shown_views();
        let n = order.len() as i32;
        let i = order.iter().position(|p| *p == self.focus).unwrap_or(0) as i32;
        if n > 0 {
            self.set_focus(order[(i + d).rem_euclid(n) as usize]);
        }
    }

    // -----------------------------------------------------------------------
    // Input: mouse
    // -----------------------------------------------------------------------

    pub fn hit_at(&self, x: u16, y: u16) -> Option<Hit> {
        let p = Position { x, y };
        self.hits.iter().rev().find(|(r, _)| r.contains(p)).map(|(_, h)| h.clone())
    }

    /// Press on a scrollbar: jump there and keep dragging. False if not on one.
    fn bar_press(&mut self, x: u16, y: u16) -> bool {
        let Some(bar) = self.bars.iter().rev().find(|b| b.rect.contains(Position { x, y })).copied() else { return false };
        // A terminal's program owns its mouse.
        if matches!(self.hit_at(x, y), Some(Hit::TermText(..))) {
            return false;
        }
        if let Some(p) = self.pane_of(x, y) {
            self.set_focus(p);
        }
        self.bar_drag = Some((bar, bar.offset));
        self.bar_drag_to(y);
        true
    }

    /// Scroll the dragged bar's view so its thumb is at row `y`.
    fn bar_drag_to(&mut self, y: u16) {
        let Some((bar, cur)) = self.bar_drag else { return };
        let h = bar.rect.height.max(1) as usize;
        let max = bar.total.saturating_sub(bar.visible);
        let row = y.saturating_sub(bar.rect.y).min(bar.rect.height.saturating_sub(1)) as usize;
        let target = if h <= 1 { 0 } else { row * max / (h - 1) };
        if target != cur {
            self.scroll_at(bar.rect.x, bar.rect.y, target as i32 - cur as i32);
            self.bar_drag = Some((bar, target));
        }
    }

    fn pane_of(&self, x: u16, y: u16) -> Option<Pane> {
        if let Some(m) = self.maximized {
            return Some(m);
        }
        self.placed.group_at(x, y).and_then(|(g, _)| self.dock.group(g)).map(|g| g.view())
    }

    fn on_mouse(&mut self, m: MouseEvent) {
        let (x, y) = (m.column, m.row);
        match m.kind {
            MouseEventKind::Moved => {
                self.hover = Some((x, y));
                // No button is down: a release that never came.
                self.term_select_end();
                let h = self.hit_at(x, y);
                if let Some(Hit::MenuItem(i)) = h {
                    if let Some(menu) = &mut self.menu {
                        if menu.items.get(i).map(|it| it.enabled).unwrap_or(false) && menu.sel != i {
                            menu.sel = i;
                            self.preview_theme();
                        }
                    }
                }
                if h == self.hover_hit {
                    self.dirty = false;
                }
                self.hover_hit = h;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let dbl = self.last_click.map(|(t, lx, ly)| t.elapsed() < Duration::from_millis(400) && lx == x && ly == y).unwrap_or(false);
                self.last_click = Some((Instant::now(), x, y));
                if self.menu.is_none() && self.dialog.is_none() && !self.help && self.bar_press(x, y) {
                    return;
                }
                self.left_click(x, y, dbl, m.modifiers.contains(KeyModifiers::CONTROL));
            }
            MouseEventKind::Down(MouseButton::Right) => self.right_click(x, y),
            MouseEventKind::Drag(MouseButton::Left) if self.bar_drag.is_some() => self.bar_drag_to(y),
            MouseEventKind::Drag(MouseButton::Left) if self.editor_drag => self.editor_mouse(x, y, true, false),
            MouseEventKind::Drag(MouseButton::Left) if self.out.dragging => self.output_mouse(y, true, false),
            MouseEventKind::Drag(MouseButton::Left) if self.tab_drag.is_some() => self.drag_tab(x, y),
            MouseEventKind::Drag(MouseButton::Left) if self.term_press.is_some() => self.term_mouse(x, y, false, true),
            MouseEventKind::Drag(MouseButton::Left) if self.term_select.is_some() => {
                if let Some((p, ox, oy)) = self.term_select
                    && let Some(t) = self.sessions_mut(p).current_mut().and_then(|s| s.term.as_mut()).filter(|t| t.selecting())
                {
                    t.select_to(x as i32 - ox as i32, y as i32 - oy as i32);
                }
            }
            MouseEventKind::Drag(MouseButton::Left) if self.msg_drag => {
                let mb = self.areas.msg_box;
                if let Some(r) = self.repo_mut() {
                    let first = r.scm.msg.row.saturating_sub(mb.height.saturating_sub(1) as usize);
                    let row = (y.clamp(mb.y, mb.bottom().saturating_sub(1)) - mb.y) as usize + first;
                    r.scm.msg.drag(x.saturating_sub(mb.x) as usize, row);
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => match self.drag {
                Some(Split::Dock(b)) => self.dock.drag_border(&b, x, y),
                Some(Split::Col(k)) => self.drag_column(k, x),
                None => {}
            },
            MouseEventKind::Up(_) => {
                self.bar_drag = None;
                self.editor_drag = false;
                self.msg_drag = false;
                if self.term_press.is_some() {
                    self.term_mouse(x, y, true, false);
                    self.term_press = None;
                }
                self.term_select_end();
                if std::mem::take(&mut self.out.dragging) && self.out.sel.is_some_and(|(a, b)| a != b) {
                    self.copy_output(None);
                }
                match self.drag.take() {
                    Some(Split::Col(_)) => self.save_columns(),
                    Some(_) => self.save_layout(),
                    None => {}
                }
                self.drop_tab();
            }
            MouseEventKind::ScrollDown if self.help => self.help_scroll += 3,
            MouseEventKind::ScrollUp if self.help => self.help_scroll = self.help_scroll.saturating_sub(3),
            // Shift + wheel: sideways, for mice with one wheel.
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp if m.modifiers.contains(KeyModifiers::SHIFT) => self.scroll_side(x, y, if m.kind == MouseEventKind::ScrollDown { 4 } else { -4 }),
            // Fingers moving up or down a trackpad drift a little: not sideways then.
            MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight if self.last_wheel.is_some_and(|t| t.elapsed() < Duration::from_millis(100)) => self.dirty = false,
            MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight => self.scroll_side(x, y, if m.kind == MouseEventKind::ScrollRight { 4 } else { -4 }),
            // Alt + wheel: a page at a time.
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                self.last_wheel = Some(Instant::now());
                let fast = m.modifiers.contains(KeyModifiers::ALT);
                let step = if fast { self.placed.group_at(x, y).map(|(_, r)| r.height.saturating_sub(4).max(3) as i32).unwrap_or(20) } else { 3 };
                self.scroll_at(x, y, if m.kind == MouseEventKind::ScrollDown { step } else { -step });
            }
            _ => self.dirty = false,
        }
    }

    /// Scroll the view at `x`, `y` sideways by `d` columns.
    fn scroll_side(&mut self, x: u16, y: u16, d: i32) {
        if self.menu.is_some() || self.dialog.is_some() || self.help || self.settings.is_some() {
            return;
        }
        // To a terminal's program, if it wants the mouse.
        if let Some(Hit::TermText(p, ox, oy)) = self.hit_at(x, y) {
            if let Some(t) = self.sessions_mut(p).current_mut().and_then(|s| s.term.as_mut()).filter(|t| t.scrolled == 0) {
                t.mouse(if d < 0 { 66 } else { 67 }, x - ox, y - oy, false, false);
            }
            return;
        }
        match self.pane_of(x, y) {
            Some(Pane::Changes) if self.show_editor() => {
                if let Some(e) = self.editor.as_mut() {
                    e.scroll_side(d as isize);
                }
            }
            Some(Pane::Changes) => self.diff_side(d as isize),
            Some(p) => {
                let s = &mut self.side[p.index()];
                let step = if d < 0 { -(d.unsigned_abs().min(s.off as u32) as i32) } else { d.min(s.room as i32) };
                s.off = (s.off as i32 + step) as u16;
                s.room = (s.room as i32 - step) as u16;
            }
            None => {}
        }
    }

    /// Scroll the patch sideways, up to its longest line.
    fn diff_side(&mut self, d: isize) {
        let longest = self.diff.lines.iter().map(|l| crate::editor::disp_col(&l.text, usize::MAX, 4)).max().unwrap_or(0);
        // The line numbers take 12 columns.
        let max = (longest + 14).saturating_sub(self.areas.diff_body.width as usize);
        self.diff.hscroll = crate::editor::side_step(self.diff.hscroll, d, max);
    }

    /// The mouse was released: copy what was selected in a terminal.
    fn term_select_end(&mut self) {
        let Some((p, ..)) = self.term_select.take() else { return };
        // Not always the current one: a key may have switched meanwhile.
        let text = self.sessions_mut(p).list.iter_mut().filter_map(|s| s.term.as_mut()).filter(|t| t.selecting()).filter_map(|t| t.select_end()).last();
        if let Some(text) = text {
            crate::copy_to_clipboard(&text);
            let n = text.lines().count();
            self.toast(if n > 1 { format!("Copied {n} lines") } else { format!("Copied: {}", text.chars().take(40).collect::<String>()) }, false);
            self.clipboard = text;
        }
    }

    /// Drag or release of a click given to a terminal's program.
    fn term_mouse(&mut self, x: u16, y: u16, release: bool, motion: bool) {
        let Some((p, ox, oy)) = self.term_press else { return };
        let a = self.areas.of(p);
        let (col, row) = (x.clamp(ox, a.right().saturating_sub(2)) - ox, y.clamp(oy, a.bottom().saturating_sub(2)) - oy);
        if let Some(t) = self.sessions_mut(p).current_mut().and_then(|s| s.term.as_mut()) {
            t.mouse(0, col, row, release, motion);
        }
    }

    fn scroll_at(&mut self, x: u16, y: u16, d: i32) {
        if d == 0 {
            return;
        }
        if self.menu.is_some() || self.dialog.is_some() {
            return;
        }
        let hit = self.hit_at(x, y);
        // A terminal: to its program, or its history.
        if let Some(Hit::TermText(p, ox, oy)) = hit {
            if let Some(t) = self.sessions_mut(p).current_mut().and_then(|s| s.term.as_mut()) {
                t.wheel(d < 0, x - ox, y - oy, d.unsigned_abs() as usize);
            }
            return;
        }
        let detail_h = self.detail_height();
        let gl = self.areas.graph_list.height as usize;
        let sl = self.areas.scm_list.height as usize;
        let dl = self.areas.diff_body.height as usize;
        let rows_n = self.drows().len();
        let rows_detail = self.detail_rows().len();
        let scm_n = self.scm_rows().len();
        let add = |v: usize, max: usize| ((v as i64 + d as i64).max(0) as usize).min(max);
        match self.pane_of(x, y) {
            Some(Pane::Graph) => {
                if matches!(hit, Some(Hit::DetailFile(_)) | Some(Hit::DetailArea)) {
                    if let Some(r) = self.repo_mut() {
                        let n = rows_detail;
                        let vis = detail_h.saturating_sub(3);
                        if n > vis {
                            r.view.detail_scroll = add(r.view.detail_scroll, n - vis);
                            return;
                        }
                    }
                }
                let mut at_end = false;
                if let Some(r) = self.repo_mut() {
                    r.view.scroll = add(r.view.scroll, rows_n.saturating_sub(gl));
                    at_end = r.view.scroll + gl + 1 >= rows_n;
                }
                if d > 0 {
                    self.maybe_load_more(at_end);
                }
            }
            Some(Pane::Scm) => {
                if let Some(r) = self.repo_mut() {
                    r.scm.scroll = add(r.scm.scroll, scm_n.saturating_sub(sl));
                }
            }
            Some(Pane::Output) => {
                if d < 0 {
                    self.out.follow = false;
                }
                self.out.scroll = add(self.out.scroll, self.out.lines.len().saturating_sub(1));
            }
            Some(Pane::Changes) if self.show_editor() => {
                if let Some(e) = self.editor.as_mut() {
                    e.scroll_by(d as isize);
                }
            }
            Some(Pane::Changes) => {
                self.diff.scroll = add(self.diff.scroll, self.diff.lines.len().saturating_sub(dl.min(self.diff.lines.len())));
            }
            Some(Pane::Repos) => {
                let h = self.areas.repos.height.saturating_sub(2) as usize;
                self.repos_scroll = add(self.repos_scroll, (self.repos.len() + 1).saturating_sub(h));
            }
            Some(p @ (Pane::Explorer | Pane::Search | Pane::Terminal | Pane::Agents)) => self.scroll_view(p, d),
            Some(Pane::Pulls) => {
                let n = self.pr_rows().len();
                let h = self.areas.of(Pane::Pulls).height.saturating_sub(3) as usize;
                if let Some(p) = self.repo().map(|r| r.id).and_then(|id| self.pulls.get_mut(&id)) {
                    let s = match p.open.as_mut() {
                        Some(rv) => &mut rv.scroll,
                        None => &mut p.scroll,
                    };
                    *s = add(*s, n.saturating_sub(h));
                }
            }
            None => {}
        }
    }

    fn left_click(&mut self, x: u16, y: u16, dbl: bool, ctrl: bool) {
        let hit = self.hit_at(x, y);
        if self.menu.is_some() {
            match hit {
                Some(Hit::MenuItem(i)) => self.run_menu_item(i),
                Some(Hit::MenuArea) => {}
                _ => self.close_menu(),
            }
            return;
        }
        if self.dialog.is_some() {
            match hit {
                Some(Hit::DialogBtn(true)) => self.dialog_ok(),
                Some(Hit::DialogBtn(false)) => self.dialog = None,
                Some(Hit::DialogField(i)) => {
                    if let Some(d) = &mut self.dialog {
                        d.focus = i;
                        d.activate_field(i);
                    }
                }
                _ => {}
            }
            return;
        }
        if self.help {
            self.help = false;
            return;
        }
        if self.settings.is_some() {
            match hit {
                Some(Hit::Setting(i)) => {
                    self.settings = Some(i);
                    self.setting_activate(i);
                }
                Some(Hit::SettingsArea) => {}
                _ => self.settings = None,
            }
            return;
        }
        if let Some(p) = self.pane_of(x, y) {
            self.set_focus(p);
        }
        let Some(hit) = hit else { return };
        match hit {
            Hit::Splitter(Split::Col(k)) if dbl => {
                self.graph_cols[k] = DEFAULT_COLS[k];
                self.save_columns();
            }
            Hit::Splitter(s) => self.drag = Some(s),
            Hit::RepoRow(i) => self.set_active(i),
            Hit::AddRepo => self.add_repo_dialog(),
            Hit::AskCommitMsg => self.ask_commit_message(),
            Hit::PrRow(ri) => self.pr_click(ri, dbl),
            Hit::PrCheck(ri) => {
                self.pr_set_sel(ri);
                self.pr_toggle_reviewed(ri);
            }
            Hit::PrAct(a) => self.pr_act(a),
            Hit::Inline(a) => self.inline_act(a),
            Hit::Collapse(gid) => self.toggle_collapse(gid),
            Hit::Expand(gid, v) => {
                self.toggle_collapse(gid);
                if let Some(v) = v {
                    self.dock.activate(v);
                    self.set_focus(v);
                } else if let Some(v) = self.dock.group(gid).map(|g| g.view()) {
                    self.set_focus(v);
                }
            }
            Hit::MsgBox => {
                self.editing = Editing::Message;
                let mb = self.areas.msg_box;
                if let Some(r) = self.repo_mut() {
                    let first = r.scm.msg.row.saturating_sub(mb.height.saturating_sub(1) as usize);
                    let pos = ((x.saturating_sub(mb.x)) as usize, (y.saturating_sub(mb.y)) as usize + first);
                    if dbl {
                        r.scm.msg.select_all();
                    } else {
                        r.scm.msg.click(pos.0, pos.1);
                    }
                }
                self.msg_drag = !dbl;
            }
            Hit::CommitBtn => self.press_primary(),
            Hit::CommitDrop => self.commit_dropdown(x.saturating_sub(30), y + 1),
            Hit::State(b) => self.state_action(b),
            Hit::ScmRow(i) => {
                let rows = self.scm_rows();
                match rows.get(i) {
                    Some(ScmRow::Header(g)) => {
                        let g = *g;
                        if let Some(r) = self.repo_mut() {
                            r.scm.sel = i;
                        }
                        self.toggle_group(g);
                    }
                    Some(ScmRow::Dir(g, p, _, _)) => {
                        let (g, p) = (*g, p.clone());
                        if let Some(r) = self.repo_mut() {
                            r.scm.sel = i;
                        }
                        self.toggle_dir(g, &p);
                    }
                    Some(_) => {
                        self.scm_select(i);
                        if dbl {
                            self.pin_tab();
                            self.focus_editor();
                        }
                    }
                    None => {}
                }
            }
            // Double-click: open for good (pinned tab) and go there.
            Hit::ExpRow(i) => {
                self.explorer.sel = i;
                self.explorer_open(dbl);
            }
            Hit::ExpMode => {
                self.set_focus(Pane::Explorer);
                self.explorer.toggle_mode();
            }
            Hit::SearchRow(i) => {
                self.search.sel = i;
                self.search.field = None;
                self.search_open(dbl);
            }
            Hit::SearchField(f) => {
                self.search.field = Some(f);
                let r = self.areas.of(Pane::Search);
                let e = match f {
                    crate::explore::SField::Query => &mut self.search.query,
                    crate::explore::SField::Include => &mut self.search.include,
                };
                e.click(x.saturating_sub(r.x + 3) as usize, 0);
            }
            Hit::SearchOpt(o) => self.search_option(o),
            Hit::ScmReviewed(i) => {
                if let Some(row) = self.scm_rows().get(i).cloned() {
                    self.toggle_reviewed(&row);
                }
            }
            Hit::ScmRowBtn(i, b) => {
                if let Some(row) = self.scm_rows().get(i).cloned() {
                    if let Some(r) = self.repo_mut() {
                        r.scm.sel = i;
                    }
                    self.scm_button(row, b);
                }
            }
            Hit::Tool(t) => match t {
                Tool::Branches => self.branches_menu(x, y + 1),
                Tool::Remotes => {
                    let i = self.active;
                    if let Some(r) = self.repos.get_mut(i) {
                        r.view.show_remotes = !r.view.show_remotes;
                    }
                    self.request_log(i);
                }
                Tool::Find => self.open_find(),
                Tool::Compact => self.toggle_compact(),
                Tool::Refresh => self.refresh_all(),
                Tool::Fetch => self.fetch(self.active),
                Tool::Pull => self.pull(self.active),
                Tool::Push => self.push(self.active),
            },
            Hit::GraphRow(i) => {
                if dbl {
                    return;
                }
                self.toggle_expand(i);
            }
            Hit::GraphRef(i, ri) => {
                if dbl {
                    // Double click on a branch label checks it out (git-graph behaviour).
                    let rf = self.repo().and_then(|r| r.nodes.get(i)).and_then(|n| n.refs.get(ri)).cloned();
                    if let Some(rf) = rf {
                        match &rf.kind {
                            RefKind::Local => self.op_active("Checkout", a(&["checkout", &rf.name])),
                            RefKind::Remote { remote } => {
                                let b = rf.name.strip_prefix(&format!("{remote}/")).unwrap_or(&rf.name).to_string();
                                self.dlg_checkout_remote(rf.name.clone(), b);
                            }
                            RefKind::Tag => {}
                        }
                    }
                    return;
                }
                self.graph_select_no_follow(i);
            }
            Hit::DetailFile(k) => {
                // A click on a file means you want to read it: go there.
                self.open_detail_file(k);
                self.focus_editor();
                if dbl {
                    self.pin_tab();
                }
            }
            Hit::EdTab(k) => {
                self.switch_tab(k);
                if dbl {
                    self.pin_tab();
                }
                self.set_focus(Pane::Changes);
            }
            Hit::EdTabClose(k) => self.close_tab(k),
            Hit::SessTab(p, k) => {
                self.sessions_mut(p).active = k;
                self.set_focus(p);
            }
            Hit::SessClose(p, k) => self.close_session(p, k),
            Hit::SessNew(p) => {
                self.set_focus(p);
                self.new_session(p);
            }
            Hit::Launch(k) => {
                self.set_focus(Pane::Agents);
                self.agents.launcher = k;
                self.choose_agent(k);
            }
            Hit::AgentChange => self.change_agent(),
            Hit::TermText(p, ox, oy) => {
                self.set_focus(p);
                if ctrl {
                    self.open_term_link(p, y - oy, x - ox);
                } else if let Some(t) = self.sessions_mut(p).current_mut().and_then(|s| s.term.as_mut()) {
                    if t.mouse(0, x - ox, y - oy, false, false) {
                        self.term_press = Some((p, ox, oy));
                    } else {
                        t.select_start(x - ox, y - oy);
                        self.term_select = Some((p, ox, oy));
                    }
                }
            }
            Hit::DetailDir(p) => self.toggle_detail_dir(&p),
            Hit::DetailClose => {
                if let Some(r) = self.repo_mut() {
                    r.view.expanded = None;
                    r.view.details = None;
                }
            }
            Hit::LoadMore => {
                let i = self.active;
                if let Some(r) = self.repos.get_mut(i) {
                    r.view.max += PAGE;
                }
                self.request_log(i);
            }
            Hit::FindBox => {
                self.editing = Editing::Find;
            }
            Hit::Tab(v) => {
                // Pressing a tab focuses it; dragging it moves the view (see drag_tab).
                self.tab_drag = Some((v, x, y, false));
                if v == Pane::Output {
                    self.show_output();
                } else {
                    self.set_focus(v);
                }
            }
            Hit::CloseView(v) => self.close_view(v),
            Hit::Out(b) => self.out_button(b),
            Hit::EditorText => self.editor_mouse(x, y, false, dbl),
            Hit::EditorInline => self.editor_toggle_inline(),
            Hit::EditorFold => self.editor_toggle_fold(),
            Hit::EditorPatch => self.toggle_patch_view(),
            Hit::EditorHunk(a) => self.editor_hunk_action(a),
            Hit::Update => self.update_dialog(),
            Hit::Theme => self.open_settings(),
            Hit::Setting(_) | Hit::SettingsArea => {}
            Hit::LTab(k) => self.goto_tab(k),
            Hit::LTabNew => self.new_tab(),
            Hit::Bar(a) => self.bar_action(a),
            Hit::OutputBody => self.output_mouse(y, false, dbl),
            _ => {}
        }
    }

    fn right_click(&mut self, x: u16, y: u16) {
        if self.dialog.is_some() {
            return;
        }
        if self.menu.is_some() {
            self.close_menu();
            return;
        }
        if let Some(p) = self.pane_of(x, y) {
            self.set_focus(p);
        }
        let mx = x;
        let my = y + 1;
        if self.pane_of(x, y) == Some(Pane::Agents) && !matches!(self.hit_at(x, y), Some(Hit::Tab(_))) {
            return self.agent_menu(mx, my);
        }
        match self.hit_at(x, y) {
            Some(Hit::LTab(k)) => self.tab_menu(k, mx, my),
            Some(Hit::AskCommitMsg) => self.commit_instructions_dialog(),
            Some(Hit::GraphHeader) | Some(Hit::Splitter(Split::Col(_))) => self.header_menu(mx, my),
            // The bottom bar and the pane borders: the View menu.
            Some(Hit::Splitter(_)) => self.view_menu(mx, my),
            Some(Hit::RepoRow(i)) => {
                self.set_active(i);
                self.repo_menu(i, mx, my);
            }
            Some(Hit::ExpRow(i)) => {
                self.explorer.sel = i;
                self.explorer_menu(Some(i), mx, my);
            }
            None | Some(Hit::Pane(Pane::Explorer)) if self.pane_of(x, y) == Some(Pane::Explorer) => self.explorer_menu(None, mx, my),
            Some(Hit::ScmRow(i)) | Some(Hit::ScmRowBtn(i, _)) => {
                if let Some(row) = self.scm_rows().get(i).cloned() {
                    if let Some(r) = self.repo_mut() {
                        r.scm.sel = i;
                    }
                    self.scm_menu(row, mx, my);
                }
            }
            Some(Hit::GraphRow(i)) => {
                self.graph_select_no_follow(i);
                self.graph_menu(i, mx, my);
            }
            Some(Hit::GraphRef(i, ri)) => {
                self.graph_select_no_follow(i);
                self.ref_menu(i, ri, mx, my);
            }
            Some(Hit::CommitBtn) | Some(Hit::CommitDrop) | Some(Hit::MsgBox) => self.commit_dropdown(mx, my),
            Some(Hit::EditorText) => {
                if let Some(e) = self.editor.as_ref() {
                    let t = self.areas.editor_text;
                    let p = e.pos_at(x.saturating_sub(t.x) as usize, y.saturating_sub(t.y) as usize);
                    if e.selection().is_none() {
                        if let Some(e) = self.editor.as_mut() {
                            e.move_to(p, false);
                        }
                    }
                }
                self.editor_menu(mx, my);
            }
            _ => {}
        }
    }

    fn graph_select_no_follow(&mut self, i: usize) {
        if let Some(r) = self.repo_mut() {
            if i < r.nodes.len() {
                r.view.sel = i;
                r.view.sel_id = Some(r.nodes[i].id.clone());
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/// A tab: its name, and while not shown, its layout, editor and focus.
pub struct TabSlot {
    pub name: String,
    pub dock: Option<crate::dock::Dock>,
    ed: Option<EdState>,
    focus: Pane,
}

/// The editor of a tab not shown: its files and how it was opened.
struct EdState {
    ed_tabs: Vec<EdTab>,
    ed_tab: usize,
    browsing: bool,
    back: Pane,
    diff: DiffView,
}

impl Default for EdState {
    fn default() -> Self {
        EdState { ed_tabs: vec![], ed_tab: 0, browsing: false, back: Pane::Scm, diff: DiffView::default() }
    }
}

/// The tabs of a first start.
fn default_tabs() -> Vec<TabSlot> {
    ["Workspace", "Changes", "Reviews"]
        .into_iter()
        .map(|n| TabSlot { name: n.into(), dock: Some(default_dock(n)), ed: None, focus: match n { "Workspace" => Pane::Agents, "Changes" => Pane::Scm, _ => Pane::Pulls } })
        .collect()
}

/// The default layout of a tab, by its name.
fn default_dock(name: &str) -> crate::dock::Dock {
    match name {
        "Workspace" => crate::dock::Dock::workspace(),
        "Changes" => crate::dock::Dock::changes(),
        "Reviews" => crate::dock::Dock::reviews(),
        "Custom" => crate::dock::Dock::standard(),
        _ => crate::dock::Dock::minimal(),
    }
}

/// The rows of the Settings panel.
pub const SETTINGS: [&str; 7] = ["Color theme", "File icons", "Coding agent", "Commit message rules", "External editor", "Check for updates", "Tabs"];

/// Where the tab bar goes: top, bottom or left.
pub fn tabs_position() -> &'static str {
    match crate::theme::config_get("tabs_position").and_then(|v| v.as_str().map(str::to_string)).as_deref() {
        Some("bottom") => "bottom",
        Some("left") => "left",
        _ => "top",
    }
}

impl App {
    pub fn open_settings(&mut self) {
        self.menu = None;
        self.help = false;
        self.settings = Some(self.settings.unwrap_or(0));
    }

    /// What a Settings row shows on the right.
    pub fn setting_value(&self, i: usize) -> String {
        match i {
            0 => crate::theme::current_name(),
            1 => format!("{}   {}", crate::icons::style(), crate::icons::sample(crate::icons::style())),
            2 => self.configured_agent().map(|a| a.name).unwrap_or_else(|| "none yet".into()),
            3 => {
                let r = Self::commit_instructions();
                if r.is_empty() { "none".into() } else { r.lines().next().unwrap_or("").to_string() }
            }
            4 => Self::external_editor(),
            5 => if matches!(crate::theme::config_get("check_updates"), Some(toml::Value::Boolean(false))) { "☐ off".into() } else { "☑ on".into() },
            6 => format!("{}   (top · bottom · left)", tabs_position()),
            _ => String::new(),
        }
    }

    /// What can stop a setting from working, shown under it.
    pub fn setting_warning(&self, i: usize) -> Option<String> {
        match i {
            1 if matches!(crate::icons::style(), "seti" | "material" | "codicons") => match crate::fonts::detect() {
                crate::fonts::Font::Plain(f) => Some(format!("{f} is not a Nerd Font: these icons show as squares (nerdfonts.com)")),
                _ => None,
            },
            2 => {
                let a = self.configured_agent()?;
                crate::sessions::resolve(&a.command).is_none().then(|| format!("{} is not on your PATH", a.name))
            }
            4 => {
                let ed = Self::external_editor();
                let cmd = ed.split_whitespace().next()?.to_string();
                crate::sessions::find_program(&cmd).is_none().then(|| format!("`{cmd}` is not on your PATH"))
            }
            _ => None,
        }
    }

    /// Screen row of Settings row `i` (rows with a warning take two).
    pub fn setting_y(&self, i: usize) -> u16 {
        self.areas.settings.y + 2 + (0..i).map(|j| 1 + self.setting_warning(j).is_some() as u16).sum::<u16>()
    }

    /// Where a menu opened from Settings row `i` goes: under the row.
    fn setting_at(&self, i: usize) -> (u16, u16) {
        (self.areas.settings.x + 24, self.setting_y(i) + 1)
    }

    pub fn setting_activate(&mut self, i: usize) {
        let (x, y) = self.setting_at(i);
        match i {
            0 => self.theme_menu(x, y),
            1 => self.icon_menu(x, y),
            2 => {
                self.settings = None;
                self.change_agent();
            }
            3 => self.commit_instructions_dialog(),
            4 => {
                let cur = crate::theme::config_get("editor").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
                let d = Dialog::new("External editor", "The program that opens files outside revisor (o on a file). Empty: $VISUAL, then $EDITOR, then the default.")
                    .text("Command", &cur, "micro, nano, code --wait, vim…")
                    .ok("Save", |app, d| {
                        let v = d.get_text(0).trim().to_string();
                        crate::theme::config_set("editor", toml::Value::String(v));
                        app.toast(format!("External editor: {}", Self::external_editor()), false);
                    });
                self.dialog = Some(d);
            }
            5 => {
                let on = !matches!(crate::theme::config_get("check_updates"), Some(toml::Value::Boolean(false)));
                crate::theme::config_set("check_updates", toml::Value::Boolean(!on));
            }
            6 => {
                let next = match tabs_position() {
                    "top" => "bottom",
                    "bottom" => "left",
                    _ => "top",
                };
                crate::theme::config_set("tabs_position", toml::Value::String(next.into()));
            }
            _ => {}
        }
    }

    /// The external editor command in effect.
    pub fn external_editor() -> String {
        crate::theme::config_get("editor")
            .and_then(|v| v.as_str().map(str::to_string))
            .or_else(|| std::env::var("VISUAL").ok())
            .or_else(|| std::env::var("EDITOR").ok())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| crate::editor::DEFAULT_EXTERNAL.into())
    }
}

// ---------------------------------------------------------------------------
// Themes
// ---------------------------------------------------------------------------

impl App {
    pub fn theme_menu(&mut self, x: u16, y: u16) {
        let cur = crate::theme::current_name();
        self.theme_orig = Some(cur.clone());
        let mut items: Vec<MenuItem> = crate::theme::list()
            .into_iter()
            .map(|(name, builtin)| {
                let n2 = name.clone();
                MenuItem {
                    hint: if builtin { String::new() } else { "user".into() },
                    checked: Some(name == cur),
                    ..item(name, move |app| {
                        crate::theme::set(&n2);
                        crate::theme::save_config_theme(&n2);
                        app.theme_orig = None;
                        app.toast(format!("Theme: {n2}"), false);
                    })
                }
            })
            .collect();
        let sel = items.iter().position(|i| i.checked == Some(true)).unwrap_or(0);
        items.push(MenuItem::sep());
        items.push(item("Customize Current Theme…", |app| app.customize_theme()));
        items.push(item("File Icon Theme…", |app| {
            app.theme_orig = None;
            app.icon_menu(app.areas.main.x + 2, app.areas.main.y + 1)
        }));
        items.push(item("Open Themes Folder in Terminal", |app| {
            let dir = crate::theme::themes_dir();
            let _ = std::fs::create_dir_all(&dir);
            let shell = crate::term::user_shell();
            let id = app.repo().map(|r| r.id).unwrap_or(0);
            app.theme_orig = None;
            app.foreground = Some(Foreground { dir, program: shell, args: vec![], pause: false, repo: id });
        }));
        let mut m = Menu::new(x, y, items).titled("Color Theme");
        m.sel = sel;
        m.theme_preview = true;
        self.menu = Some(m);
    }

    /// Apply the theme under the menu selection (live preview).
    fn preview_theme(&mut self) {
        let Some(m) = &self.menu else { return };
        if !m.theme_preview {
            return;
        }
        if let Some(it) = m.items.get(m.sel) {
            if it.checked.is_some() {
                if self.icons_orig.is_some() {
                    crate::icons::set_style(&it.label);
                } else {
                    crate::theme::set(&it.label.clone());
                }
            }
        }
    }

    pub fn close_menu(&mut self) {
        if let Some(m) = self.menu.take() {
            if m.theme_preview {
                if let Some(orig) = self.theme_orig.take() {
                    crate::theme::set(&orig);
                }
                if let Some(orig) = self.icons_orig.take() {
                    crate::icons::set_style(&orig);
                }
            }
        }
    }

    /// Write the current theme to the user themes folder and open it in $EDITOR.
    fn customize_theme(&mut self) {
        let name = self.theme_orig.take().unwrap_or_else(crate::theme::current_name);
        crate::theme::set(&name);
        let dir = crate::theme::themes_dir();
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join(format!("{name}.toml"));
        if !file.exists() {
            if let Some(src) = crate::theme::export(&name) {
                let _ = std::fs::write(&file, src);
            }
        }
        let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).unwrap_or_else(|_| crate::editor::DEFAULT_EXTERNAL.into());
        let id = self.repo().map(|r| r.id).unwrap_or(0);
        self.foreground = Some(Foreground { dir, program: editor, args: vec![file.to_string_lossy().into_owned()], pause: false, repo: id });
        self.reload_theme_after_fg = Some(name);
    }
}

// ---------------------------------------------------------------------------
// Output panel
// ---------------------------------------------------------------------------

impl App {
    pub fn show_output(&mut self) {
        self.set_focus(Pane::Output);
        self.out.follow = true;
        self.out.unseen_errors = 0;
        self.out.seen_seq = git::log_seq();
        self.rebuild_output();
        self.dirty = true;
    }

    /// Rebuild the OUTPUT lines when new git commands were logged.
    pub fn rebuild_output(&mut self) {
        let seq = git::log_seq();
        if seq == self.out.built_seq && self.out.verbose == self.out.built_verbose {
            return;
        }
        let entries = git::log_snapshot();
        // Badge: failed user commands while the OUTPUT tab is hidden.
        if self.visible(Pane::Output) && self.maximized.is_none_or(|m| m == Pane::Output) {
            self.out.seen_seq = seq;
            self.out.unseen_errors = 0;
        } else {
            self.out.unseen_errors = entries.iter().filter(|e| e.seq > self.out.seen_seq && e.user && !e.ok).count();
        }
        let mut lines = Vec::with_capacity(entries.len() * 2);
        for e in &entries {
            if !(e.user || !e.ok || self.out.verbose) {
                continue;
            }
            let kind = if !e.ok {
                OutKind::Failed
            } else if e.user {
                OutKind::Ok
            } else {
                OutKind::Background
            };
            let meta = if e.ok { format!("{}ms", e.millis) } else { format!("exit {} · {}ms", e.code, e.millis) };
            lines.push(OutLine { kind, time: e.time.format("%H:%M:%S%.3f").to_string(), repo: e.repo.clone(), text: e.cmd.clone(), meta });
            for l in &e.stdout {
                lines.push(OutLine { kind: OutKind::Stdout, time: String::new(), repo: String::new(), text: l.clone(), meta: String::new() });
            }
            for l in &e.stderr {
                let k = if e.ok { OutKind::Stderr } else { OutKind::StderrFailed };
                lines.push(OutLine { kind: k, time: String::new(), repo: String::new(), text: l.clone(), meta: String::new() });
            }
        }
        // Old entries dropped from the front shift every line: drop the selection.
        if self.out.lines.first().map(|l| (&l.time, &l.text)) != lines.first().map(|l| (&l.time, &l.text)) {
            self.out.sel = None;
        }
        self.out.lines = lines;
        self.out.built_seq = seq;
        self.out.built_verbose = self.out.verbose;
        self.dirty = true;
    }

    fn output_key(&mut self, k: KeyEvent) {
        let page = (self.areas.diff_body.height as usize).max(2) - 1;
        let n = self.out.lines.len();
        let o = &mut self.out;
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => o.scroll += 1,
            KeyCode::Char('k') | KeyCode::Up => {
                o.follow = false;
                o.scroll = o.scroll.saturating_sub(1);
            }
            KeyCode::PageDown | KeyCode::Char(' ') => o.scroll += page,
            KeyCode::PageUp => {
                o.follow = false;
                o.scroll = o.scroll.saturating_sub(page);
            }
            KeyCode::Char('g') | KeyCode::Home => {
                o.follow = false;
                o.scroll = 0;
            }
            KeyCode::Char('G') | KeyCode::End => o.follow = true,
            KeyCode::Char('v') => self.out_button(OutBtn::Verbose),
            KeyCode::Char('x') => self.out_button(OutBtn::Clear),
            KeyCode::Char('y') => return self.copy_output(None),
            KeyCode::Esc => self.out.sel = None,
            KeyCode::Char('c') => self.set_focus(Pane::Changes),
            _ => {}
        }
        let _ = n;
    }

    pub fn out_button(&mut self, b: OutBtn) {
        match b {
            OutBtn::Verbose => {
                self.out.verbose = !self.out.verbose;
                self.rebuild_output();
            }
            OutBtn::Clear => {
                git::log_clear();
                self.rebuild_output();
            }
            OutBtn::Follow => self.out.follow = !self.out.follow,
        }
    }
}

fn r_is_active(i: usize, active: usize) -> bool {
    i == active
}

fn node_matches(n: &Node, q: &str) -> bool {
    n.subject.to_lowercase().contains(q) || n.author.to_lowercase().contains(q) || n.id.starts_with(q) || n.refs.iter().any(|r| r.name.to_lowercase().contains(q))
}

fn shellexpand(s: &str) -> String {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Ok(h) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            return format!("{h}/{rest}");
        }
    }
    s.to_string()
}

fn uncommitted_details(st: &Status) -> Details {
    let mut files: Vec<DetailFile> = vec![];
    for f in st.conflicts.iter().chain(st.staged.iter()).chain(st.unstaged.iter()) {
        if files.iter().any(|x| x.path == f.path) {
            continue;
        }
        files.push(DetailFile { path: f.path.clone(), orig: f.orig.clone(), code: f.code, added: None, deleted: None });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Details {
        id: UNCOMMITTED.into(),
        parents: st.head_oid.iter().cloned().collect(),
        author: String::new(),
        email: String::new(),
        atime: 0,
        committer: String::new(),
        cemail: String::new(),
        ctime: 0,
        body: String::new(),
        files,
        base: Some("HEAD".into()),
    }
}

/// Syntax-highlight a one-file diff: the old side (context + deleted) and the new
/// side (context + added) are separate streams, restarted at every hunk.
pub fn highlight_diff(path: &str, lines: &mut [DiffLine]) {
    if lines.len() > 50_000 {
        return;
    }
    let first = lines.iter().find(|l| matches!(l.kind, DiffKind::Ctx | DiffKind::Add)).map(|l| l.text.as_str()).unwrap_or("");
    let Some(syn) = crate::syntax::detect(path, first) else { return };
    let mut old = crate::syntax::Highlighter::new(syn);
    let mut new = old.clone();
    for l in lines.iter_mut() {
        match l.kind {
            DiffKind::Hunk => {
                old = crate::syntax::Highlighter::new(syn);
                new = old.clone();
            }
            DiffKind::Add => l.spans = new.line(&l.text),
            DiffKind::Del => l.spans = old.line(&l.text),
            DiffKind::Ctx => {
                l.spans = new.line(&l.text);
                old.line(&l.text);
            }
            DiffKind::Meta => {}
        }
    }
}

pub fn parse_diff(s: &str) -> Vec<DiffLine> {
    let mut out = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    for line in s.lines() {
        if line.starts_with("@@") {
            // @@ -a,b +c,d @@
            let mut it = line.split(' ');
            it.next();
            let o = it.next().unwrap_or("-0").trim_start_matches('-');
            let n = it.next().unwrap_or("+0").trim_start_matches('+');
            old = o.split(',').next().unwrap_or("0").parse().unwrap_or(0);
            new = n.split(',').next().unwrap_or("0").parse().unwrap_or(0);
            in_hunk = true;
            out.push(DiffLine { kind: DiffKind::Hunk, old: None, new: None, text: line.to_string(), spans: vec![] });
        } else if line.starts_with("diff --git") {
            in_hunk = false;
            out.push(DiffLine { kind: DiffKind::Meta, old: None, new: None, text: line.to_string(), spans: vec![] });
        } else if !in_hunk {
            out.push(DiffLine { kind: DiffKind::Meta, old: None, new: None, text: line.to_string(), spans: vec![] });
        } else if let Some(t) = line.strip_prefix('+') {
            out.push(DiffLine { kind: DiffKind::Add, old: None, new: Some(new), text: t.to_string(), spans: vec![] });
            new += 1;
        } else if let Some(t) = line.strip_prefix('-') {
            out.push(DiffLine { kind: DiffKind::Del, old: Some(old), new: None, text: t.to_string(), spans: vec![] });
            old += 1;
        } else if line.starts_with('\\') {
            out.push(DiffLine { kind: DiffKind::Meta, old: None, new: None, text: line.to_string(), spans: vec![] });
        } else {
            let t = line.strip_prefix(' ').unwrap_or(line);
            out.push(DiffLine { kind: DiffKind::Ctx, old: Some(old), new: Some(new), text: t.to_string(), spans: vec![] });
            old += 1;
            new += 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// File view (built-in editor)
// ---------------------------------------------------------------------------

/// The file view of a change: the version shown and the one it is compared with.
/// `code` is the status letter ('D' deleted, '!' conflict).
fn doc_for(t: &DiffTarget, code: char) -> Doc {
    let gone = code == 'D';
    match t {
        DiffTarget::Working { path, staged: false, .. } => Doc::new(path, if gone { Rev::Empty } else { Rev::Work }, if code == '!' { Rev::Head } else { Rev::Index }),
        DiffTarget::Working { path, staged: true, .. } => Doc::new(path, if gone { Rev::Empty } else { Rev::Index }, Rev::Head),
        DiffTarget::Uncommitted { path, .. } => Doc::new(path, if gone { Rev::Empty } else { Rev::Work }, Rev::Head),
        DiffTarget::Revs { base, rev, path, orig } => Doc {
            path: path.clone(),
            src: if gone { Rev::Empty } else { Rev::Commit(rev.clone()) },
            base: base.clone().map(Rev::Commit).unwrap_or(Rev::Empty),
            base_path: orig.clone().unwrap_or_else(|| path.clone()),
        },
    }
}

/// A file open in the editor. One tab at a time is a "preview" (not pinned):
/// opening another file replaces it, like VSCode. Editing the file, working in
/// it or double-clicking its tab pins it.
#[derive(Clone, Debug)]
pub struct EdTab {
    pub repo: u64,
    pub path: String,
    /// Which version: "Working Tree", "Index" or a commit.
    pub src: String,
    pub pinned: bool,
    target: DiffTarget,
    code: char,
    title: String,
    browse: bool,
    row: usize,
    col: usize,
    scroll: usize,
}

/// How the editor shows a file: inline diff, folded unchanged regions, patch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewPrefs {
    pub inline: bool,
    pub fold: bool,
    pub patch: bool,
}

impl ViewPrefs {
    const NAMES: [&str; 2] = ["review", "browse"];

    /// [review, browse]: reviewing shows the changes, browsing just the file.
    fn load() -> [ViewPrefs; 2] {
        let mut p = [ViewPrefs { inline: true, fold: true, patch: false }, ViewPrefs { inline: false, fold: false, patch: false }];
        if let Some(t) = crate::theme::config_get("editor_view") {
            for (k, name) in Self::NAMES.iter().enumerate() {
                if let Some(v) = t.get(name) {
                    let b = |key: &str, d: bool| v.get(key).and_then(|x| x.as_bool()).unwrap_or(d);
                    p[k] = ViewPrefs { inline: b("inline", p[k].inline), fold: b("fold", p[k].fold), patch: b("patch", p[k].patch) };
                }
            }
        }
        p
    }

    fn save(all: &[ViewPrefs; 2]) {
        let mut t = toml::Table::new();
        for (k, name) in Self::NAMES.iter().enumerate() {
            let mut v = toml::Table::new();
            v.insert("inline".into(), toml::Value::Boolean(all[k].inline));
            v.insert("fold".into(), toml::Value::Boolean(all[k].fold));
            v.insert("patch".into(), toml::Value::Boolean(all[k].patch));
            t.insert(name.to_string(), toml::Value::Table(v));
        }
        crate::theme::config_set("editor_view", toml::Value::Table(t));
    }
}

/// What can be done to a change in this view.
pub fn hunk_actions(e: &Editor) -> &'static [HunkAct] {
    match (&e.src, &e.base_rev) {
        (Rev::Work, Rev::Index) => &[HunkAct::Stage, HunkAct::Revert],
        (Rev::Work, _) => &[HunkAct::Revert],
        (Rev::Index, Rev::Head) => &[HunkAct::Unstage],
        _ => &[],
    }
}

type Then = std::rc::Rc<std::cell::RefCell<Option<Box<dyn FnOnce(&mut App)>>>>;

impl App {
    /// The file view is on screen (not the patch view).
    pub fn show_editor(&self) -> bool {
        self.editor.is_some() && !self.patch_view
    }

    /// Keystrokes go to the file view.
    pub fn editor_focused(&self) -> bool {
        self.show_editor() && self.focus == Pane::Changes
    }

    /// Keys that keep their global meaning while the file view has the focus.
    fn editor_global_key(&self, k: &KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        // Read-only views leave plain letters to the app (1-5, q, ?, [ ] …).
        if let Some(e) = self.editor.as_ref().filter(|e| e.readonly() && e.find.is_none()) {
            if let KeyCode::Char(c) = k.code {
                if !ctrl && !alt {
                    return !"jkgG/ex ".contains(c);
                }
            }
            let _ = e;
        }
        match k.code {
            KeyCode::F(3) | KeyCode::F(9) => false,
            KeyCode::F(_) => true,
            KeyCode::Char('n' | 'b' | 'p') if ctrl => true,
            KeyCode::Char('1'..='9' | 'h' | 'j' | 'k' | 'l' | '=' | '+' | '-' | 'f') if alt => true,
            KeyCode::Left | KeyCode::Right if alt => true,
            _ => false,
        }
    }

    /// Show a change in the file view (and keep the patch view in step). Files
    /// that are not text stay in the patch view.
    pub fn show_file(&mut self, i: usize, target: DiffTarget, code: char, title: String, line: Option<usize>) {
        let browse = std::mem::take(&mut self.open_browse);
        self.save_tab_pos();
        let (tab_target, tab_title) = (target.clone(), title.clone());
        self.open_diff(i, target.clone(), title);
        let doc = doc_for(&target, code);
        let opened = self.open_doc(i, doc, line);
        // The view settings of the way the file was opened.
        self.browsing = browse;
        let p = self.view_prefs[browse as usize];
        if let Some(e) = self.editor.as_mut().filter(|_| opened) {
            if e.inline != p.inline {
                e.inline = p.inline;
                e.refresh_diff_now();
            }
            if e.fold != p.fold {
                e.set_fold(p.fold);
            }
            // Reading a file starts at its top (or the line asked for), not at its first change.
            if browse && line.is_none() {
                e.land = None;
            }
            self.patch_view = p.patch;
        }
        if opened {
            self.register_tab(tab_target, code, tab_title, browse);
        }
    }

    // --- editor tabs -----------------------------------------------------------

    fn tab_of_editor(&self) -> Option<usize> {
        let e = self.editor.as_ref()?;
        let src = e.src.label();
        self.ed_tabs.iter().position(|t| t.repo == e.repo && t.path == e.path && t.src == src)
    }

    /// Keep the cursor and scroll of the file shown, for when its tab comes back.
    fn save_tab_pos(&mut self) {
        let Some(k) = self.tab_of_editor() else { return };
        let e = self.editor.as_ref().expect("editor");
        let t = &mut self.ed_tabs[k];
        (t.row, t.col, t.scroll) = (e.row, e.col, e.scroll);
        if e.modified() {
            t.pinned = true;
        }
    }

    fn register_tab(&mut self, target: DiffTarget, code: char, title: String, browse: bool) {
        let Some(e) = self.editor.as_ref() else { return };
        let t = EdTab { repo: e.repo, path: e.path.clone(), src: e.src.label(), pinned: false, target, code, title, browse, row: e.row, col: e.col, scroll: e.scroll };
        if let Some(k) = self.tab_of_editor() {
            let old = &mut self.ed_tabs[k];
            (old.target, old.code, old.title, old.browse) = (t.target, t.code, t.title, t.browse);
            self.ed_tab = k;
            return;
        }
        // The preview tab is replaced (unless its file has unsaved edits).
        let preview = self.ed_tabs.iter().position(|p| !p.pinned && !self.unsaved(p.repo, &p.path));
        match preview {
            Some(k) => {
                self.ed_tabs[k] = t;
                self.ed_tab = k;
            }
            None => {
                let at = (self.ed_tab + 1).min(self.ed_tabs.len());
                self.ed_tabs.insert(at, t);
                self.ed_tab = at;
            }
        }
    }

    /// Keep the file shown open in its tab when the next file opens.
    pub fn pin_tab(&mut self) {
        if let Some(k) = self.tab_of_editor() {
            self.ed_tabs[k].pinned = true;
        }
    }

    /// Show the file of tab `k`, where it was left.
    pub fn switch_tab(&mut self, k: usize) {
        let Some(t) = self.ed_tabs.get(k).cloned() else { return };
        if self.tab_of_editor() == Some(k) {
            self.ed_tab = k;
            return;
        }
        if t.repo == crate::explore::WORKSPACE {
            if !self.open_loose_doc(&t.path, None) {
                return;
            }
        } else {
            let Some(i) = self.idx(t.repo) else {
                self.ed_tabs.remove(k);
                self.ed_tab = self.ed_tab.min(self.ed_tabs.len().saturating_sub(1));
                return;
            };
            self.open_browse = t.browse;
            self.show_file(i, t.target.clone(), t.code, t.title.clone(), None);
        }
        if let Some(e) = self.editor.as_mut() {
            e.anchor = None;
            e.land = None;
            e.row = t.row.min(e.lines.len().saturating_sub(1));
            e.col = t.col.min(e.lines[e.row].chars().count());
            e.scroll = t.scroll;
            e.want_x = None;
        }
    }

    /// Next (d = 1) or previous (d = -1) tab.
    pub fn cycle_tab(&mut self, d: isize) {
        let n = self.ed_tabs.len();
        if n < 2 {
            return;
        }
        let k = (self.ed_tab as isize + d).rem_euclid(n as isize) as usize;
        self.switch_tab(k);
    }

    /// Close tab `k`: the one shown asks to save unsaved edits first.
    pub fn close_tab(&mut self, k: usize) {
        let Some(t) = self.ed_tabs.get(k) else { return };
        if self.tab_of_editor() == Some(k) {
            return self.close_editor();
        }
        if self.unsaved(t.repo, &t.path) {
            // Show it, then ask.
            self.switch_tab(k);
            return self.close_editor();
        }
        self.ed_tabs.remove(k);
        if self.ed_tab > k {
            self.ed_tab -= 1;
        }
        self.ed_tab = self.ed_tab.min(self.ed_tabs.len().saturating_sub(1));
    }

    /// Remember the current editor view settings for this way of opening files.
    fn remember_view(&mut self) {
        let Some(e) = self.editor.as_ref() else { return };
        let p = ViewPrefs { inline: e.inline, fold: e.fold, patch: self.patch_view };
        let k = self.browsing as usize;
        if self.view_prefs[k] != p {
            self.view_prefs[k] = p;
            ViewPrefs::save(&self.view_prefs);
        }
    }

    /// Open a version of a file in the file view, at `line` (0-based) or at its
    /// first change. Unsaved edits of the file shown before are kept aside.
    fn open_doc(&mut self, i: usize, doc: Doc, line: Option<usize>) -> bool {
        let Some(r) = self.repos.get(i) else { return false };
        let (id, root) = (r.id, r.path.clone());
        if let Some(e) = self.editor.as_mut().filter(|e| e.repo == id && e.path == doc.path && e.src == doc.src) {
            let rebase = e.base_rev != doc.base || e.base_path != doc.base_path;
            if rebase {
                e.base_rev = doc.base;
                e.base_path = doc.base_path;
                e.land = Some(true);
            }
            if let Some(l) = line {
                e.goto_line(l);
            }
            if rebase {
                self.request_base();
            }
            return true;
        }
        self.park_editor();
        let parked = self.parked.iter().position(|e| e.repo == id && e.path == doc.path && doc.src == Rev::Work);
        let res = match parked {
            Some(k) => {
                let mut e = self.parked.remove(k);
                e.base_rev = doc.base;
                e.base_path = doc.base_path;
                Ok(e)
            }
            None => Editor::open(id, root, doc),
        };
        match res {
            Ok(mut e) => {
                match line {
                    Some(l) => e.goto_line(l),
                    None if parked.is_none() => e.land = Some(true),
                    None => {}
                }
                self.editor = Some(e);
                self.editor_drag = false;
                self.request_base();
                true
            }
            // Binary or unreadable: the patch view shows it.
            Err(_) => false,
        }
    }

    /// Put the current buffer aside if it has unsaved edits (else drop it).
    fn park_editor(&mut self) {
        if let Some(e) = self.editor.take() {
            if e.modified() {
                self.parked.push(e);
            }
        }
    }

    /// Unsaved working-tree buffer of `path` in repository `repo`.
    pub fn unsaved(&self, repo: u64, path: &str) -> bool {
        self.parked.iter().chain(self.editor.iter()).any(|e| e.repo == repo && e.path == path && e.modified())
    }

    /// Back to the view the editor was opened from, or to another of this tab
    /// when that one is not here: leaving the editor never changes tab.
    fn leave_editor(&mut self) {
        let back = if self.dock.has(self.editor_back) { self.editor_back } else { self.first_view() };
        self.set_focus(back);
    }

    /// Move the keyboard focus to the file view.
    pub fn focus_editor(&mut self) {
        if self.focus != Pane::Changes {
            self.editor_back = self.focus;
        }
        self.editing = Editing::None;
        self.set_focus(Pane::Changes);
    }

    /// Select a file in the Source Control list (without opening it).
    fn scm_reveal(&mut self, path: &str) {
        let rows = self.scm_rows();
        let Some(k) = rows.iter().position(|r| matches!(r, ScmRow::File(..)) && self.scm_entry(r).is_some_and(|(_, f)| f.path == path)) else { return };
        if let Some(r) = self.repo_mut() {
            r.scm.sel = k;
        }
        self.ensure_scm_visible();
    }

    /// Load the base version of the open file in the background (and the index
    /// version when that is what the view shows).
    fn request_base(&mut self) {
        let Some(e) = &self.editor else { return };
        self.base_generation += 1;
        let (repo, path, generation, tx) = (e.repo, e.path.clone(), self.base_generation, self.tx.clone());
        let Some(root) = self.idx(repo).map(|i| self.repos[i].path.clone()) else { return };
        let base_spec = e.base_rev.spec(&e.base_path);
        let src_spec = if e.src == Rev::Index { Rev::Index.spec(&path) } else { None };
        std::thread::spawn(move || {
            let base = base_spec.and_then(|s| git::show_blob(&root, &s).ok().flatten());
            let src = src_spec.map(|s| git::show_blob(&root, &s).ok().flatten().unwrap_or_default());
            let _ = tx.send(Msg::EditorBase { repo, path, generation, base, src });
        });
    }

    /// Switch between the file view and the patch view, at the same place.
    fn toggle_patch_view(&mut self) {
        self.toggle_patch_view_inner();
        self.remember_view();
    }

    fn toggle_patch_view_inner(&mut self) {
        if self.patch_view {
            return self.edit_from_diff();
        }
        if self.editor.is_none() {
            return;
        }
        if self.editor.as_ref().is_some_and(|e| e.repo == crate::explore::WORKSPACE) {
            return self.toast("Not in a repository: no changes to show", false);
        }
        self.patch_view = true;
        // Scroll the patch to the line under the cursor.
        let row = self.editor.as_ref().map(|e| e.row + 1).unwrap_or(1) as u32;
        if let Some(p) = self.diff.lines.iter().position(|l| l.new.is_some_and(|n| n >= row)) {
            self.diff.scroll = p.saturating_sub(3);
        }
    }

    /// Back from the patch view to the file view, at the line at the top of the patch.
    fn edit_from_diff(&mut self) {
        if self.editor.is_none() {
            return self.toast("This file cannot be shown as text", true);
        }
        self.patch_view = false;
        let line = self.diff.lines.iter().skip(self.diff.scroll).find_map(|l| l.new).map(|n| n.saturating_sub(1) as usize);
        if let (Some(e), Some(l)) = (self.editor.as_mut(), line) {
            e.goto_line(l);
        }
    }

    /// Run the configured external editor (`editor` in config.toml, $VISUAL, $EDITOR) at a line.
    pub fn open_external(&mut self, dir: PathBuf, repo: u64, abs: PathBuf, line: usize, col: usize) {
        let cmd = crate::theme::config_get("editor")
            .and_then(|v| v.as_str().map(str::to_string))
            .or_else(|| std::env::var("VISUAL").ok())
            .or_else(|| std::env::var("EDITOR").ok())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| crate::editor::DEFAULT_EXTERNAL.into());
        let args = crate::editor::external_args(&cmd, &abs.to_string_lossy(), line, col);
        self.foreground = Some(Foreground { dir, program: cmd, args, pause: false, repo });
    }

    /// Reload the file when it changed on disk (an AI agent or another editor wrote it).
    fn editor_check_disk(&mut self) {
        let Some(e) = self.editor.as_mut().filter(|e| !e.readonly()) else { return };
        if !e.modified() && !e.abs().exists() {
            // Deleted: show what was there.
            e.src = Rev::Empty;
            e.set_text(vec![]);
            e.mtime = None;
            return self.request_base();
        }
        if e.disk_changed || !e.changed_on_disk() {
            return;
        }
        if e.modified() {
            e.disk_changed = true;
            let msg = format!("{} changed on disk; saving will overwrite it", e.path);
            self.toast(msg, true);
        } else {
            let res = e.reload();
            let path = e.path.clone();
            match res {
                Ok(()) => self.toast(format!("Reloaded {path} (changed on disk)"), false),
                Err(err) => self.toast(err, true),
            }
        }
        self.dirty = true;
    }

    pub fn editor_save(&mut self) -> bool {
        let Some(e) = self.editor.as_mut().filter(|e| !e.readonly()) else { return false };
        match e.save() {
            Ok(()) => {
                let (repo, path) = (e.repo, e.path.clone());
                if let Ok(t) = std::fs::metadata(e.abs()).and_then(|m| m.modified()) {
                    self.user_saves.insert((repo, path.clone()), t);
                }
                self.toast(format!("Saved {path}"), false);
                self.after_save(repo);
                true
            }
            Err(err) => {
                self.toast(err, true);
                false
            }
        }
    }

    fn after_save(&mut self, repo: u64) {
        if let Some(i) = self.idx(repo) {
            self.repos[i].last_status = None;
            self.request_status(i);
        }
        self.refresh_diff();
    }

    /// Save every buffer with unsaved edits. False if one failed.
    fn save_all(&mut self) -> bool {
        let mut repos = vec![];
        let mut failed = None;
        for e in self.parked.iter_mut().chain(self.editor.iter_mut()).filter(|e| e.modified()) {
            match e.save() {
                Ok(()) => repos.push(e.repo),
                Err(err) => failed = Some(err),
            }
        }
        self.parked.retain(|e| e.modified());
        repos.dedup();
        for r in repos {
            self.after_save(r);
        }
        match failed {
            Some(err) => {
                self.toast(err, true);
                false
            }
            None => true,
        }
    }

    /// Quit, asking first about unsaved edits.
    pub fn quit(&mut self) {
        let files: Vec<String> = self.parked.iter().chain(self.editor.iter()).filter(|e| e.modified()).map(|e| e.path.clone()).collect();
        if files.is_empty() {
            self.should_quit = true;
            return;
        }
        let title = match files.as_slice() {
            [one] => format!("Save changes to {}?", one.rsplit('/').next().unwrap_or(one)),
            many => format!("{} files have unsaved changes", many.len()),
        };
        let (x, y) = (self.areas.diff.x + 4, self.areas.diff.y + 2);
        let items = vec![
            item("Save All and Quit", |app| {
                if app.save_all() {
                    app.should_quit = true;
                }
            }),
            item("Quit Without Saving", |app| app.should_quit = true),
            item("Cancel", |app| app.restart = false),
        ];
        self.menu = Some(Menu::new(x, y, items).titled(title));
    }

    /// Ask what to do with unsaved edits of the current buffer, then run `then`.
    fn confirm_editor_leave(&mut self, then: Box<dyn FnOnce(&mut App)>) {
        let Some(e) = &self.editor else { return then(self) };
        if !e.modified() {
            return then(self);
        }
        let name = e.path.rsplit('/').next().unwrap_or(&e.path).to_string();
        let t: Then = std::rc::Rc::new(std::cell::RefCell::new(Some(then)));
        let (t1, t2) = (t.clone(), t);
        let (x, y) = (self.areas.diff.x + 4, self.areas.diff.y + 2);
        let items = vec![
            item("Save", move |app| {
                if app.editor_save() {
                    if let Some(f) = t1.borrow_mut().take() {
                        f(app)
                    }
                }
            }),
            item("Don't Save", move |app| {
                app.editor = None;
                if let Some(f) = t2.borrow_mut().take() {
                    f(app)
                }
            }),
            item("Cancel", |_| {}),
        ];
        self.menu = Some(Menu::new(x, y, items).titled(format!("Save changes to {name}?")));
    }

    /// Close the file view (the patch view shows the change again).
    pub fn close_editor(&mut self) {
        let tab = self.tab_of_editor();
        self.confirm_editor_leave(Box::new(move |app| {
            app.editor = None;
            app.editor_drag = false;
            if let Some(k) = tab.filter(|k| *k < app.ed_tabs.len()) {
                app.ed_tabs.remove(k);
                if !app.ed_tabs.is_empty() {
                    // The tab before it, like VSCode.
                    let next = k.saturating_sub(1).min(app.ed_tabs.len() - 1);
                    app.ed_tab = next;
                    app.switch_tab(next);
                    return;
                }
                app.ed_tab = 0;
            }
            // Nothing open: no patch left behind either.
            app.patch_view = false;
            app.diff_generation += 1;
            app.diff.generation = app.diff_generation;
            app.diff.repo = None;
            app.diff.target = None;
            app.diff.lines.clear();
            app.diff.title.clear();
            app.diff.error = None;
            app.diff.loading = false;
            app.leave_editor();
        }));
    }

    /// Changed files of every repository left to review: conflicts and unstaged
    /// changes (staged files count as accepted).
    fn review_files(&self) -> Vec<(usize, String, char)> {
        let mut out = vec![];
        for (i, r) in self.repos.iter().enumerate() {
            let Some(st) = &r.status else { continue };
            out.extend(st.conflicts.iter().map(|f| (i, f.path.clone(), '!')));
            out.extend(st.unstaged.iter().filter(|f| !st.conflicts.iter().any(|c| c.path == f.path)).map(|f| (i, f.path.clone(), f.code)));
        }
        out
    }

    /// Next/previous change; past the last one, the next changed file (in any repository).
    pub fn editor_next_change(&mut self, forward: bool) {
        let Some(e) = self.editor.as_mut() else { return };
        if let Some(r) = e.next_change(forward) {
            e.goto_line(r);
            return;
        }
        let (repo, path) = (e.repo, e.path.clone());
        // In a request, the next file is the request's.
        if self.pr_file_open() {
            return self.pr_step_file(&path, forward, false);
        }
        let files = self.review_files();
        if files.is_empty() {
            return self.toast("No changes left to review", false);
        }
        let cur = files.iter().position(|(i, p, _)| self.repos[*i].id == repo && *p == path);
        let n = files.len();
        let k = match (cur, forward) {
            (Some(c), true) => (c + 1) % n,
            (Some(c), false) => (c + n - 1) % n,
            (None, true) => 0,
            (None, false) => n - 1,
        };
        if cur == Some(k) {
            return self.toast("No more changes", false);
        }
        let (i, p, code) = files[k].clone();
        let label = format!("{} · {}", self.repos[i].name, p);
        if self.active != i {
            self.set_active(i);
        }
        let target = DiffTarget::Working { path: p.clone(), staged: false, untracked: code == 'U' };
        self.show_file(i, target, code, format!("{p} (Working Tree)"), None);
        self.scm_reveal(&p);
        // Land on the first (or last) change of the new file once its base is loaded.
        if let Some(e) = self.editor.as_mut().filter(|e| e.repo == self.repos[i].id && e.path == p) {
            if e.base.is_none() {
                e.land = Some(forward);
            }
        }
        self.focus_editor();
        self.toast(format!("{} {label}", if forward { "▶" } else { "◀" }), false);
    }

    /// Stage, unstage or revert the change under the cursor.
    fn editor_hunk_action(&mut self, act: HunkAct) {
        let Some(i) = self.editor.as_ref().and_then(|e| self.idx(e.repo)) else { return };
        let Some(e) = self.editor.as_mut() else { return };
        if e.base.is_none() {
            return;
        }
        let Some(k) = e.hunk_at(e.row) else { return self.toast("No change at the cursor", true) };
        if !hunk_actions(e).contains(&act) {
            let what = match act {
                HunkAct::Stage => "Only unstaged changes of the working tree can be staged",
                HunkAct::Unstage => "Only staged changes (the Staged Changes list) can be unstaged",
                HunkAct::Revert => "This version is read-only",
            };
            return self.toast(what, true);
        }
        let path = e.path.clone();
        match act {
            HunkAct::Revert => {
                e.revert_hunk(k);
                e.ensure_visible();
                self.toast("Change reverted (Ctrl+Z to undo, Ctrl+S to save)", false);
            }
            HunkAct::Stage => {
                // The whole file when this is its only change and it is saved.
                let text = if e.hunks.len() == 1 && !e.modified() { None } else { e.base_with_hunk(k) };
                if let Some(r) = e.hunks.get(k + 1).map(|h| h.new_start) {
                    e.goto_line(r);
                }
                self.write_index(i, "Stage Change", path, text, false);
            }
            HunkAct::Unstage => {
                let text = if e.hunks.len() == 1 { None } else { e.buffer_without_hunk(k) };
                self.write_index(i, "Unstage Change", path, text, true);
            }
        }
    }

    /// Put `text` in the index as `path`. Without text: stage (or unstage) the whole file.
    fn write_index(&mut self, i: usize, label: &str, path: String, text: Option<String>, unstage: bool) {
        let Some(r) = self.repos.get_mut(i) else { return };
        r.busy.push(label.to_string());
        let (id, dir, tx, label) = (r.id, r.path.clone(), self.tx.clone(), label.to_string());
        std::thread::spawn(move || {
            git::mark_user_thread();
            let result = (|| -> anyhow::Result<String> {
                let Some(text) = text else {
                    let args: &[&str] = if unstage { &["reset", "-q", "--", &path] } else { &["add", "--", &path] };
                    return git::run(&dir, args);
                };
                let staged = git::run(&dir, &["ls-files", "-s", "--", &path])?;
                let mode = staged.split_whitespace().next().map(str::to_string).unwrap_or_else(|| {
                    #[cfg(unix)]
                    let exec = {
                        use std::os::unix::fs::PermissionsExt;
                        std::fs::metadata(dir.join(&path)).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
                    };
                    // Windows has no executable bit: git itself records 100644.
                    #[cfg(not(unix))]
                    let exec = false;
                    if exec { "100755" } else { "100644" }.to_string()
                });
                let sha = git::run_codes(&dir, &["hash-object", "-w", "--stdin"], Some(&text), &[0])?;
                git::run(&dir, &["update-index", "--add", "--cacheinfo", &format!("{mode},{},{path}", sha.trim())])
            })();
            let _ = tx.send(Msg::OpDone { repo: id, label, result: result.map_err(|e| e.to_string()), after: After::ReloadBase });
        });
        self.dirty = true;
    }

    fn editor_toggle_inline(&mut self) {
        if let Some(e) = self.editor.as_mut() {
            e.inline = !e.inline;
            e.refresh_diff_now();
            e.ensure_visible();
        }
        self.remember_view();
    }

    fn editor_toggle_fold(&mut self) {
        if let Some(e) = self.editor.as_mut() {
            let on = !e.fold;
            e.set_fold(on);
            e.ensure_visible();
        }
        self.remember_view();
    }

    fn editor_copy(&mut self, cut: bool) {
        let Some(e) = self.editor.as_mut() else { return };
        let cut = cut && !e.readonly();
        let text = match e.selected_text() {
            Some(t) => {
                if cut {
                    e.insert_text("");
                }
                t
            }
            None if cut => e.cut_lines(),
            None => format!("{}\n", e.lines[e.row]),
        };
        crate::copy_to_clipboard(&text);
        self.clipboard = text;
    }

    fn goto_line_dialog(&mut self) {
        let Some(e) = &self.editor else { return };
        let msg = format!("Line number (1–{}):", e.lines.len());
        self.dialog = Some(Dialog::new("Go to Line", msg).text("Line", "", "e.g. 42").ok("Go", |app, d| {
            if let (Ok(n), Some(e)) = (d.get_text(0).parse::<usize>(), app.editor.as_mut()) {
                e.goto_line(n.saturating_sub(1));
            }
        }));
    }

    /// "✦ Generate" in the commit box: the agent writes the commit message of the
    /// active repository in the background, with its non-interactive mode (the
    /// conversation in the Agents view is left alone). revisor gives it the diff.
    pub fn ask_commit_message(&mut self) {
        if self.commit_gen.is_some() {
            return;
        }
        let Some(r) = self.repo() else { return };
        let Some(agent) = self.configured_agent() else {
            return self.toast("Choose your coding agent first (Alt+9)", true);
        };
        let Some(cmd) = crate::sessions::commit_command(&agent) else {
            let msg = format!("revisor does not know how to run {} without its chat. Add its non-interactive command to its [[agents]] entry, e.g.\n\n  commit_command = \"mytool --print\"\n\n(the prompt goes to stdin, or in place of {{prompt}}).", agent.name);
            self.dialog = Some(Dialog::new("No background mode", msg));
            return;
        };
        let staged = r.status.as_ref().is_some_and(|st| !st.staged.is_empty());
        if r.status.as_ref().is_some_and(|st| st.staged.is_empty() && st.unstaged.is_empty()) {
            return self.toast("Nothing to commit", false);
        }
        let (id, path, name) = (r.id, r.path.clone(), agent.name.clone());
        let rules = Self::commit_instructions();
        let tx = self.tx.clone();
        self.commit_gen = Some(id);
        std::thread::spawn(move || {
            let git = |args: &[&str]| crate::git::run(&path, args).unwrap_or_default();
            let (what, mut diff) = if staged { ("staged changes", git(&["diff", "--cached", "--no-color", "--no-ext-diff"])) } else { ("uncommitted changes", git(&["diff", "HEAD", "--no-color", "--no-ext-diff"])) };
            if !staged {
                let new = git(&["ls-files", "--others", "--exclude-standard"]);
                if !new.trim().is_empty() {
                    diff.push_str(&format!("\nNew files:\n{new}"));
                }
            }
            const MAX: usize = 60_000;
            if diff.len() > MAX {
                let cut = (0..=MAX).rev().find(|k| diff.is_char_boundary(*k)).unwrap_or(0);
                diff.truncate(cut);
                diff.push_str("\n[diff cut]");
            }
            let log = git(&["log", "--oneline", "-10", "--no-color"]);
            let mut prompt = format!(
                "Write a git commit message for these {what}. Reply with the commit message only: no explanation, no code fences. \
                 Do not run tools or change files.\n\nRecent commits, for the style:\n{log}\n"
            );
            if !rules.is_empty() {
                prompt.push_str(&format!("\nRules for the message, which win over the recent commits' style: {rules}\n"));
            }
            prompt.push_str(&format!("\nThe {what}:\n{diff}"));
            let result = crate::sessions::run_prompt(&cmd, &path, &prompt, 180).map_err(|e| format!("{name}: {e}"));
            let _ = tx.send(Msg::CommitMsg { repo: id, result });
        });
        self.toast(format!("{} is writing the commit message…", agent.name), false);
    }

    /// The user's fixed rules for commit messages written by the agent.
    fn commit_instructions() -> String {
        crate::theme::config_get("commit_instructions").and_then(|v| v.as_str().map(|s| s.trim().to_string())).unwrap_or_default()
    }

    /// Edit the rules the agent follows when it writes a commit message.
    pub fn commit_instructions_dialog(&mut self) {
        let cur = Self::commit_instructions();
        let msg = "Sent to the agent with every ✦ Generate request, e.g. \"Conventional Commits, one line, no Co-Authored-By trailer\".";
        self.dialog = Some(Dialog::new("Commit message rules", msg).text("Rules", &cur, "e.g. use Conventional Commits; one line only").ok("Save", |app, d| {
            let text = d.get_text(0).trim().to_string();
            crate::theme::config_set("commit_instructions", toml::Value::String(text.clone()));
            app.toast(if text.is_empty() { "Commit message rules cleared".to_string() } else { "Commit message rules saved".to_string() }, false);
        }));
    }

    /// A review comment on the selected lines (or the cursor line), added to the
    /// agent's prompt as `path:12-15: comment`. It is not sent: write several,
    /// then press Enter in the agent.
    pub fn ask_agent(&mut self) {
        let Some(e) = &self.editor else { return };
        let Some(s) = self.agents.current().filter(|s| s.term.is_some() && !s.exited()) else {
            return self.toast("Start your coding agent first (Alt+9)", true);
        };
        let agent = s.title.clone();
        // Lines, 1-based; a selection ending at the start of a line stops before it.
        let (a, b) = match e.selection() {
            Some((s0, e0)) => (s0.0 + 1, if e0.1 == 0 && e0.0 > s0.0 { e0.0 } else { e0.0 + 1 }),
            None => (e.row + 1, e.row + 1),
        };
        let abs = e.abs();
        let rel = abs.strip_prefix(&s.dir).map(|p| p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")).unwrap_or_else(|_| abs.to_string_lossy().into_owned());
        let at = if a == b { format!("{rel}:{a}") } else { format!("{rel}:{a}-{b}") };
        let title = format!("Comment for {agent}");
        let msg = format!("{at}\n\nAdded to {agent}'s prompt, not sent: add more, then press Enter there.");
        self.dialog = Some(Dialog::new(title, msg).text("Comment", "", "e.g. this ignores the timeout; use the config value").ok("Add to prompt", move |app, d| {
            let text = d.get_text(0).trim().to_string();
            if text.is_empty() {
                return;
            }
            let Some(t) = app.agents.current_mut().and_then(|s| s.term.as_mut()) else { return };
            // One comment per line of the prompt: a pasted newline does not submit.
            let end = if t.parser.screen().bracketed_paste() { "\n" } else { " " };
            t.paste(&format!("{at}: {text}{end}"));
            app.toast(format!("Comment added to {agent}'s prompt"), false);
        }));
    }

    /// Open the working-tree version of the file shown (from a read-only view).
    fn edit_working_copy(&mut self) {
        // The working tree is another branch: a request's files are read only.
        if self.pr_file_open() {
            return self.toast("Files of a request are read only: check out its branch to edit them", false);
        }
        let Some(e) = &self.editor else { return };
        let (repo, path, row) = (e.repo, e.path.clone(), e.row);
        let Some(i) = self.idx(repo) else { return };
        if !self.repos[i].path.join(&path).is_file() {
            return self.toast(format!("{path} is not in the working tree"), true);
        }
        let target = DiffTarget::Working { path: path.clone(), staged: false, untracked: false };
        self.show_file(i, target, 'M', format!("{path} (Working Tree)"), Some(row));
    }

    pub fn editor_menu(&mut self, x: u16, y: u16) {
        let Some(e) = &self.editor else { return };
        let ro = e.readonly();
        let has_sel = e.selection().is_some();
        let on_change = e.base.is_some() && e.hunks.iter().any(|h| (h.new_start..=h.new_start + h.new_len).contains(&e.row));
        let acts = hunk_actions(e);
        let (inline, fold) = (e.inline, e.fold);
        let (abs, line, col, repo) = (e.abs(), e.row + 1, e.col + 1, e.repo);
        let dir = self.repo_dir(repo);
        let hint = |m: MenuItem, h: &str| MenuItem { hint: h.into(), ..m };
        let mut items = vec![];
        if !ro {
            items.push(hint(item("Save", |app| { app.editor_save(); }), "Ctrl+S"));
            items.push(MenuItem::sep());
            items.push(MenuItem { enabled: has_sel, ..hint(item("Cut", |app| app.editor_copy(true)), "Ctrl+X") });
        }
        items.push(hint(item("Copy", |app| app.editor_copy(false)), "Ctrl+C"));
        if !ro {
            items.push(MenuItem { enabled: !self.clipboard.is_empty(), ..hint(item("Paste", |app| {
                let t = app.clipboard.clone();
                if let Some(e) = app.editor.as_mut() { e.insert_text(&t); }
            }), "Ctrl+V") });
        }
        items.push(hint(item("Select All", |app| { if let Some(e) = app.editor.as_mut() { e.select_all(); } }), "Ctrl+A"));
        items.push(MenuItem::sep());
        items.push(hint(item("Next Change", |app| app.editor_next_change(true)), "Alt+N"));
        items.push(hint(item("Previous Change", |app| app.editor_next_change(false)), "Alt+P"));
        for a in acts {
            let (label, key) = match a {
                HunkAct::Stage => ("Stage This Change", "Alt+S"),
                HunkAct::Unstage => ("Unstage This Change", "Alt+U"),
                HunkAct::Revert => ("Revert This Change", "Alt+R"),
            };
            let a = *a;
            items.push(MenuItem { enabled: on_change, ..hint(item(label, move |app| app.editor_hunk_action(a)), key) });
        }
        items.push(MenuItem { checked: Some(inline), ..hint(item("Inline Diff", |app| app.editor_toggle_inline()), "Alt+D") });
        items.push(MenuItem { checked: Some(fold), ..hint(item("Collapse Unchanged Regions", |app| app.editor_toggle_fold()), "Alt+C") });
        items.push(hint(item("Show as Patch", |app| app.toggle_patch_view()), "Alt+X"));
        items.push(hint(item("Mark Reviewed, Next File", |app| app.editor_mark_reviewed()), "Alt+V"));
        items.push(hint(item("Comment for the Agent…", |app| app.ask_agent()), "Alt+A"));
        if self.pr_file_open() {
            items.push(hint(item("Review Comment…", |app| {
                app.pr_comment_lines();
            }), "Alt+M"));
        }
        items.push(MenuItem::sep());
        items.push(hint(item("Find…", |app| app.editor_open_find()), "Ctrl+F"));
        items.push(hint(item("Go to Line…", |app| app.goto_line_dialog()), "Ctrl+G"));
        if ro {
            if !self.pr_file_open() {
                items.push(hint(item("Edit Working Copy", |app| app.edit_working_copy()), "e"));
            }
        } else {
            items.push(hint(item("Open in External Editor", move |app| app.open_external(dir, repo, abs, line, col)), "Ctrl+O"));
        }
        items.push(MenuItem::sep());
        items.push(hint(item("Close", |app| app.close_editor()), "Ctrl+W"));
        self.menu = Some(Menu::new(x, y, items));
    }

    fn editor_open_find(&mut self) {
        let Some(e) = self.editor.as_mut() else { return };
        let seed = e.selected_text().filter(|t| !t.contains('\n')).unwrap_or_else(|| e.find_query.clone());
        e.find = Some(TextEdit::with_text(&seed, false));
        e.find_query = seed;
    }

    /// Click (or drag) in the text area at screen cell (x, y).
    fn editor_mouse(&mut self, x: u16, y: u16, drag: bool, dbl: bool) {
        let t = self.areas.editor_text;
        let Some(e) = self.editor.as_mut() else { return };
        let (rx, ry) = (x.saturating_sub(t.x) as usize, y as isize - t.y as isize);
        if drag {
            // Dragging past the edges scrolls.
            if ry < 0 {
                e.scroll_by(-1);
            } else if ry >= t.height as isize {
                e.scroll_by(1);
            }
            let p = e.pos_at(rx, ry.clamp(0, t.height.saturating_sub(1) as isize) as usize);
            e.move_to(p, true);
            return;
        }
        if let Some(f) = &e.find {
            e.find_query = f.text();
        }
        // A folded region opens on click.
        if let Some(crate::editor::VRow::Fold(s, _)) = e.vrow_at(ry.max(0) as usize) {
            e.unfold(s);
            return;
        }
        let p = e.pos_at(rx, ry.max(0) as usize);
        if x < t.x {
            // Gutter: select the whole line.
            e.move_to((p.0, 0), false);
            e.move_to((p.0 + 1, 0), true);
            if p.0 + 1 >= e.lines.len() {
                e.end(true);
            }
            return;
        }
        e.move_to(p, false);
        if dbl {
            e.select_word();
        } else {
            self.editor_drag = true;
        }
    }

    fn editor_key(&mut self, k: KeyEvent) {
        self.editor_key_inner(k);
        // Editing a file keeps its tab open.
        if self.editor.as_ref().is_some_and(|e| e.modified()) {
            self.pin_tab();
        }
    }

    fn editor_key_inner(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        let Some(e) = self.editor.as_mut() else { return };

        // Find bar
        if let Some(f) = e.find.as_mut() {
            match k.code {
                KeyCode::Esc => e.find = None,
                KeyCode::Enter | KeyCode::Down | KeyCode::F(3) if !shift => {
                    if !e.find_next(true, false) {
                        self.toast("No matches", true);
                    }
                }
                KeyCode::Enter | KeyCode::Up | KeyCode::F(3) => {
                    e.find_next(false, false);
                }
                _ => {
                    if f.handle_key(&k) {
                        e.find_query = f.text();
                        let start = e.selection().map(|(s, _)| s).unwrap_or(e.cursor());
                        e.move_to(start, false);
                        e.find_next(true, true);
                    }
                }
            }
            return;
        }

        let page = e.view_h.max(2) as isize - 1;
        let ro = e.readonly();
        // Read-only views: browse with plain keys too.
        let code = match k.code {
            KeyCode::Char('j') if ro && !ctrl && !alt => KeyCode::Down,
            KeyCode::Char('k') if ro && !ctrl && !alt => KeyCode::Up,
            KeyCode::Char(' ') if ro && !ctrl && !alt => KeyCode::PageDown,
            KeyCode::Char('/') if ro && !ctrl && !alt => return self.editor_open_find(),
            KeyCode::Char('e') if ro && !ctrl && !alt => return self.edit_working_copy(),
            KeyCode::Char('x') if ro && !ctrl && !alt => return self.toggle_patch_view(),
            KeyCode::Char('g') if ro && !ctrl && !alt => {
                e.move_to((0, 0), false);
                e.ensure_visible();
                return;
            }
            KeyCode::Char('G') if ro && !ctrl && !alt => {
                let r = e.lines.len() - 1;
                e.move_to((r, 0), false);
                e.ensure_visible();
                return;
            }
            c => c,
        };
        let edits = matches!(code, KeyCode::Char(_) | KeyCode::Enter | KeyCode::Tab | KeyCode::BackTab | KeyCode::Backspace | KeyCode::Delete)
            && !(ctrl && matches!(code, KeyCode::Char('c' | 'a' | 'f' | 'g' | 'l' | 'q' | 'w' | 'o' | 's')))
            && !(alt && matches!(code, KeyCode::Char('n' | 'p' | 'r' | 'd' | 's' | 'u' | 'c' | 'x' | 'a' | 'v' | 'm')));
        if ro && (edits || (alt && matches!(code, KeyCode::Up | KeyCode::Down))) {
            if self.pr_file_open() {
                return self.toast("Files of a request are read only: Alt+M comments on the selected lines", false);
            }
            return self.toast("Read-only: press e to edit the working copy", false);
        }
        let mut scroll_only = false;
        match code {
            KeyCode::Char('s') if ctrl => {
                self.editor_save();
                return;
            }
            KeyCode::Char('z') | KeyCode::Char('Z') if ctrl && (shift || code == KeyCode::Char('Z')) => {
                e.redo();
            }
            KeyCode::Char('z') if ctrl => {
                if !e.undo() {
                    self.toast("Nothing to undo", false);
                }
            }
            KeyCode::Char('y') if ctrl => {
                e.redo();
            }
            KeyCode::Char('c') if ctrl => return self.editor_copy(false),
            KeyCode::Char('x') if ctrl => self.editor_copy(true),
            KeyCode::Char('v') if ctrl => {
                let t = self.clipboard.clone();
                if t.is_empty() {
                    self.toast("Paste with your terminal (Ctrl+Shift+V): revisor cannot read the system clipboard", false);
                } else if let Some(e) = self.editor.as_mut() {
                    e.insert_text(&t);
                }
            }
            KeyCode::Char('a') if ctrl => e.select_all(),
            KeyCode::Char('d') if ctrl => e.duplicate_line(),
            KeyCode::Char('k') if ctrl => {
                let t = e.cut_lines();
                self.clipboard = t;
            }
            KeyCode::Char('f') if ctrl => return self.editor_open_find(),
            KeyCode::Char('g') | KeyCode::Char('l') if ctrl => return self.goto_line_dialog(),
            KeyCode::Char('o') if ctrl => {
                if ro {
                    return self.toast("Read-only: press e to edit the working copy", false);
                }
                let (abs, line, col, repo, modified) = (e.abs(), e.row + 1, e.col + 1, e.repo, e.modified());
                let dir = self.repo_dir(repo);
                if modified {
                    return self.toast("Save first (Ctrl+S): the external editor reads the file on disk", true);
                }
                return self.open_external(dir, repo, abs, line, col);
            }
            KeyCode::Char('q') | KeyCode::Char('w') if ctrl => return self.close_editor(),
            KeyCode::Char('h') | KeyCode::Backspace if ctrl || alt => e.delete_word_left(),
            KeyCode::Delete if ctrl || alt => e.delete_word_right(),
            KeyCode::Char('n') if alt => return self.editor_next_change(true),
            KeyCode::Char('p') if alt => return self.editor_next_change(false),
            KeyCode::Char('r') if alt => return self.editor_hunk_action(HunkAct::Revert),
            KeyCode::Char('s') if alt => return self.editor_hunk_action(HunkAct::Stage),
            KeyCode::Char('u') if alt => return self.editor_hunk_action(HunkAct::Unstage),
            KeyCode::Char('d') if alt => return self.editor_toggle_inline(),
            KeyCode::Char('c') if alt => return self.editor_toggle_fold(),
            KeyCode::Char('x') if alt => return self.toggle_patch_view(),
            KeyCode::Char('v') if alt => return self.editor_mark_reviewed(),
            KeyCode::Char('a') if alt => return self.ask_agent(),
            KeyCode::Char('m') if alt => {
                if !self.pr_comment_lines() {
                    self.toast("Alt+M comments on a file of the request open in Pull Requests (5)", false);
                }
                return;
            }
            KeyCode::Up if alt => e.move_lines(false),
            KeyCode::Down if alt => e.move_lines(true),
            KeyCode::Char(c) if !ctrl && !alt => e.type_char(c),
            KeyCode::Enter if !ctrl && !alt => e.newline(),
            KeyCode::Tab => e.tab(),
            KeyCode::BackTab => e.indent_lines(false),
            KeyCode::Backspace => e.backspace(),
            KeyCode::Delete => e.delete(),
            KeyCode::Left => e.left(shift, ctrl),
            KeyCode::Right => e.right(shift, ctrl),
            KeyCode::Up if ctrl => {
                e.scroll_by(-1);
                scroll_only = true;
            }
            KeyCode::Down if ctrl => {
                e.scroll_by(1);
                scroll_only = true;
            }
            KeyCode::Up => e.vertical(-1, shift),
            KeyCode::Down => e.vertical(1, shift),
            KeyCode::PageUp => {
                e.scroll_by(-page);
                e.vertical(-page, shift);
            }
            KeyCode::PageDown => {
                e.scroll_by(page);
                e.vertical(page, shift);
            }
            KeyCode::Home if ctrl => e.move_to((0, 0), shift),
            KeyCode::End if ctrl => {
                let r = e.lines.len() - 1;
                let c = e.lines[r].chars().count();
                e.move_to((r, c), shift);
            }
            KeyCode::Home => e.home(shift),
            KeyCode::End => e.end(shift),
            KeyCode::F(3) => {
                if e.find_query.is_empty() {
                    return self.editor_open_find();
                }
                e.find_next(!shift, false);
            }
            KeyCode::F(9) | KeyCode::Menu => {
                let (x, y) = (self.areas.editor_text.x + 2, self.areas.editor_text.y + 1);
                return self.editor_menu(x, y);
            }
            KeyCode::Esc => {
                if e.anchor.is_some() {
                    e.anchor = None;
                } else {
                    // Back to the list the file was opened from; the file stays on screen.
                    return self.leave_editor();
                }
            }
            _ => return,
        }
        if let Some(e) = self.editor.as_mut() {
            if !scroll_only {
                e.ensure_visible();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Layout: groups of tabbed views (dock.rs), drag and drop, pane mode
// ---------------------------------------------------------------------------

impl Areas {
    pub fn of(&self, v: Pane) -> Rect {
        self.views[v.index()]
    }
}

impl App {
    /// The view is on screen (the active tab of its group).
    pub fn visible(&self, p: Pane) -> bool {
        self.dock.shown(p)
    }

    /// `[layout]` in config.toml: the dock tree.
    fn load_layout(&mut self) {
        let Some(toml::Value::Table(t)) = crate::theme::config_get("layout") else {
            // A first start: the standard layout has AGENTS already; closing it
            // later must stick.
            crate::theme::config_set("agents_docked", toml::Value::Boolean(true));
            self.tabs = default_tabs();
            self.tab = 0;
            self.dock = self.tabs[0].dock.take().unwrap_or_else(crate::dock::Dock::workspace);
            self.focus = Pane::Agents;
            return;
        };
        // Tabs, each with its layout.
        if let Some(list) = t.get("tabs").and_then(|v| v.as_array()) {
            let mut tabs: Vec<TabSlot> = list
                .iter()
                .filter_map(|e| {
                    let name = e.get("name")?.as_str()?.to_string();
                    let mut dock = e.get("dock").and_then(crate::dock::Dock::from_toml).unwrap_or_else(crate::dock::Dock::minimal);
                    dock.ensure_repos();
                    let focus = e.get("focus").and_then(|f| f.as_str()).and_then(Pane::from_key).unwrap_or(Pane::Repos);
                    Some(TabSlot { name, dock: Some(dock), ed: None, focus })
                })
                .collect();
            if !tabs.is_empty() {
                let k = (t.get("tab").and_then(|v| v.as_integer()).unwrap_or(0).max(0) as usize).min(tabs.len() - 1);
                self.dock = tabs[k].dock.take().expect("dock");
                self.focus = tabs[k].focus;
                self.tabs = tabs;
                self.tab = k;
                if !self.visible(self.focus) {
                    self.focus = self.first_view();
                }
                return;
            }
        }
        // A layout from before tabs: keep it as a tab of its own, beside the new ones.
        if let Some(d) = t.get("dock").and_then(crate::dock::Dock::from_toml) {
            self.tabs = default_tabs();
            self.tabs.push(TabSlot { name: "Custom".into(), dock: None, ed: None, focus: Pane::Scm });
            self.tab = self.tabs.len() - 1;
            self.toast_long(format!("revisor has tabs now: Workspace, Changes, Reviews. Your layout is in Custom (Alt+{})", self.tabs.len()), 15);
            self.dock = d;
            // Layouts saved before the AGENTS view: give it its column, once.
            let docked = crate::theme::config_get("agents_docked").and_then(|v| v.as_bool()).unwrap_or(false);
            if !docked && !self.dock.has(Pane::Agents) {
                self.dock.move_to(Pane::Agents, crate::dock::Drop::Edge(crate::dock::Side::Right));
                self.save_layout();
            }
        }
        crate::theme::config_set("agents_docked", toml::Value::Boolean(true));
        self.dock.ensure_repos();
        self.save_layout();
        if !self.visible(self.focus) {
            // Start on a list, not in a view that takes typing (Search, Terminal).
            let order = [Pane::Scm, Pane::Graph, Pane::Repos, Pane::Explorer, Pane::Changes, Pane::Output, Pane::Search, Pane::Terminal, Pane::Agents];
            if let Some(p) = order.into_iter().find(|p| self.visible(*p)) {
                self.focus = p;
            }
        }
    }

    fn save_layout(&self) {
        let mut t = toml::Table::new();
        let tabs: Vec<toml::Value> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(k, s)| {
                let mut e = toml::Table::new();
                e.insert("name".into(), toml::Value::String(s.name.clone()));
                let dock = if k == self.tab { Some(&self.dock) } else { s.dock.as_ref() };
                if let Some(d) = dock {
                    e.insert("dock".into(), d.to_toml());
                }
                let focus = if k == self.tab { self.focus } else { s.focus };
                e.insert("focus".into(), toml::Value::String(focus.key().into()));
                toml::Value::Table(e)
            })
            .collect();
        t.insert("tabs".into(), toml::Value::Array(tabs));
        t.insert("tab".into(), toml::Value::Integer(self.tab as i64));
        crate::theme::config_set("layout", toml::Value::Table(t));
    }

    /// The first view to focus in the tab shown: not the repositories when
    /// there is anything else.
    fn first_view(&self) -> Pane {
        let shown = self.dock.shown_views();
        shown.iter().copied().find(|v| *v != Pane::Repos).or(shown.first().copied()).unwrap_or(Pane::Repos)
    }

    /// Show tab `k`: its layout, its editor, its focus.
    pub fn goto_tab(&mut self, k: usize) {
        if k >= self.tabs.len() {
            return;
        }
        if self.editing == Editing::Compose {
            self.compose = None;
        }
        self.editing = Editing::None;
        if k == self.tab {
            return;
        }
        // Put this tab away: its layout, focus and the files of its editor
        // (unsaved buffers are parked, so nothing is lost).
        self.save_tab_pos();
        self.park_editor();
        let ed = EdState { ed_tabs: std::mem::take(&mut self.ed_tabs), ed_tab: self.ed_tab, browsing: self.browsing, back: self.editor_back, diff: std::mem::take(&mut self.diff) };
        let next = self.tabs[k].dock.take().unwrap_or_else(crate::dock::Dock::minimal);
        let cur = std::mem::replace(&mut self.dock, next);
        let cur_tab = self.tab;
        self.tabs[cur_tab].dock = Some(cur);
        self.tabs[cur_tab].ed = Some(ed);
        self.tabs[cur_tab].focus = self.focus;
        self.tab = k;
        self.maximized = None;
        self.drop_target = None;
        // Its editor comes back on the file it showed.
        let ed = self.tabs[k].ed.take().unwrap_or_default();
        self.ed_tabs = ed.ed_tabs;
        self.ed_tab = 0;
        self.browsing = ed.browsing;
        self.editor_back = ed.back;
        self.diff = ed.diff;
        if !self.ed_tabs.is_empty() {
            self.switch_tab(ed.ed_tab.min(self.ed_tabs.len() - 1));
        }
        let f = self.tabs[k].focus;
        self.focus = if self.visible(f) { f } else { self.first_view() };
        self.save_layout();
    }

    /// The tab whose layout holds `p`, other than the one shown.
    fn tab_with(&self, p: Pane) -> Option<usize> {
        self.tabs.iter().enumerate().find(|(k, s)| *k != self.tab && s.dock.as_ref().is_some_and(|d| d.has(p))).map(|(k, _)| k)
    }

    pub fn new_tab(&mut self) {
        let n = self.tabs.len() + 1;
        let d = Dialog::new("New tab", "It starts with the repositories and an editor: add views from its menu or by dragging.").text("Name", &format!("Tab {n}"), "").ok("Create", |app, d| {
            let name = d.get_text(0).trim().to_string();
            let name = if name.is_empty() { format!("Tab {}", app.tabs.len() + 1) } else { name };
            app.tabs.push(TabSlot { name, dock: Some(crate::dock::Dock::minimal()), ed: None, focus: Pane::Changes });
            app.goto_tab(app.tabs.len() - 1);
        });
        self.dialog = Some(d);
    }

    /// Right-click on a tab.
    pub fn tab_menu(&mut self, k: usize, x: u16, y: u16) {
        let mut items = vec![
            item("Add View…", move |app| {
                app.goto_tab(k);
                app.add_view_menu(x, y + 1);
            }),
            item("Rename…", move |app| {
                let cur = app.tabs.get(k).map(|t| t.name.clone()).unwrap_or_default();
                app.dialog = Some(Dialog::new("Rename tab", "").text("Name", &cur, "").ok("Rename", move |app, d| {
                    let name = d.get_text(0).trim().to_string();
                    if let (false, Some(t)) = (name.is_empty(), app.tabs.get_mut(k)) {
                        t.name = name;
                        app.save_layout();
                    }
                }));
            }),
            item("Reset Layout…", move |app| {
                app.goto_tab(k);
                app.ask_reset_layout();
            }),
        ];
        if k > 0 {
            items.push(item("Move Left", move |app| app.move_tab(k, k - 1)));
        }
        if k + 1 < self.tabs.len() {
            items.push(item("Move Right", move |app| app.move_tab(k, k + 1)));
        }
        if self.tabs.len() > 1 {
            items.push(MenuItem::sep());
            items.push(item("Close Tab", move |app| app.close_layout_tab(k)));
        }
        items.push(MenuItem::sep());
        items.push(item("New Tab…", |app| app.new_tab()));
        let title = self.tabs.get(k).map(|t| t.name.clone()).unwrap_or_default();
        self.menu = Some(Menu::new(x, y, items).titled(title));
    }

    /// Views to add to the tab shown (those it does not have).
    pub fn add_view_menu(&mut self, x: u16, y: u16) {
        let items: Vec<MenuItem> = crate::dock::VIEWS
            .iter()
            .filter(|v| !self.dock.has(**v))
            .map(|v| {
                let v = *v;
                let t = v.title();
                item(format!("{}{}", &t[..1], t[1..].to_lowercase()), move |app| {
                    app.reveal_here(v);
                    app.set_focus(v);
                })
            })
            .collect();
        if items.is_empty() {
            return self.toast("This tab has every view", false);
        }
        self.menu = Some(Menu::new(x, y, items).titled("Add View"));
    }

    fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let t = self.tabs.remove(from);
        self.tabs.insert(to, t);
        if self.tab == from {
            self.tab = to;
        } else if self.tab == to {
            self.tab = from;
        }
        self.save_layout();
    }

    fn close_layout_tab(&mut self, k: usize) {
        if self.tabs.len() < 2 || k >= self.tabs.len() {
            return;
        }
        if k == self.tab {
            self.goto_tab(if k == 0 { 1 } else { k - 1 });
        }
        // Unsaved buffers of its editor are parked already; its tabs go.
        self.tabs.remove(k);
        if self.tab > k {
            self.tab -= 1;
        }
        self.save_layout();
    }

    /// Put a view in the tab shown, whatever the other tabs hold.
    fn reveal_here(&mut self, p: Pane) {
        if self.visible(p) {
            return;
        }
        let near = self.focused_group();
        self.dock.open(p, near);
        self.save_layout();
    }

    fn focused_group(&self) -> Option<u32> {
        self.dock.group_of(self.focus).map(|g| g.id)
    }

    /// Put a view on screen: bring it back if closed, else make it the active tab.
    pub fn reveal(&mut self, p: Pane) {
        if self.visible(p) {
            return;
        }
        // A view of another tab: go there (the editor, the repositories and
        // the output belong to every tab).
        if !self.dock.has(p) && !matches!(p, Pane::Changes | Pane::Repos | Pane::Output) {
            if let Some(k) = self.tab_with(p) {
                self.goto_tab(k);
                if self.visible(p) {
                    return;
                }
            }
        }
        let near = self.focused_group();
        let had = self.dock.has(p);
        let folded = self.dock.group_of(p).is_some_and(|g| g.collapsed);
        self.dock.open(p, near);
        if !had || folded {
            self.save_layout();
        }
    }

    /// Show a view without taking the place of the focused one (when both are
    /// tabs of the same group, the focused one stays).
    fn show_beside(&mut self, p: Pane) {
        let same = self.dock.group_of(p).is_some_and(|g| g.tabs.contains(&self.focus)) && self.focus != p;
        if !same {
            self.reveal(p);
        }
    }

    /// Close a view (the × of its group). The last view stays.
    pub fn close_view(&mut self, p: Pane) {
        if p == Pane::Repos {
            return self.toast("The repositories stay in every tab (fold them with _)", false);
        }
        if !self.dock.close(p) {
            return self.toast("At least one view stays open", false);
        }
        if self.maximized == Some(p) {
            self.maximized = None;
        }
        if self.focus == p || !self.visible(self.focus) {
            if let Some(v) = self.dock.shown_views().first().copied() {
                self.focus = v;
            }
        }
        self.save_layout();
    }

    /// Show or hide a view.
    pub fn toggle_pane(&mut self, p: Pane) {
        if self.dock.has(p) {
            self.close_view(p);
        } else {
            self.reveal(p);
            self.set_focus(p);
        }
    }

    /// Ctrl+B, like VSCode: hide or show the left column.
    fn toggle_sidebar(&mut self) {
        if !self.dock.toggle_side() {
            return self.toast("Nothing to hide: the layout has a single column", false);
        }
        if !self.visible(self.focus) {
            if let Some(v) = self.dock.shown_views().into_iter().find(|v| matches!(v, Pane::Changes | Pane::Graph)).or_else(|| self.dock.shown_views().first().copied()) {
                self.focus = v;
            }
        }
        self.save_layout();
    }

    /// Resetting throws a layout away: ask first.
    fn ask_reset_layout(&mut self) {
        let name = self.tabs[self.tab].name.clone();
        let d = Dialog::new("Reset Layout", format!("Put the '{name}' tab back to its default layout? Your arrangement of this tab is lost."))
            .danger()
            .ok("Reset", |app, _| app.reset_layout());
        self.dialog = Some(d);
    }

    fn reset_layout(&mut self) {
        self.dock = default_dock(&self.tabs[self.tab].name);
        self.maximized = None;
        if !self.visible(self.focus) {
            self.focus = Pane::Scm;
        }
        self.save_layout();
    }

    /// A tab is dragged to (x, y): find where it would land.
    fn drag_tab(&mut self, x: u16, y: u16) {
        use crate::dock::{Drop, Side};
        let Some((v, x0, y0, moved)) = self.tab_drag else { return };
        if !moved && x.abs_diff(x0) + y.abs_diff(y0) < 2 {
            return;
        }
        self.tab_drag = Some((v, x0, y0, true));
        self.maximized = None;
        let m = self.areas.main;
        // Screen edges: a new full-height column or full-width row.
        let edge = if x <= m.x {
            Some((Side::Left, Rect { width: m.width / 4, ..m }))
        } else if x + 1 >= m.right() {
            Some((Side::Right, Rect { x: m.right() - m.width / 4, width: m.width / 4, ..m }))
        } else if y + 1 >= m.bottom() {
            Some((Side::Bottom, Rect { y: m.bottom() - m.height * 3 / 10, height: m.height * 3 / 10, ..m }))
        } else {
            None
        };
        self.drop_target = match edge {
            Some((side, r)) => Some((Drop::Edge(side), r)),
            None => self.placed.group_at(x, y).map(|(g, r)| {
                // The title row and the middle: a tab; near an edge: beside.
                let fx = (x - r.x) as f32 / r.width.max(1) as f32;
                let fy = (y - r.y) as f32 / r.height.max(1) as f32;
                let near = [(fx, Side::Left), (1.0 - fx, Side::Right), (fy, Side::Top), (1.0 - fy, Side::Bottom)].into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((1.0, Side::Left));
                if y == r.y || near.0 > 0.25 {
                    (Drop::Tab(g), r)
                } else {
                    let half = match near.1 {
                        Side::Left => Rect { width: r.width / 2, ..r },
                        Side::Right => Rect { x: r.x + r.width / 2, width: r.width - r.width / 2, ..r },
                        Side::Top => Rect { height: r.height / 2, ..r },
                        Side::Bottom => Rect { y: r.y + r.height / 2, height: r.height - r.height / 2, ..r },
                    };
                    (Drop::Side(g, near.1), half)
                }
            }),
        };
    }

    /// The mouse button is up: drop the dragged tab, if it moved.
    fn drop_tab(&mut self) {
        let Some((v, _, _, moved)) = self.tab_drag.take() else { return };
        let target = self.drop_target.take();
        if let (true, Some((to, _))) = (moved, target) {
            self.dock.move_to(v, to);
            self.set_focus(v);
            self.save_layout();
        }
    }

    /// Pane mode (Ctrl+p): every key acts on the layout, like zellij.
    fn pane_key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Char('a') => {
                self.mode = Mode::Normal;
                let (x, y) = (self.areas.main.x + 2, self.areas.main.y + 1);
                self.add_view_menu(x, y);
            }
            KeyCode::Char('s') => self.toggle_sidebar(),
            KeyCode::Char('x') => self.close_view(self.focus),
            KeyCode::Char('z') | KeyCode::Char('f') => self.toggle_max(),
            KeyCode::Char('h') | KeyCode::Left => self.focus_dir('h'),
            KeyCode::Char('l') | KeyCode::Right => self.focus_dir('l'),
            KeyCode::Char('j') | KeyCode::Down => self.focus_dir('j'),
            KeyCode::Char('k') | KeyCode::Up => self.focus_dir('k'),
            KeyCode::Char('H') => self.move_focused(crate::dock::Side::Left),
            KeyCode::Char('L') => self.move_focused(crate::dock::Side::Right),
            KeyCode::Char('K') => self.move_focused(crate::dock::Side::Top),
            KeyCode::Char('J') => self.move_focused(crate::dock::Side::Bottom),
            KeyCode::Tab => self.cycle_focus(1),
            KeyCode::Char('n') if k.modifiers.contains(KeyModifiers::CONTROL) => self.mode = Mode::Resize,
            _ => self.mode = Mode::Normal,
        }
    }

    /// Pane mode H J K L: move the focused view next to the group on that side
    /// (or along the screen edge when there is none), like dragging its tab.
    fn move_focused(&mut self, side: crate::dock::Side) {
        use crate::dock::{Drop, Side};
        let v = self.focus;
        let Some((_, cur)) = self.placed.groups.iter().copied().find(|(g, _)| self.dock.group(*g).is_some_and(|g| g.tabs.contains(&v))) else { return };
        let (x, y) = match side {
            Side::Left => (cur.x.saturating_sub(2), cur.y + cur.height / 2),
            Side::Right => (cur.right() + 1, cur.y + cur.height / 2),
            Side::Top => (cur.x + cur.width / 2, cur.y.saturating_sub(2)),
            Side::Bottom => (cur.x + cur.width / 2, cur.bottom() + 1),
        };
        let to = match self.placed.group_at(x, y) {
            // The neighbour: stack as its tab.
            Some((g, _)) if !self.dock.group(g).is_some_and(|g| g.tabs.contains(&v)) => Drop::Tab(g),
            _ => Drop::Edge(side),
        };
        self.dock.move_to(v, to);
        self.set_focus(v);
        self.save_layout();
    }

    /// A click on a key hint in the bottom bar.
    fn bar_action(&mut self, a: BarAct) {
        match a {
            BarAct::PaneMode => self.mode = if self.mode == Mode::Pane { Mode::Normal } else { Mode::Pane },
            BarAct::ResizeMode => self.mode = if self.mode == Mode::Resize { Mode::Normal } else { Mode::Resize },
            BarAct::Done => {
                self.mode = Mode::Normal;
                self.save_layout();
            }
            BarAct::Menu => {
                if self.editor_focused() {
                    let (x, y) = (self.areas.editor_text.x + 2, self.areas.editor_text.y + 1);
                    self.editor_menu(x, y);
                } else {
                    self.context_menu();
                }
            }
            BarAct::Help => self.open_help(),
            BarAct::Quit => self.quit(),
            BarAct::Save => {
                self.editor_save();
            }
            BarAct::SideBar => self.toggle_sidebar(),
            BarAct::Zoom => self.toggle_max(),
            BarAct::Close => self.close_view(self.focus),
        }
    }

    fn open_help(&mut self) {
        self.help = true;
        self.help_scroll = 0;
    }

    /// The View menu: every view on/off, side bar, zoom, reset.
    pub fn view_menu(&mut self, x: u16, y: u16) {
        let mut items = vec![];
        for v in crate::dock::VIEWS {
            let has = self.dock.has(v);
            let title = v.title();
            let label = format!("{}{}", &title[..1], title[1..].to_lowercase());
            items.push(MenuItem { checked: Some(has), ..item(label, move |app| app.toggle_pane(v)) });
        }
        items.push(MenuItem::sep());
        items.push(MenuItem { hint: "Ctrl+B".into(), ..item("Toggle Side Bar", |app| app.toggle_sidebar()) });
        items.push(MenuItem { hint: "z".into(), ..item("Zoom the Focused View", |app| app.toggle_max()) });
        items.push(item("Reset Layout…", |app| app.ask_reset_layout()));
        items.push(MenuItem::sep());
        items.push(MenuItem { hint: ",".into(), ..item("Settings…", |app| app.open_settings()) });
        self.menu = Some(Menu::new(x, y, items).titled("View · drag a tab to move it"));
    }
}

// ---------------------------------------------------------------------------
// Explorer, Search, Terminal (filled in below)
// ---------------------------------------------------------------------------

impl App {
    /// List the open folders of the workspace again when one was opened, when a
    /// repository or its status changed, and every 2 seconds. Called while the
    /// view is drawn.
    pub fn ensure_explorer(&mut self) {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash, Hasher};
        self.root.hash(&mut h);
        let repo_mode = self.explorer.repo_mode;
        let active = self.repo().map(|r| r.id);
        (repo_mode, active).hash(&mut h);
        for r in self.repos.iter().filter(|r| !repo_mode || Some(r.id) == active) {
            (r.id, &r.path).hash(&mut h);
            if let Some(st) = &r.status {
                for f in st.unstaged.iter().chain(&st.staged).chain(&st.conflicts) {
                    (&f.path, f.code).hash(&mut h);
                }
            }
        }
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        (secs / 2).hash(&mut h);
        let mut open: Vec<&String> = self.explorer.open.iter().collect();
        open.sort();
        open.hash(&mut h);
        let stamp = h.finish();
        if self.explorer.stamp == stamp || self.explorer.loading {
            return;
        }
        self.explorer.loading = true;
        let repos: Vec<(u64, PathBuf, String)> = self.repos.iter().map(|r| (r.id, r.path.clone(), r.name.clone())).collect();
        let (root, tx) = (self.root.clone(), self.tx.clone());
        let only = if repo_mode { self.repo().map(|r| (r.id, r.path.clone())) } else { None };
        if repo_mode && only.is_none() {
            self.explorer.loading = false;
            return;
        }
        let open = self.explorer.open.clone();
        std::thread::spawn(move || {
            let result = match only {
                // The active repository alone, at the top of the tree.
                Some((id, path)) => crate::explore::list_workspace(&path, &[(id, path.clone(), String::new())], &open),
                None => crate::explore::list_workspace(&root, &repos, &open),
            };
            let _ = tx.send(Msg::Files { stamp, result });
        });
    }

    pub fn sender(&self) -> Sender<Msg> {
        self.tx.clone()
    }

    /// Resolve a path the agent gave (absolute, or relative to the workspace):
    /// a repository and the path in it, or a file beside the repositories.
    fn agent_path(&self, path: &str) -> Result<(Option<usize>, String), String> {
        let roots: Vec<PathBuf> = self.repos.iter().map(|r| r.path.clone()).collect();
        let cwd = self.agents.current().map(|s| s.dir.clone()).unwrap_or_else(|| self.root.clone());
        if let Some((i, rel)) = crate::sessions::locate(path, &cwd, &roots) {
            return Ok((Some(i), rel));
        }
        match self.loose_rel(path, &cwd) {
            Some(rel) => Ok((None, rel)),
            None => Err(format!("{path} is not a file of the user's workspace")),
        }
    }

    /// The agent's MCP tools (see mcp.rs). The keyboard stays where the user is.
    fn mcp_call(&mut self, tool: &str, args: &serde_json::Value) -> Result<String, String> {
        let path = args.get("path").and_then(|p| p.as_str()).unwrap_or("");
        let keep = self.focus;
        match tool {
            "open_file" => {
                let line = args.get("line").and_then(|l| l.as_u64()).map(|l| l.max(1) as usize);
                let end = args.get("end_line").and_then(|l| l.as_u64()).map(|l| l as usize);
                let (i, rel) = self.agent_path(path)?;
                self.reveal(Pane::Changes);
                match i {
                    Some(i) => self.open_path(i, &rel, line.map(|l| l - 1), false),
                    None => self.open_loose(&rel, line.map(|l| l - 1), false),
                }
                if let (Some(a), Some(b), Some(e)) = (line, end, self.editor.as_mut()) {
                    if b > a && b <= e.lines.len() {
                        e.anchor = Some((a - 1, 0));
                        e.row = b - 1;
                        e.col = e.lines[b - 1].chars().count();
                    }
                }
                // Each file the agent shows keeps a tab of its own.
                self.pin_tab();
                self.focus = keep;
                Ok(format!("Showing {rel}{} to the user in revisor.", line.map(|l| format!(" at line {l}")).unwrap_or_default()))
            }
            "show_changes" => {
                let (i, rel) = if path.is_empty() {
                    let Some((i, p, _)) = self.review_files().into_iter().next() else { return Ok("No uncommitted changes to review.".into()) };
                    (i, p)
                } else {
                    match self.agent_path(path)? {
                        (Some(i), rel) => (i, rel),
                        (None, rel) => return Err(format!("{rel} is not in a git repository: use open_file")),
                    }
                };
                let st = self.repos[i].status.clone().unwrap_or_default();
                let (staged, code) = match (st.unstaged.iter().find(|f| f.path == rel), st.staged.iter().find(|f| f.path == rel)) {
                    (Some(f), _) => (false, f.code),
                    (None, Some(f)) => (true, f.code),
                    _ => return Err(format!("{rel} has no uncommitted changes")),
                };
                if self.active != i {
                    self.set_active(i);
                }
                self.reveal(Pane::Changes);
                self.show_beside(Pane::Changes);
                let title = format!("{rel} ({})", if staged { "Index" } else { "Working Tree" });
                self.show_file(i, DiffTarget::Working { path: rel.clone(), staged, untracked: code == 'U' }, code, title, None);
                self.scm_reveal(&rel);
                self.pin_tab();
                self.focus = keep;
                Ok(format!("Showing the changes of {rel} ({}) to the user in revisor.", self.repos[i].name))
            }
            "propose_commit_message" => {
                let message = args.get("message").and_then(|m| m.as_str()).unwrap_or("").trim().to_string();
                if message.is_empty() {
                    return Err("message is empty".into());
                }
                let want = args.get("repo").and_then(|r| r.as_str()).unwrap_or("");
                let cwd = self.agents.current().map(|s| s.dir.clone()).unwrap_or_else(|| self.root.clone());
                let i = if want.is_empty() && self.repos.len() == 1 {
                    Some(0)
                } else {
                    let p = std::path::Path::new(want);
                    let abs = crate::git::canonical(&if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) });
                    self.repos.iter().position(|r| r.path == abs).or_else(|| self.repos.iter().position(|r| r.name == want))
                };
                let Some(i) = i else {
                    let names: Vec<&str> = self.repos.iter().map(|r| r.name.as_str()).collect();
                    return Err(format!("no repository \"{want}\" in the workspace; give its path or one of: {}", names.join(", ")));
                };
                if self.active != i {
                    self.set_active(i);
                }
                let msg = &mut self.repos[i].scm.msg;
                msg.set_text(&message);
                // Shown from its first line, not scrolled to its end.
                (msg.row, msg.col) = (0, 0);
                self.reveal(Pane::Scm);
                self.focus = keep;
                Ok(format!("The message is in the commit box of {}: the user will review it and commit.", self.repos[i].name))
            }
            "review_status" => {
                let mut out = String::new();
                for r in &self.repos {
                    let Some(st) = &r.status else { continue };
                    let mut files: Vec<(&str, char)> = st.conflicts.iter().map(|f| (f.path.as_str(), '!')).chain(st.unstaged.iter().chain(&st.staged).map(|f| (f.path.as_str(), f.code))).collect();
                    files.sort();
                    files.dedup_by_key(|f| f.0);
                    if files.is_empty() {
                        continue;
                    }
                    out.push_str(&format!("{} ({}):\n", r.name, r.path.display()));
                    for (p, c) in files {
                        out.push_str(&format!("  [{}] {c} {p}\n", if r.reviewed.is(p) { "x" } else { " " }));
                    }
                }
                Ok(if out.is_empty() { "No uncommitted changes.".into() } else { format!("[x] = reviewed by the user.\n{out}") })
            }
            _ => Err(format!("unknown tool {tool}")),
        }
    }

    // --- pull / merge requests ---------------------------------------------

    /// List the open requests of repository `i` (in the background).
    pub fn pulls_load(&mut self, i: usize) {
        let Some(r) = self.repos.get(i) else { return };
        let (id, path, tx) = (r.id, r.path.clone(), self.tx.clone());
        let p = self.pulls.entry(id).or_default();
        if p.loading {
            return;
        }
        p.loading = true;
        std::thread::spawn(move || {
            let result = crate::forge::detect(&path).map(|f| {
                let list = f.list();
                (f, list)
            });
            let _ = tx.send(Msg::PrList { repo: id, result });
        });
    }

    fn pulls_here(&self) -> Option<&crate::pulls::Pulls> {
        self.repo().and_then(|r| self.pulls.get(&r.id))
    }

    fn pulls_here_mut(&mut self) -> Option<&mut crate::pulls::Pulls> {
        let id = self.repo()?.id;
        self.pulls.get_mut(&id)
    }

    fn forge_here(&self) -> Option<crate::forge::Forge> {
        self.pulls_here().and_then(|p| p.forge.clone()).and_then(|f| f.ok())
    }

    pub fn pr_rows(&self) -> Vec<crate::pulls::Row> {
        use crate::pulls::Row;
        let Some(p) = self.pulls_here() else { return vec![] };
        match &p.open {
            Some(rv) => rv.rows(self.tree_view),
            None => (0..p.list.len()).map(Row::Pr).collect(),
        }
    }

    fn pr_sel(&self) -> usize {
        self.pulls_here().map(|p| p.open.as_ref().map(|r| r.sel).unwrap_or(p.sel)).unwrap_or(0)
    }

    fn pr_set_sel(&mut self, ri: usize) {
        let n = self.pr_rows().len();
        if let Some(p) = self.pulls_here_mut() {
            let ri = ri.min(n.saturating_sub(1));
            match p.open.as_mut() {
                Some(rv) => rv.sel = ri,
                None => p.sel = ri,
            }
        }
    }

    /// Fetch request `k` of the list and review it.
    fn pr_open(&mut self, k: usize) {
        let i = self.active;
        let Some(r) = self.repos.get(i) else { return };
        let (id, path, tx) = (r.id, r.path.clone(), self.tx.clone());
        let Some(f) = self.forge_here() else { return };
        let Some(p) = self.pulls.get_mut(&id) else { return };
        let Some(pr) = p.list.get(k).cloned() else { return };
        p.opening = Some(pr.number);
        self.toast(format!("Fetching {}{}…", f.kind.sigil(), pr.number), false);
        std::thread::spawn(move || {
            let result = f.open(&path, &pr);
            let _ = tx.send(Msg::PrOpened { repo: id, number: pr.number, result });
        });
    }

    fn pr_threads(&mut self, i: usize) {
        let Some(r) = self.repos.get(i) else { return };
        let (id, tx) = (r.id, self.tx.clone());
        let Some(f) = self.pulls.get(&id).and_then(|p| p.forge.clone()).and_then(|f| f.ok()) else { return };
        let Some(rv) = self.pulls.get_mut(&id).and_then(|p| p.open.as_mut()) else { return };
        rv.threads_loading = true;
        let n = rv.o.pr.number;
        std::thread::spawn(move || {
            let result = f.threads(n);
            let _ = tx.send(Msg::PrThreads { repo: id, number: n, result });
        });
    }

    /// Run a write on the forge in the background; `what` is the toast on success.
    fn pr_write(&mut self, what: &str, f: impl FnOnce(&crate::forge::Forge, &crate::forge::Opened) -> Result<(), String> + Send + 'static) {
        let Some(forge) = self.forge_here() else { return };
        let Some(id) = self.repo().map(|r| r.id) else { return };
        let tx = self.tx.clone();
        let Some(rv) = self.pulls.get_mut(&id).and_then(|p| p.open.as_mut()) else { return };
        rv.busy = Some(what.to_string());
        let o = rv.o.clone();
        let what = what.to_string();
        std::thread::spawn(move || {
            let result = f(&forge, &o);
            let _ = tx.send(Msg::PrDone { repo: id, number: o.pr.number, what, result });
        });
    }

    fn pr_click(&mut self, ri: usize, dbl: bool) {
        self.pr_set_sel(ri);
        self.pr_activate(ri, dbl);
    }

    /// Enter on a row: open a request, a file's diff; fold a thread or a folder.
    fn pr_activate(&mut self, ri: usize, pin: bool) {
        use crate::pulls::Row;
        let rows = self.pr_rows();
        let Some(row) = rows.get(ri).cloned() else { return };
        match row {
            Row::Pr(k) => self.pr_open(k),
            Row::Thread(t) | Row::Note(t, ..) => {
                // A thread on lines: to the file, where it is shown open.
                if self.pr_goto_thread(t) {
                    return;
                }
                if let Some(rv) = self.pulls_here_mut().and_then(|p| p.open.as_mut()) {
                    if !rv.expanded.remove(&t) {
                        rv.expanded.insert(t);
                    }
                }
            }
            Row::Dir(path, ..) => {
                if let Some(rv) = self.pulls_here_mut().and_then(|p| p.open.as_mut()) {
                    if !rv.collapsed.remove(&path) {
                        rv.collapsed.insert(path);
                    }
                }
            }
            Row::File(k, _) => self.pr_show_file(k, None, pin),
            Row::Title => self.pr_act(PrAct::Back),
            _ => {}
        }
    }

    /// Open the file of thread `t` at its line, the thread open under it, and
    /// move there. False for a thread about the whole request (or an outdated
    /// one whose file left the diff).
    fn pr_goto_thread(&mut self, t: usize) -> bool {
        let Some(th) = self.pulls_here().and_then(|p| p.open.as_ref()).and_then(|rv| rv.threads.get(t).cloned()) else { return false };
        let (Some(path), Some(line)) = (th.path, th.line) else { return false };
        let Some(k) = self.pulls_here().and_then(|p| p.open.as_ref()).and_then(|rv| rv.o.details.files.iter().position(|f| f.path == path)) else {
            self.toast(format!("{path} is no longer in the diff"), false);
            return false;
        };
        if let Some(rv) = self.pulls_here_mut().and_then(|p| p.open.as_mut()) {
            rv.set_inline_open(t, true);
        }
        self.pr_show_file(k, Some((line as usize).saturating_sub(1)), true);
        self.focus_editor();
        true
    }

    /// Show the diff of changed file `k` of the open request.
    fn pr_show_file(&mut self, k: usize, line: Option<usize>, pin: bool) {
        let i = self.active;
        let Some(rv) = self.pulls_here().and_then(|p| p.open.as_ref()) else { return };
        let Some(f) = rv.o.details.files.get(k).cloned() else { return };
        let target = DiffTarget::Revs { base: Some(rv.o.base.clone()), rev: rv.o.head.clone(), path: f.path.clone(), orig: f.orig.clone() };
        let sigil = self.forge_here().map(|f| f.kind.sigil()).unwrap_or('#');
        let title = format!("{} ({sigil}{})", f.path, rv.o.pr.number);
        self.show_beside(Pane::Changes);
        self.show_file(i, target, f.code, title, line);
        if pin {
            self.pin_tab();
        }
    }

    fn pr_toggle_reviewed(&mut self, ri: usize) {
        use crate::pulls::Row;
        let Some(Row::File(k, _)) = self.pr_rows().get(ri).cloned() else { return };
        let Some(gd) = self.repo().map(|r| r.git_dir.clone()) else { return };
        let Some(p) = self.pulls_here_mut() else { return };
        let Some(rv) = p.open.as_ref() else { return };
        let key = pr_key(p, rv.o.pr.number);
        let rv = p.open.as_mut().expect("open");
        let Some(path) = rv.o.details.files.get(k).map(|f| f.path.clone()) else { return };
        rv.toggle_reviewed(&gd, &key, &path);
    }

    /// The thread of the selected row, if it is in one.
    fn pr_thread_at_sel(&self) -> Option<usize> {
        use crate::pulls::Row;
        match self.pr_rows().get(self.pr_sel())? {
            Row::Thread(t) | Row::Note(t, ..) | Row::ThreadActions(t) => Some(*t),
            _ => None,
        }
    }

    pub fn pr_act(&mut self, a: PrAct) {
        let noun = self.forge_here().map(|f| f.kind.noun()).unwrap_or("request");
        match a {
            PrAct::Back => {
                if let Some(p) = self.pulls_here_mut() {
                    p.open = None;
                }
            }
            PrAct::Refresh => {
                let i = self.active;
                if self.pulls_here().is_some_and(|p| p.open.is_some()) {
                    self.pr_threads(i);
                } else {
                    if let Some(p) = self.pulls_here_mut() {
                        p.loaded = false;
                    }
                    self.pulls_load(i);
                }
            }
            PrAct::Browser => {
                let url = self.pulls_here().and_then(|p| match &p.open {
                    Some(rv) => Some(rv.o.pr.url.clone()),
                    None => p.list.get(p.sel).map(|pr| pr.url.clone()).or_else(|| p.forge.clone().and_then(|f| f.ok()).map(|f| f.web())),
                });
                if let Some(u) = url {
                    crate::sessions::open_url(&u);
                }
            }
            PrAct::Comment => {
                let d = Dialog::new(format!("Comment on the {noun}"), "").text("Comment", "", "Write a comment").ok("Comment", |app, d| {
                    let body = d.get_text(0);
                    if body.trim().is_empty() {
                        return;
                    }
                    app.pr_write("Comment posted", move |f, o| f.comment(o.pr.number, &body));
                });
                self.dialog = Some(d);
            }
            PrAct::Approve | PrAct::RequestChanges => {
                let (verdict, title, ok, done) = if a == PrAct::Approve {
                    (crate::forge::Verdict::Approve, format!("Approve the {noun}"), "Approve", "Approved")
                } else {
                    (crate::forge::Verdict::RequestChanges, "Request changes".to_string(), "Request changes", "Changes requested")
                };
                let mut d = Dialog::new(title, "").text("Comment", "", if a == PrAct::Approve { "Optional" } else { "What should change" }).ok(ok, move |app, d| {
                    let body = d.get_text(0);
                    app.pr_write(done, move |f, o| f.review(o.pr.number, verdict, &body));
                });
                if a == PrAct::RequestChanges {
                    d = d.danger();
                }
                self.dialog = Some(d);
            }
            PrAct::Reply(t) => {
                let Some(th) = self.pulls_here().and_then(|p| p.open.as_ref()).and_then(|rv| rv.threads.get(t).cloned()) else { return };
                // A thread on lines: answer it there, in the editor.
                if let (Some(path), Some(line)) = (th.path.clone(), th.line) {
                    if let Some(k) = self.pulls_here().and_then(|p| p.open.as_ref()).and_then(|rv| rv.o.details.files.iter().position(|f| f.path == path)) {
                        self.pr_show_file(k, Some((line as usize).saturating_sub(1)), false);
                        self.focus_editor();
                        return self.inline_act(IAct::Reply(t));
                    }
                }
                let place = match (&th.path, th.line) {
                    (Some(p), Some(l)) => format!("{p}:{l}"),
                    (Some(p), None) => p.clone(),
                    _ => format!("the {noun}"),
                };
                let last = th.notes.last().map(|n| format!("{}: {}", n.author, n.body.lines().next().unwrap_or(""))).unwrap_or_default();
                let d = Dialog::new(format!("Reply on {place}"), last).text("Reply", "", "Write a reply").ok("Reply", move |app, d| {
                    let body = d.get_text(0);
                    if body.trim().is_empty() {
                        return;
                    }
                    app.pr_write("Reply posted", move |f, o| f.reply(o.pr.number, &th, &body));
                });
                self.dialog = Some(d);
            }
            PrAct::Resolve(t) => {
                let Some(th) = self.pulls_here().and_then(|p| p.open.as_ref()).and_then(|rv| rv.threads.get(t).cloned()) else { return };
                if !th.resolvable {
                    return self.toast("This thread cannot be resolved", false);
                }
                let to = !th.resolved;
                self.pr_write(if to { "Thread resolved" } else { "Thread reopened" }, move |f, o| f.resolve(o.pr.number, &th, to));
            }
        }
    }

    /// Lines (1-based, new side) of the editor's file that have review threads,
    /// and whether all of them are resolved.
    pub fn pr_line_threads(&self) -> HashMap<usize, bool> {
        let mut out = HashMap::new();
        if !self.pr_file_open() {
            return out;
        }
        let (Some(ed), Some(rv)) = (self.editor.as_ref(), self.pulls_here().and_then(|p| p.open.as_ref())) else { return out };
        for t in rv.threads.iter().filter(|t| t.path.as_deref() == Some(ed.path.as_str()) && !t.old_side) {
            if let Some(l) = t.line {
                let e = out.entry(l as usize).or_insert(true);
                *e = *e && t.resolved;
            }
        }
        out
    }

    /// From file `path` of the open request, show the next (or previous) one;
    /// `unreviewed`: the next not reviewed yet.
    fn pr_step_file(&mut self, path: &str, forward: bool, unreviewed: bool) {
        let Some(rv) = self.pulls_here().and_then(|p| p.open.as_ref()) else { return };
        let files: Vec<String> = rv.o.details.files.iter().map(|f| f.path.clone()).collect();
        let n = files.len();
        let cur = files.iter().position(|p| p == path).unwrap_or(0);
        let next = (1..n).map(|d| if forward { (cur + d) % n } else { (cur + n - d) % n }).find(|k| !unreviewed || !rv.reviewed.contains(&files[*k]));
        let Some(k) = next else {
            return self.toast(if unreviewed { "Every file of the request is reviewed" } else { "No more changes in the request" }, false);
        };
        self.pr_show_file(k, None, false);
        if let Some(e) = self.editor.as_mut().filter(|e| e.path == files[k] && e.base.is_none()) {
            e.land = Some(forward);
        }
        self.focus_editor();
        self.toast(format!("{} {}", if forward { "▶" } else { "◀" }, files[k]), false);
    }

    /// The editor shows a file of the request open in Pull Requests.
    pub fn pr_file_open(&self) -> bool {
        let (Some(ed), Some(rv)) = (self.editor.as_ref(), self.pulls_here().and_then(|p| p.open.as_ref())) else { return false };
        matches!(&ed.src, Rev::Commit(h) if *h == rv.o.head)
    }

    /// Start a thread on the lines selected in the editor (a file of the open request).
    pub fn pr_comment_lines(&mut self) -> bool {
        let Some(ed) = self.editor.as_ref() else { return false };
        let Some(rv) = self.pulls_here().and_then(|p| p.open.as_ref()) else { return false };
        let Rev::Commit(head) = &ed.src else { return false };
        if *head != rv.o.head {
            return false;
        }
        let path = ed.path.clone();
        let old = rv.o.details.files.iter().find(|f| f.path == path).and_then(|f| f.orig.clone());
        let (from, to) = match ed.selection() {
            Some((s0, e0)) => (s0.0 as u32 + 1, if e0.1 == 0 && e0.0 > s0.0 { e0.0 as u32 } else { e0.0 as u32 + 1 }),
            None => (ed.row as u32 + 1, ed.row as u32 + 1),
        };
        let _ = old;
        self.compose = Some(Compose { thread: None, path, from, to, edit: TextEdit::with_text("", false) });
        self.editing = Editing::Compose;
        true
    }

    /// The threads of the editor's file laid out under their lines, for the
    /// editor's width (empty when it is not a file of the open request).
    pub fn pr_inline_rows(&self, width: u16) -> std::collections::BTreeMap<usize, Vec<crate::pulls::IRow>> {
        if !self.pr_file_open() {
            return Default::default();
        }
        let (Some(ed), Some(rv)) = (self.editor.as_ref(), self.pulls_here().and_then(|p| p.open.as_ref())) else { return Default::default() };
        let compose = self.compose.as_ref().filter(|c| c.path == ed.path).map(|c| (c.thread, c.line()));
        rv.inline_rows(&ed.path, width, compose)
    }

    pub fn inline_act(&mut self, a: IAct) {
        match a {
            IAct::Toggle(t) => {
                if let Some(rv) = self.pulls_here_mut().and_then(|p| p.open.as_mut()) {
                    let open = rv.inline_is_open(t);
                    rv.set_inline_open(t, !open);
                }
            }
            IAct::Reply(t) => {
                let Some(th) = self.pulls_here().and_then(|p| p.open.as_ref()).and_then(|rv| rv.threads.get(t).cloned()) else { return };
                let (Some(path), Some(line)) = (th.path, th.line) else { return };
                if let Some(rv) = self.pulls_here_mut().and_then(|p| p.open.as_mut()) {
                    rv.set_inline_open(t, true);
                }
                self.compose = Some(Compose { thread: Some(t), path, from: line, to: line, edit: TextEdit::with_text("", false) });
                self.editing = Editing::Compose;
            }
            IAct::Resolve(t) => self.pr_act(PrAct::Resolve(t)),
            IAct::Focus => {
                if self.compose.is_some() {
                    self.set_focus(Pane::Changes);
                    self.editing = Editing::Compose;
                }
            }
            IAct::Send => self.compose_send(),
            IAct::Cancel => {
                self.compose = None;
                self.editing = Editing::None;
            }
        }
    }

    fn compose_key(&mut self, k: KeyEvent) {
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        match k.code {
            KeyCode::Esc => self.inline_act(IAct::Cancel),
            KeyCode::Enter if !alt && !k.modifiers.contains(KeyModifiers::SHIFT) => self.compose_send(),
            // Alt+1-9 still go to the tabs; the text waits.
            KeyCode::Char(c @ '1'..='9') if alt => self.goto_tab((c as u8 - b'1') as usize),
            _ => {
                if let Some(c) = self.compose.as_mut() {
                    c.edit.handle_key(&k);
                }
            }
        }
    }

    fn compose_send(&mut self) {
        let Some(c) = self.compose.clone() else { return };
        let body = c.edit.text();
        if body.trim().is_empty() {
            return self.toast("Write something first (Esc cancels)", false);
        }
        self.compose = None;
        self.editing = Editing::None;
        match c.thread {
            Some(t) => {
                let Some(th) = self.pulls_here().and_then(|p| p.open.as_ref()).and_then(|rv| rv.threads.get(t).cloned()) else { return };
                self.pr_write("Reply posted", move |f, o| f.reply(o.pr.number, &th, &body));
            }
            None => {
                let old = self.pulls_here().and_then(|p| p.open.as_ref()).and_then(|rv| rv.o.details.files.iter().find(|f| f.path == c.path).and_then(|f| f.orig.clone()));
                let (path, from, to) = (c.path, c.from, c.to);
                self.pr_write("Comment posted", move |f, o| f.new_thread(o, &path, old.as_deref(), from, to, false, &body));
            }
        }
    }

    fn pulls_menu(&mut self) {
        let r = self.areas.of(Pane::Pulls);
        let open = self.pulls_here().is_some_and(|p| p.open.is_some());
        let mut items = vec![];
        if open {
            items.push(item("Comment…", |app| app.pr_act(PrAct::Comment)));
            items.push(item("Approve…", |app| app.pr_act(PrAct::Approve)));
            items.push(item("Request changes…", |app| app.pr_act(PrAct::RequestChanges)));
            if let Some(t) = self.pr_thread_at_sel() {
                items.push(MenuItem::sep());
                items.push(item("Reply…", move |app| app.pr_act(PrAct::Reply(t))));
                items.push(item("Resolve / reopen", move |app| app.pr_act(PrAct::Resolve(t))));
            }
            items.push(MenuItem::sep());
        }
        items.push(item("Open in browser", |app| app.pr_act(PrAct::Browser)));
        items.push(item("Refresh", |app| app.pr_act(PrAct::Refresh)));
        if open {
            items.push(item("Back to the list", |app| app.pr_act(PrAct::Back)));
        }
        self.menu = Some(Menu::new(r.x + 4, r.y + 2, items).titled("Pull request"));
    }

    fn pulls_key(&mut self, k: KeyEvent) {
        let n = self.pr_rows().len();
        let sel = self.pr_sel();
        let page = self.areas.of(Pane::Pulls).height.saturating_sub(4).max(1) as usize;
        let open = self.pulls_here().is_some_and(|p| p.open.is_some());
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.pr_set_sel(sel.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.pr_set_sel(sel + 1),
            KeyCode::PageUp => self.pr_set_sel(sel.saturating_sub(page)),
            KeyCode::PageDown => self.pr_set_sel(sel + page),
            KeyCode::Home => self.pr_set_sel(0),
            KeyCode::End => self.pr_set_sel(n.saturating_sub(1)),
            KeyCode::Enter => self.pr_activate(sel, true),
            KeyCode::Char(' ') if open => self.pr_toggle_reviewed(sel),
            KeyCode::Esc | KeyCode::Backspace if open => self.pr_act(PrAct::Back),
            KeyCode::Char('r') => self.pr_act(PrAct::Refresh),
            KeyCode::Char('o') => self.pr_act(PrAct::Browser),
            KeyCode::Char('c') if open => self.pr_act(PrAct::Comment),
            KeyCode::Char('a') if open => {
                if let Some(t) = self.pr_thread_at_sel() {
                    self.pr_act(PrAct::Reply(t));
                }
            }
            KeyCode::Char('x') if open => {
                if let Some(t) = self.pr_thread_at_sel() {
                    self.pr_act(PrAct::Resolve(t));
                }
            }
            _ => {}
        }
    }

    /// Fold or unfold a group in place (all its tabs); the focus leaves a folded one.
    pub fn toggle_collapse(&mut self, gid: u32) {
        if !self.dock.toggle_collapse(gid) {
            return self.toast("The last open view of a column or row stays open", false);
        }
        let folded = self.dock.group(gid).is_some_and(|g| g.collapsed);
        if folded && self.dock.group(gid).is_some_and(|g| g.tabs.contains(&self.focus)) {
            if let Some(v) = self.dock.groups().into_iter().find(|g| !g.collapsed).map(|g| g.view()) {
                self.set_focus(v);
            }
        }
        self.save_layout();
    }

    /// Name of the workspace (its folder).
    pub fn workspace_name(&self) -> String {
        self.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.root.to_string_lossy().into_owned())
    }

    /// Folder of repository `repo`, or the workspace folder.
    fn repo_dir(&self, repo: u64) -> PathBuf {
        self.idx(repo).map(|i| self.repos[i].path.clone()).unwrap_or_else(|| self.root.clone())
    }

    /// Status letter of a path in the active repository (' ' when unchanged).
    pub fn path_code(&self, path: &str) -> (char, Option<bool>) {
        let Some(st) = self.repo().and_then(|r| r.status.as_ref()) else { return (' ', None) };
        if st.conflicts.iter().any(|f| f.path == path) {
            return ('!', Some(false));
        }
        if let Some(f) = st.unstaged.iter().find(|f| f.path == path) {
            return (f.code, Some(false));
        }
        if let Some(f) = st.staged.iter().find(|f| f.path == path) {
            return (f.code, Some(true));
        }
        (' ', None)
    }

    /// Open `path` of repository `i` in the file view, at `line` (0-based).
    pub fn open_path(&mut self, i: usize, path: &str, line: Option<usize>, focus: bool) {
        let prev = self.active;
        if i != self.active {
            self.set_active(i);
        }
        let (code, staged) = self.path_code(path);
        // The file on disk (editable): against the index when it has unstaged
        // changes, else against HEAD.
        let target = match staged {
            Some(false) => DiffTarget::Working { path: path.to_string(), staged: false, untracked: code == 'U' },
            _ => DiffTarget::Uncommitted { path: path.to_string(), untracked: code == 'U' },
        };
        let title = path.to_string();
        let keep = self.focus;
        self.show_beside(Pane::Changes);
        self.open_browse = true;
        self.show_file(self.active, target, code, title, line);
        self.focus = if focus { Pane::Changes } else { keep };
        if focus {
            self.pin_tab();
        }
        let _ = prev;
    }

    fn explorer_open(&mut self, focus: bool) {
        let sel = self.explorer.sel;
        match self.explorer.row_path(sel) {
            Some((_, true)) => {
                self.explorer.toggle(sel);
            }
            Some((p, false)) => {
                let p = p.to_string();
                self.open_workspace_path(&p, None, focus);
            }
            None => {}
        }
    }

    /// The file on disk of a Files path ("" is the top of the tree).
    fn explorer_abs(&self, p: &str) -> PathBuf {
        if p.is_empty() {
            return match (self.explorer.repo_mode, self.repo()) {
                (true, Some(r)) => r.path.clone(),
                _ => self.root.clone(),
            };
        }
        match self.explorer.locate(p) {
            (crate::explore::WORKSPACE, rel) => self.root.join(rel),
            (id, rel) => {
                let base = self.repo_dir(id);
                if rel.is_empty() { base } else { base.join(rel) }
            }
        }
    }

    /// After a change on disk: list the files again, refresh the repositories.
    fn files_changed(&mut self) {
        self.explorer.stamp = 0;
        for i in 0..self.repos.len() {
            self.repos[i].last_status = None;
            self.request_status(i);
        }
    }

    /// Right-click in the Files view: on row `row`, or on the empty space below.
    fn explorer_menu(&mut self, row: Option<usize>, x: u16, y: u16) {
        let picked = row.and_then(|i| self.explorer.row_path(i)).map(|(p, d)| (p.to_string(), d));
        let (path, is_dir) = picked.clone().unwrap_or((String::new(), true));
        let abs = self.explorer_abs(&path);
        // New files and pasting go into the folder, or beside the file.
        let dir = if is_dir { abs.clone() } else { abs.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| self.root.clone()) };
        let rel = path.clone();
        let is_repo = picked.is_some() && self.explorer.mount_at(&path).is_some();
        let mut items = vec![];
        if picked.is_some() && !is_dir {
            let p = path.clone();
            items.push(item("Open", move |app| app.open_workspace_path(&p, None, true)));
            items.push(MenuItem::sep());
        }
        let d1 = dir.clone();
        items.push(item("New File…", move |app| app.new_file_dialog(d1, false)));
        let d2 = dir.clone();
        items.push(item("New Folder…", move |app| app.new_file_dialog(d2, true)));
        items.push(MenuItem::sep());
        if picked.is_some() && !is_repo {
            let a = abs.clone();
            items.push(item("Cut", move |app| app.file_clip = Some((a, true))));
            let a = abs.clone();
            items.push(item("Copy", move |app| app.file_clip = Some((a, false))));
        }
        let d3 = dir.clone();
        items.push(MenuItem { enabled: self.file_clip.is_some(), ..item("Paste", move |app| app.paste_file(d3)) });
        items.push(MenuItem::sep());
        let a = abs.clone();
        items.push(MenuItem { hint: "absolute".into(), ..item("Copy Path", move |app| app.copy_text(a.to_string_lossy().into_owned())) });
        if picked.is_some() {
            let r = rel.clone();
            items.push(MenuItem { hint: "workspace".into(), ..item("Copy Relative Path", move |app| app.copy_text(r)) });
        }
        if picked.is_some() && !is_repo {
            items.push(MenuItem::sep());
            let a = abs.clone();
            items.push(item("Rename…", move |app| app.rename_file_dialog(a)));
            let a = abs.clone();
            items.push(item("Delete…", move |app| app.delete_file_dialog(a)));
        }
        self.menu = Some(Menu::new(x, y, items));
    }

    fn copy_text(&mut self, text: String) {
        crate::copy_to_clipboard(&text);
        self.toast(format!("Copied {text}"), false);
        self.clipboard = text;
    }

    fn new_file_dialog(&mut self, dir: PathBuf, folder: bool) {
        let title = if folder { "New Folder" } else { "New File" };
        self.dialog = Some(Dialog::new(title, format!("In {}", short_home(&dir))).text("Name", "", if folder { "e.g. scripts" } else { "e.g. notes.md" }).ok("Create", move |app, d| {
            let name = d.get_text(0).trim().to_string();
            if name.is_empty() {
                return;
            }
            let p = dir.join(&name);
            if p.exists() {
                return app.toast(format!("{name} already exists"), true);
            }
            let res = if folder {
                std::fs::create_dir_all(&p)
            } else {
                p.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| std::fs::File::create(&p).map(|_| ()))
            };
            match res {
                Ok(()) => {
                    app.files_changed();
                    if !folder {
                        if let Some(rel) = app.loose_rel(&p.to_string_lossy(), &app.root.clone()) {
                            app.open_workspace_path(&rel, None, true);
                        }
                    }
                }
                Err(e) => app.toast(format!("{name}: {e}"), true),
            }
        }));
    }

    fn rename_file_dialog(&mut self, abs: PathBuf) {
        let name = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.dialog = Some(Dialog::new("Rename", short_home(&abs)).text("New name", &name, "").ok("Rename", move |app, d| {
            let new = d.get_text(0).trim().to_string();
            if new.is_empty() || new == name {
                return;
            }
            let to = abs.with_file_name(&new);
            if to.exists() {
                return app.toast(format!("{new} already exists"), true);
            }
            match std::fs::rename(&abs, &to) {
                Ok(()) => app.files_changed(),
                Err(e) => app.toast(format!("{name}: {e}"), true),
            }
        }));
    }

    fn delete_file_dialog(&mut self, abs: PathBuf) {
        let is_dir = abs.is_dir();
        let what = format!("Delete {}{}? This cannot be undone.", short_home(&abs), if is_dir { " and everything in it" } else { "" });
        self.dialog = Some(Dialog::new(if is_dir { "Delete Folder" } else { "Delete File" }, what).danger().ok("Delete", move |app, _| {
            let res = if abs.is_dir() { std::fs::remove_dir_all(&abs) } else { std::fs::remove_file(&abs) };
            match res {
                Ok(()) => app.files_changed(),
                Err(e) => app.toast(format!("{}: {e}", abs.display()), true),
            }
        }));
    }

    /// Paste the copied (or cut) file or folder into `dir`; a name that is taken
    /// gets " copy".
    fn paste_file(&mut self, dir: PathBuf) {
        let Some((from, cut)) = self.file_clip.clone() else { return };
        if !from.exists() {
            self.file_clip = None;
            return self.toast(format!("{} is gone", from.display()), true);
        }
        if dir.starts_with(&from) {
            return self.toast("Cannot paste a folder into itself", true);
        }
        let name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut to = dir.join(&name);
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() && from.is_file() => (s.to_string(), format!(".{e}")),
            _ => (name.clone(), String::new()),
        };
        let mut k = 1;
        while to.exists() {
            to = dir.join(if k == 1 { format!("{stem} copy{ext}") } else { format!("{stem} copy {k}{ext}") });
            k += 1;
        }
        let res = if cut {
            std::fs::rename(&from, &to).or_else(|_| copy_all(&from, &to).and_then(|_| if from.is_dir() { std::fs::remove_dir_all(&from) } else { std::fs::remove_file(&from) }))
        } else {
            copy_all(&from, &to)
        };
        match res {
            Ok(()) => {
                if cut {
                    self.file_clip = None;
                }
                self.files_changed();
            }
            Err(e) => self.toast(format!("{name}: {e}"), true),
        }
    }

    /// Open workspace path `p` (from the Files view): in its repository, or as a
    /// plain file beside them.
    pub fn open_workspace_path(&mut self, p: &str, line: Option<usize>, focus: bool) {
        match self.explorer.locate(p) {
            (crate::explore::WORKSPACE, rel) => self.open_loose(&rel, line, focus),
            (id, rel) => {
                if let Some(i) = self.idx(id) {
                    self.open_path(i, &rel, line, focus);
                }
            }
        }
    }

    /// Open a file of the workspace folder that no repository holds: editable,
    /// without a diff.
    pub fn open_loose(&mut self, path: &str, line: Option<usize>, focus: bool) {
        let keep = self.focus;
        self.show_beside(Pane::Changes);
        if self.open_loose_doc(path, line) {
            self.focus = if focus { Pane::Changes } else { keep };
            if focus {
                self.pin_tab();
            }
        }
    }

    fn open_loose_doc(&mut self, path: &str, line: Option<usize>) -> bool {
        use crate::explore::WORKSPACE;
        self.save_tab_pos();
        self.patch_view = false;
        self.diff.repo = None;
        self.diff.target = None;
        self.diff.lines.clear();
        self.diff.error = None;
        self.diff.loading = false;
        self.diff.title = path.to_string();
        let same = self.editor.as_ref().is_some_and(|e| e.repo == WORKSPACE && e.path == path);
        if !same {
            self.park_editor();
            let res = match self.parked.iter().position(|e| e.repo == WORKSPACE && e.path == path) {
                Some(k) => Ok(self.parked.remove(k)),
                None => Editor::open(WORKSPACE, self.root.clone(), Doc::new(path, Rev::Work, Rev::Work)),
            };
            match res {
                Ok(e) => {
                    self.editor = Some(e);
                    self.editor_drag = false;
                }
                Err(err) => {
                    self.toast(err, true);
                    return false;
                }
            }
        }
        self.browsing = true;
        if let Some(e) = self.editor.as_mut() {
            e.land = None;
            if let Some(l) = line {
                e.goto_line(l);
            }
        }
        self.register_tab(DiffTarget::Uncommitted { path: path.to_string(), untracked: false }, ' ', path.to_string(), true);
        true
    }

    fn explorer_key(&mut self, k: KeyEvent) {
        let n = self.explorer.rows.len();
        let page = self.areas.of(Pane::Explorer).height.saturating_sub(3).max(1) as usize;
        let e = &mut self.explorer;
        match k.code {
            KeyCode::Down | KeyCode::Char('j') => e.sel = (e.sel + 1).min(n.saturating_sub(1)),
            KeyCode::Up | KeyCode::Char('k') => e.sel = e.sel.saturating_sub(1),
            KeyCode::PageDown => e.sel = (e.sel + page).min(n.saturating_sub(1)),
            KeyCode::PageUp => e.sel = e.sel.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => e.sel = 0,
            KeyCode::End | KeyCode::Char('G') => e.sel = n.saturating_sub(1),
            KeyCode::Enter => self.explorer_open(true),
            KeyCode::Char(' ') | KeyCode::Char('o') => self.explorer_open(false),
            KeyCode::Right | KeyCode::Char('l') => match e.row_path(e.sel) {
                Some((p, true)) if !e.open.contains(p) => {
                    let s = e.sel;
                    e.toggle(s);
                }
                Some((_, true)) => e.sel = (e.sel + 1).min(n.saturating_sub(1)),
                _ => self.explorer_open(false),
            },
            KeyCode::Left | KeyCode::Char('h') => match e.row_path(e.sel) {
                Some((p, true)) if e.open.contains(p) => {
                    let s = e.sel;
                    e.toggle(s);
                }
                _ => {
                    if let Some(pi) = e.parent(e.sel) {
                        e.sel = pi;
                    }
                }
            },
            KeyCode::Char('-') => {
                e.open.clear();
                e.rebuild();
            }
            KeyCode::Char('.') => {
                // Reveal the file shown in the file view.
                if let Some((repo, p)) = self.editor.as_ref().map(|ed| (ed.repo, ed.path.clone())) {
                    let p = self.explorer.workspace_path(repo, &p);
                    self.explorer.reveal(&p);
                }
            }
            KeyCode::Char('/') => {
                self.set_focus(Pane::Search);
                self.search.field = Some(crate::explore::SField::Query);
            }
            KeyCode::Char('w') => self.explorer.toggle_mode(),
            _ => {}
        }
    }

    // --- search --------------------------------------------------------------

    /// Run the search again (each change of the query or an option).
    pub fn run_search(&mut self) {
        self.search.generation += 1;
        let q = self.search.query();
        if q.text.is_empty() {
            self.search.running = false;
            self.search.error = None;
            self.search.set_results(vec![], false);
            return;
        }
        self.search.running = true;
        let generation = self.search.generation;
        let repos: Vec<(u64, std::path::PathBuf, String)> = self
            .repos
            .iter()
            .enumerate()
            .filter(|(i, _)| self.search.all || *i == self.active)
            .map(|(_, r)| (r.id, r.path.clone(), r.name.clone()))
            .collect();
        let tx = self.tx.clone();
        // The workspace folder beside the repositories, when it is not one of them.
        let loose = (self.search.all && !self.repos.iter().any(|r| self.root.starts_with(&r.path)))
            .then(|| (self.root.clone(), crate::explore::mounts(&self.root, &self.repos.iter().map(|r| (r.id, r.path.clone(), r.name.clone())).collect::<Vec<_>>()), self.workspace_name()));
        std::thread::spawn(move || {
            let mut all = vec![];
            let mut cut = false;
            let mut left = crate::explore::MAX_MATCHES;
            let mut err = None;
            if let Some((root, mounts, name)) = loose {
                let files = crate::explore::loose_files(&root, &mounts);
                if let Ok((f, c)) = crate::explore::grep_loose(&root, &files, &name, &q, left) {
                    left -= f.iter().map(|f| f.matches.len()).sum::<usize>();
                    all.extend(f);
                    cut |= c;
                }
            }
            for (id, path, name) in repos {
                match crate::explore::grep(&path, id, &name, &q, left) {
                    Ok((f, c)) => {
                        left -= f.iter().map(|f| f.matches.len()).sum::<usize>();
                        all.extend(f);
                        cut |= c;
                        if left == 0 {
                            cut = true;
                            break;
                        }
                    }
                    Err(e) => err = err.or(Some(format!("{name}: {e}"))),
                }
            }
            let result = match err {
                Some(e) if all.is_empty() => Err(e),
                _ => Ok((all, cut)),
            };
            let _ = tx.send(Msg::Grep { generation, result });
        });
    }

    fn search_option(&mut self, o: u8) {
        let s = &mut self.search;
        match o {
            0 => s.case = !s.case,
            1 => s.word = !s.word,
            2 => s.regex = !s.regex,
            3 => s.all = !s.all,
            4 => return s.toggle_tree(),
            _ => return s.collapse_all(),
        }
        self.run_search();
    }

    fn search_open(&mut self, focus: bool) {
        use crate::explore::SRow;
        let Some(row) = self.search.rows.get(self.search.sel).cloned() else { return };
        match row {
            SRow::Repo(_) => {}
            SRow::Dir(repo, path, ..) => self.search.toggle_dir(repo, &path),
            SRow::File(fi, _) => self.search.toggle_file(fi),
            SRow::Match(fi, mi, _) => {
                let f = &self.search.results[fi];
                let m = &f.matches[mi];
                let (repo, path, line) = (f.repo, f.path.clone(), m.line);
                // The match, in chars (the editor counts chars).
                let span = m.ranges.first().map(|&(a, b)| (m.text[..a].chars().count(), m.text[..b].chars().count()));
                let found = if repo == crate::explore::WORKSPACE {
                    self.open_loose(&path, Some(line.saturating_sub(1)), focus);
                    true
                } else if let Some(i) = self.repos.iter().position(|r| r.id == repo) {
                    self.open_path(i, &path, Some(line.saturating_sub(1)), focus);
                    true
                } else {
                    false
                };
                if found {
                    // Select it, so it stands out.
                    if let (Some(e), Some((a, b))) = (self.editor.as_mut(), span) {
                        let row = line.saturating_sub(1);
                        if e.path == path && row < e.lines.len() {
                            let n = e.lines[row].chars().count();
                            e.row = row;
                            e.anchor = Some((row, a.min(n)));
                            e.col = b.min(n);
                            e.want_x = None;
                        }
                    }
                }
            }
        }
    }

    fn search_key(&mut self, k: KeyEvent) {
        use crate::explore::SField;
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        // Alt+C/W/R/A toggle the options, like VSCode.
        if alt {
            match k.code {
                KeyCode::Char('c') => return self.search_option(0),
                KeyCode::Char('w') => return self.search_option(1),
                KeyCode::Char('r') => return self.search_option(2),
                KeyCode::Char('a') => return self.search_option(3),
                _ => {}
            }
        }
        if let Some(f) = self.search.field {
            match k.code {
                KeyCode::Esc => self.search.field = None,
                KeyCode::Tab | KeyCode::BackTab => {
                    self.search.field = Some(if f == SField::Query { SField::Include } else { SField::Query });
                }
                KeyCode::Down | KeyCode::Enter => {
                    if !self.search.rows.is_empty() {
                        self.search.field = None;
                        if k.code == KeyCode::Enter {
                            self.search.sel = self.search.rows.iter().position(|r| matches!(r, crate::explore::SRow::Match(..))).unwrap_or(0);
                            self.search_open(false);
                        }
                    } else if f == SField::Query && k.code == KeyCode::Down {
                        self.search.field = Some(SField::Include);
                    }
                }
                KeyCode::Up if f == SField::Include => self.search.field = Some(SField::Query),
                _ => {
                    let e = match f {
                        SField::Query => &mut self.search.query,
                        SField::Include => &mut self.search.include,
                    };
                    let before = e.text();
                    e.handle_key(&k);
                    if e.text() != before {
                        self.run_search();
                    }
                }
            }
            return;
        }
        let n = self.search.rows.len();
        let page = self.areas.of(Pane::Search).height.saturating_sub(5).max(1) as usize;
        let s = &mut self.search;
        match k.code {
            KeyCode::Down | KeyCode::Char('j') => s.sel = (s.sel + 1).min(n.saturating_sub(1)),
            KeyCode::Up | KeyCode::Char('k') if s.sel == 0 => s.field = Some(SField::Query),
            KeyCode::Up | KeyCode::Char('k') => s.sel -= 1,
            KeyCode::PageDown => s.sel = (s.sel + page).min(n.saturating_sub(1)),
            KeyCode::PageUp => s.sel = s.sel.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => s.sel = 0,
            KeyCode::End | KeyCode::Char('G') => s.sel = n.saturating_sub(1),
            KeyCode::Char('/') | KeyCode::Char('i') | KeyCode::Esc => s.field = Some(SField::Query),
            KeyCode::Char('v') => s.toggle_tree(),
            KeyCode::Char('-') => s.collapse_all(),
            KeyCode::Enter => self.search_open(true),
            KeyCode::Char(' ') | KeyCode::Char('o') | KeyCode::Right | KeyCode::Char('l') | KeyCode::Left | KeyCode::Char('h') => self.search_open(false),
            KeyCode::Char('n') => {
                // Next match, opened.
                if let Some(i) = (s.sel + 1..n).find(|i| matches!(s.rows[*i], crate::explore::SRow::Match(..))) {
                    s.sel = i;
                    self.search_open(false);
                }
            }
            KeyCode::Char('N') => {
                if let Some(i) = (0..s.sel).rev().find(|i| matches!(s.rows[*i], crate::explore::SRow::Match(..))) {
                    s.sel = i;
                    self.search_open(false);
                }
            }
            _ => {}
        }
    }

    pub fn sessions(&self, p: Pane) -> &crate::sessions::Sessions {
        if p == Pane::Agents { &self.agents } else { &self.shells }
    }

    pub fn sessions_mut(&mut self, p: Pane) -> &mut crate::sessions::Sessions {
        if p == Pane::Agents { &mut self.agents } else { &mut self.shells }
    }

    fn push_session(&mut self, p: Pane, title: String, dir: PathBuf, program: Option<crate::term::Program>, agent: Option<crate::sessions::AgentRun>) {
        let id = self.next_session;
        self.next_session += 1;
        let set = self.sessions_mut(p);
        set.list.push(crate::sessions::Session { id, title, program, dir, term: None, error: None, agent });
        set.active = set.list.len() - 1;
    }

    pub fn new_shell(&mut self) {
        let title = self.shells.fresh_title(&crate::term::shell_name());
        // In the workspace folder, common to every repository (like the agent).
        let dir = self.root.clone();
        self.push_session(Pane::Terminal, title, dir, None, None);
    }

    /// Alt+N / "+": a new shell.
    fn new_session(&mut self, p: Pane) {
        if p == Pane::Terminal {
            self.new_shell();
        }
    }

    /// Dirty files of every repository now, with their modification time.
    fn snapshot_repos(&self) -> HashMap<u64, crate::sessions::Snapshot> {
        self.repos
            .iter()
            .filter_map(|r| {
                let st = r.status.as_ref()?;
                Some((r.id, st.staged.iter().chain(&st.unstaged).chain(&st.conflicts).map(|f| (f.path.clone(), crate::sessions::mtime(&r.path, &f.path))).collect()))
            })
            .collect()
    }

    /// The agent chosen once in the AGENTS view (`agent` in config.toml).
    pub fn configured_agent(&self) -> Option<crate::sessions::Agent> {
        let name = crate::theme::config_get("agent")?.as_str()?.to_string();
        crate::sessions::agents().into_iter().find(|a| a.name == name)
    }

    /// The launcher's choice: remember it everywhere, then start it.
    pub fn choose_agent(&mut self, k: usize) {
        let Some(agent) = crate::sessions::agents().into_iter().nth(k) else { return };
        if crate::sessions::resolve(&agent.command).is_none() {
            return self.not_installed(&agent);
        }
        crate::theme::config_set("agent", toml::Value::String(agent.name.clone()));
        self.start_agent(&agent);
        self.set_focus(Pane::Agents);
    }

    fn not_installed(&mut self, agent: &crate::sessions::Agent) {
        let cmd = crate::sessions::split_command(&agent.command).into_iter().next().unwrap_or_default();
        let mut msg = format!("revisor starts `{cmd}` from your PATH, and it is not there.");
        let url = agent.url.clone();
        if !url.is_empty() {
            msg.push_str(&format!("\n\nInstall {} from {url}, then try again.", agent.name));
        }
        let mut d = Dialog::new(format!("{} is not installed", agent.name), msg);
        if !url.is_empty() {
            d = d.ok("Open website", move |_, _| crate::sessions::open_url(&url));
        }
        self.dialog = Some(d);
    }

    /// The agent's session, in the workspace folder (common to every repository).
    fn start_agent(&mut self, agent: &crate::sessions::Agent) {
        let Some(program) = crate::sessions::resolve(&agent.command) else { return };
        self.agents.list.clear();
        let run = crate::sessions::AgentRun { before: self.snapshot_repos() };
        let root = self.root.clone();
        self.push_session(Pane::Agents, agent.name.clone(), root, Some(program), Some(run));
    }

    /// "⇄ Change agent": stop the current one (asking if it runs), forget it, show the launcher.
    pub fn change_agent(&mut self) {
        let forget = |app: &mut App| {
            app.agents.list.clear();
            crate::theme::config_set("agent", toml::Value::String(String::new()));
            for i in 0..app.repos.len() {
                app.update_agent_touched(i);
            }
            app.reveal(Pane::Agents);
            app.set_focus(Pane::Agents);
        };
        match self.agents.current() {
            Some(s) if !s.exited() && s.term.is_some() => {
                let name = s.title.clone();
                self.dialog = Some(
                    Dialog::new("Change agent", format!("{name} is running; changing the agent stops it."))
                        .danger()
                        .ok("Stop and change", move |app, _| forget(app)),
                );
            }
            _ => forget(self),
        }
    }

    /// Right-click on the AGENTS view.
    fn agent_menu(&mut self, x: u16, y: u16) {
        let mut items = vec![];
        if let Some(s) = self.agents.current() {
            let name = s.title.clone();
            items.push(item(format!("Restart {name}"), |app| {
                if let Some(a) = app.configured_agent() {
                    app.start_agent(&a);
                }
            }));
        }
        items.push(item("Change agent…", |app| app.change_agent()));
        if self.configured_agent().is_some() {
            items.push(item("Connect to revisor (MCP)…", |app| app.connect_agent()));
            items.push(item("Commit message rules…", |app| app.commit_instructions_dialog()));
        }
        self.menu = Some(Menu::new(x, y, items).titled("Agent"));
    }

    /// Register `revisor mcp` with the agent, with the agent's own official
    /// command, shown first and run (in the Terminal view) only if the user agrees.
    fn connect_agent(&mut self) {
        let Some(agent) = self.configured_agent() else { return };
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "revisor".into());
        let what = "The agent can then show you files and changes in revisor \
                    (open_file, show_changes) and see what you marked as reviewed (review_status).";
        match crate::mcp::add_command(&agent) {
            Some(cmd) => {
                let msg = format!("{what}\n\nrevisor will run {}'s own command, in the Terminal view:\n\n  {cmd}\n\nThen restart {} (right-click → Restart).", agent.name, agent.name);
                self.dialog = Some(Dialog::new(format!("Connect {} to revisor", agent.name), msg).ok("Run it", move |app, _| {
                    let words = crate::sessions::split_command(&cmd);
                    let Some(program) = words.first().and_then(|w| crate::sessions::resolve(w)) else { return };
                    let program = crate::term::Program { args: program.args.iter().cloned().chain(words[1..].iter().cloned()).collect(), ..program };
                    let dir = app.root.clone();
                    let title = app.shells.fresh_title("mcp add");
                    app.push_session(Pane::Terminal, title, dir, Some(program), None);
                    app.reveal(Pane::Terminal);
                }));
            }
            None => {
                let msg = format!(
                    "{what}\n\nAdd a local (stdio) MCP server named \"revisor\" to {}'s settings, with this command:\n\n  {exe} mcp\n\nThen restart {}. (Copied to the clipboard.)",
                    agent.name, agent.name
                );
                crate::copy_to_clipboard(&format!("{exe} mcp"));
                self.dialog = Some(Dialog::new(format!("Connect {} to revisor", agent.name), msg));
            }
        }
    }

    /// Close session `k`; a running agent asks first.
    fn close_session(&mut self, p: Pane, k: usize) {
        let Some(s) = self.sessions(p).list.get(k) else { return };
        if s.agent.is_some() && !s.exited() && s.term.is_some() {
            let name = s.title.clone();
            self.dialog = Some(
                Dialog::new(format!("Stop {name}?"), format!("{name} is still running in this session; closing it ends the process."))
                    .danger()
                    .ok("Stop", move |app, _| app.drop_session(p, k)),
            );
            return;
        }
        self.drop_session(p, k);
    }

    fn drop_session(&mut self, p: Pane, k: usize) {
        self.sessions_mut(p).close(k);
        if p == Pane::Agents {
            for i in 0..self.repos.len() {
                self.update_agent_touched(i);
            }
        }
    }

    /// Keys typed into a session (or the agent launcher).
    fn session_key(&mut self, p: Pane, k: KeyEvent) {
        if p == Pane::Agents && self.agents.list.is_empty() {
            let n = crate::sessions::agents().len();
            match k.code {
                KeyCode::Up | KeyCode::Char('k') => self.agents.launcher = self.agents.launcher.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => self.agents.launcher = (self.agents.launcher + 1).min(n.saturating_sub(1)),
                KeyCode::Enter => self.choose_agent(self.agents.launcher),
                _ => {}
            }
            return;
        }
        let Some(s) = self.sessions_mut(p).current_mut() else { return };
        if s.exited() {
            // Enter starts the program again (on the next draw).
            if k.code == KeyCode::Enter {
                s.term = None;
                s.error = None;
            }
            return;
        }
        let Some(t) = s.term.as_mut() else { return };
        // Shift+PageUp/PageDown scroll the history, like most terminals.
        match (k.code, k.modifiers.contains(KeyModifiers::SHIFT)) {
            (KeyCode::PageUp, true) => t.scroll(10),
            (KeyCode::PageDown, true) => t.scroll(-10),
            _ => {
                t.key(k);
            }
        }
    }

    /// Start the shown session if needed and fit it to the view (called while drawing).
    pub fn ensure_session(&mut self, p: Pane, rows: u16, cols: u16) {
        if p == Pane::Terminal && self.shells.list.is_empty() {
            self.new_shell();
        }
        if p == Pane::Agents && self.agents.list.is_empty() {
            match self.configured_agent() {
                Some(a) if crate::sessions::resolve(&a.command).is_some() => self.start_agent(&a),
                _ => return,
            }
        }
        let tx = self.tx.clone();
        let Some(s) = self.sessions_mut(p).current_mut() else { return };
        if s.term.is_none() && s.error.is_none() {
            let id = s.id;
            match crate::term::Terminal::spawn(&s.dir, rows, cols, s.program.as_ref(), move |c| {
                let _ = tx.send(Msg::Term { id, chunk: c });
            }) {
                Ok(t) => s.term = Some(t),
                Err(e) => s.error = Some(e),
            }
        }
        if let Some(t) = s.term.as_mut() {
            t.resize(rows, cols);
        }
    }

    /// Ctrl+click on a session's screen: open the file:line or URL there.
    fn open_term_link(&mut self, p: Pane, row: u16, col: u16) {
        let Some(s) = self.sessions(p).current() else { return };
        let Some(t) = s.term.as_ref() else { return };
        let scr = t.parser.screen();
        let (_, cols) = scr.size();
        // One char per cell, so that `col` indexes the text.
        let line: String = (0..u16::from(cols))
            .map(|c| scr.cell(row, c).filter(|x| x.has_contents()).and_then(|x| x.contents().chars().next()).unwrap_or(' '))
            .collect();
        let dir = s.dir.clone();
        match crate::sessions::link_at(&line, col as usize) {
            Some(crate::sessions::Link::Url(u)) => {
                self.toast(format!("Opening {u}"), false);
                crate::sessions::open_url(&u);
            }
            Some(crate::sessions::Link::File { path, line, .. }) => {
                let roots: Vec<PathBuf> = self.repos.iter().map(|r| r.path.clone()).collect();
                match crate::sessions::locate(&path, &dir, &roots) {
                    Some((i, rel)) => {
                        // You asked to see it: even when the editor shares this view's group.
                        self.reveal(Pane::Changes);
                        self.open_path(i, &rel, line.map(|l| l - 1), true);
                    }
                    None => match self.loose_rel(&path, &dir) {
                        // A file beside the repositories.
                        Some(rel) => {
                            self.reveal(Pane::Changes);
                            self.open_loose(&rel, line.map(|l| l - 1), true);
                        }
                        None => self.toast(format!("{path}: not a file of the workspace"), true),
                    },
                }
            }
            None => {}
        }
    }

    /// The workspace-relative path of `path` (absolute, or relative to `cwd`),
    /// when it names a file of the workspace folder.
    fn loose_rel(&self, path: &str, cwd: &std::path::Path) -> Option<String> {
        let p = std::path::Path::new(path);
        let abs = if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) };
        if !abs.is_file() {
            return None;
        }
        let abs = crate::git::canonical(&abs);
        let root = crate::git::canonical(&self.root);
        let rel = abs.strip_prefix(&root).ok()?;
        Some(rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"))
    }

    /// Recompute which changed files of repository `i` an agent touched.
    fn update_agent_touched(&mut self, i: usize) {
        let r = &self.repos[i];
        let mut set = HashSet::new();
        let snaps: Vec<&crate::sessions::Snapshot> = self.agents.list.iter().filter_map(|s| s.agent.as_ref()?.before.get(&r.id)).collect();
        if let (Some(st), false) = (r.status.as_ref(), snaps.is_empty()) {
            for f in st.staged.iter().chain(&st.unstaged).chain(&st.conflicts) {
                let now = crate::sessions::mtime(&r.path, &f.path);
                if self.user_saves.get(&(r.id, f.path.clone())).is_some_and(|t| Some(*t) == now) {
                    continue;
                }
                if snaps.iter().any(|snap| snap.get(&f.path).is_none_or(|before| *before != now)) {
                    set.insert(f.path.clone());
                }
            }
        }
        let id = r.id;
        self.agent_touched.insert(id, set);
    }

    fn scroll_view(&mut self, p: Pane, d: i32) {
        let add = |v: usize, max: usize| ((v as i64 + d as i64).max(0) as usize).min(max);
        match p {
            Pane::Terminal | Pane::Agents => {
                if let Some(t) = self.sessions_mut(p).current_mut().and_then(|s| s.term.as_mut()) {
                    t.scroll(-d as isize);
                }
            }
            Pane::Explorer => {
                let h = self.areas.of(p).height.saturating_sub(2) as usize;
                self.explorer.scroll = add(self.explorer.scroll, self.explorer.rows.len().saturating_sub(h));
            }
            _ => {
                let h = self.areas.of(p).height.saturating_sub(5) as usize;
                self.search.scroll = add(self.search.scroll, self.search.rows.len().saturating_sub(h));
            }
        }
    }
}

/// Copy a file, or a folder and everything in it (links copied as files).
fn copy_all(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_all(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

/// A path for titles: the home folder as `~`.
pub fn short_home(p: &std::path::Path) -> String {
    let s = p.to_string_lossy().into_owned();
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    match s.strip_prefix(&home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with(['/', '\\'])) => format!("~{rest}"),
        _ => s,
    }
}

// ---------------------------------------------------------------------------
// Self-update
// ---------------------------------------------------------------------------

impl App {
    /// Look for a newer release in the background (`manual` reports "up to date" and errors).
    pub fn check_updates(&mut self, manual: bool) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = crate::update::check_latest();
            // A failed check (offline, rate limit) is tried again next hour.
            if !manual && result.is_ok() {
                crate::update::mark_checked();
            }
            let _ = tx.send(Msg::UpdateCheck { manual, result });
        });
    }

    pub fn update_dialog(&mut self) {
        if self.update_running {
            return self.toast("The update is already downloading…", false);
        }
        let Some(r) = self.update.clone() else { return };
        let exe = crate::update::exe_path().map(|p| p.display().to_string()).unwrap_or_else(|_| "revisor".into());
        let msg = format!(
            "revisor {} is available (you have {}).\nRelease notes: {}\n\nrevisor will download it from GitHub, verify its SHA-256 checksum and replace {exe}.",
            r.version,
            crate::update::current_version(),
            r.url
        );
        self.dialog = Some(Dialog::new("Update revisor", msg).ok("Update", move |app, _| {
            app.update_running = true;
            app.toast(format!("Downloading revisor {}…", r.version), false);
            let tx = app.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Msg::UpdateDone(crate::update::install(&r)));
            });
        }));
    }
}

/// Key of a request in the reviewed-marks file: host/project#number.
fn pr_key(p: &crate::pulls::Pulls, n: u64) -> String {
    match p.forge.as_ref().and_then(|f| f.as_ref().ok()) {
        Some(f) => format!("{}/{}#{n}", f.host, f.project),
        None => format!("#{n}"),
    }
}
