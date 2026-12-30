//! A fast, native re-creation of the Windows 11 File Explorer.
#![windows_subsystem = "windows"]
mod copy;
mod gfx;
mod shell;
mod view;

use copy::{Clash, Job, Phase};
use gfx::*;
use shell::{Col, Listing, Loader, Msg, NavItem, Op, Tx};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, mpsc};
use std::time::Instant;
use view::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::ApplicationInstallationAndServicing::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, GetClipboardSequenceNumber};
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const SETTINGS: &str = "Software\\ExplorerRs";
const FOLDERS: &str = "Software\\ExplorerRs\\Folders";
const T_CARET: usize = 1;
const T_REFRESH: usize = 2;
const T_SEARCH: usize = 3;
const T_SUBMENU: usize = 4;
const T_TIP: usize = 5;
const T_JOBS: usize = 6;
/// Columns in the speed graph.
pub const GRAPH: usize = 82;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    XL,
    L,
    M,
    S,
    List,
    Details,
    Tiles,
    Content,
}
pub const VIEWS: [View; 8] = [View::XL, View::L, View::M, View::S, View::List, View::Details, View::Tiles, View::Content];
pub const COLS: [Col; 4] = [Col::Name, Col::Date, Col::Type, Col::Size];

#[derive(Clone, PartialEq, Debug)]
pub enum Hit {
    None,
    Tab(usize),
    TabClose(usize),
    NewTab,
    Min,
    Max,
    Close,
    Address,
    Crumb(String),
    /// Chevron after a breadcrumb: lists the subfolders of that location.
    Chevron(String),
    Search,
    SearchGo,
    Cmd(Cmd),
    Nav(usize),
    NavArrow(usize),
    NavEmpty,
    NavSplit,
    NavBar,
    Files,
    ListBar,
    Header(usize),
    HeaderSplit(usize),
    Fav(bool),
    Job(usize, Act),
}
/// Buttons on a copy or move panel.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Body,
    Pause,
    Cancel,
    Say(Clash),
    Retry,
    Undo,
    Close,
}
#[derive(Clone, PartialEq, Debug)]
pub enum Cmd {
    None,
    Back,
    Forward,
    Up,
    Refresh,
    MenuNew,
    MenuSort,
    MenuView,
    MenuMore,
    NewFolder,
    NewFile(&'static str),
    Cut,
    Copy,
    Paste,
    Rename,
    Share,
    Delete,
    Open,
    OpenTab,
    OpenWindow,
    OpenWith,
    Terminal,
    CopyPath,
    Pin,
    Props,
    Classic,
    Undo,
    SelectAll,
    SelectNone,
    Invert,
    Sort(Col),
    Order(bool),
    Group(Option<Col>),
    View(View),
    DetailsPane,
    NavPane,
    Compact,
    ShowExt,
    ShowHidden,
    Options,
    Go(String),
    GoTab(String),
    GoWindow(String),
    PropsOf(String),
    Window(Box<Hit>),
}

pub struct Group {
    pub name: String,
    pub start: usize,
    pub end: usize,
}
pub struct Tab {
    id: u32,
    pub loc: String,
    back: Vec<String>,
    fwd: Vec<String>,
    seq: u32,
    pub list: Listing,
    pub order: Vec<u32>,
    pub groups: Vec<Group>,
    pub sel: Vec<bool>,
    pub nsel: usize,
    /// Position in `order`; usize::MAX when nothing has focus.
    pub focus: usize,
    anchor: usize,
    pub view: View,
    pub by: Col,
    pub desc: bool,
    pub group: Option<Col>,
    pub scroll: f32,
    goal: f32,
    pub query: String,
    /// Number of the request this tab is waiting for; a running search stops when it changes.
    live: Arc<AtomicU32>,
    pub busy: bool,
    pub err: Option<String>,
    want: Vec<String>,
    loaded: String,
}
#[derive(Clone, Copy, PartialEq)]
pub enum EditKind {
    Address,
    Search,
    Rename(usize),
}
pub struct Edit {
    pub kind: EditKind,
    pub text: Vec<u16>,
    pub caret: usize,
    pub anchor: usize,
    pub scroll: Cell<f32>,
    pub rect: Cell<R>,
    pub blink: bool,
}
#[derive(Clone, Default)]
pub enum Ico {
    #[default]
    None,
    Glyph(u16),
    Path(&'static str, &'static str),
    Sys(i32),
}
#[derive(Clone)]
pub struct Item {
    pub label: String,
    pub ico: Ico,
    pub cmd: Cmd,
    pub on: bool,
    pub dot: bool,
    pub sep: bool,
    pub hint: &'static str,
    pub sub: Vec<Item>,
    /// The row of icon buttons on top of context menus.
    pub strip: Vec<(Ico, &'static str, Cmd, bool)>,
}
pub struct Menu {
    hwnd: HWND,
    surf: Surf,
    pub items: Vec<Item>,
    pub hot: Option<(usize, usize)>,
    pub open: Option<usize>,
    pub row: f32,
    pub w: f32,
    pub h: f32,
    pub scroll: f32,
}
/// A running or just finished copy or move, as the panel shows it.
pub struct JobView {
    pub job: Arc<Job>,
    pub st: copy::Status,
    /// Clipboard state to clear when a cut has been pasted.
    cut: u32,
    undoing: bool,
    /// 0 = hidden, 1 = fully slid in.
    pub show: f32,
    /// Finished share, 0 to 1, and how fast it grows per second.
    pub part: f32,
    pub pace: f32,
    pub rate: f32,
    pub hist: [f32; GRAPH],
    last: (Instant, f64, f32),
    over: Option<Instant>,
    /// Length of the undo list right after this job was added to it.
    pub undo_at: usize,
}
struct Tip {
    hwnd: HWND,
    surf: Surf,
}
enum Undo {
    Rename(String, String),
    New(Vec<String>),
    Moved(Vec<(String, String)>),
}
enum Modal {
    Quit,
    Classic(String, Vec<String>),
    Drag(Vec<String>),
    Verb(String, Vec<String>, &'static str),
}
#[derive(PartialEq, Clone, Copy)]
enum Drag {
    None,
    /// Mouse is down on an item; may become drag and drop.
    Item,
    Marquee(f32, f32),
    NavSplit,
    Column(usize, f32, f32),
    ListBar(f32, f32),
    NavBar(f32, f32),
    Text,
}

pub struct App {
    hwnd: HWND,
    pub g: Gfx,
    surf: Option<Surf>,
    size: (u32, u32),
    pub scale: f32,
    pub w: f32,
    pub h: f32,
    pub active: bool,
    pub maxed: bool,
    pub accent: u32,
    pub pal: &'static Pal,
    pub tabs: Vec<Tab>,
    pub cur: usize,
    next_id: u32,
    pub nav: Vec<NavItem>,
    pub nav_w: f32,
    pub nav_scroll: f32,
    pub nav_on: bool,
    pub details_on: bool,
    pub compact: bool,
    pub show_ext: bool,
    show_hidden: bool,
    pub cols: [f32; 4],
    pub favs: bool,
    pub regions: RefCell<Vec<(R, Hit)>>,
    pub hover: Hit,
    pub hot: Option<usize>,
    pub down: Hit,
    drag: Drag,
    mouse: (f32, f32),
    press: (f32, f32),
    pub marquee: Option<R>,
    marquee_base: Vec<bool>,
    deferred: Option<usize>,
    pub edit: Option<Edit>,
    pub menus: Vec<Menu>,
    modal: Option<Modal>,
    pub kinds: HashMap<u32, (i32, String)>,
    pub icons: HashMap<u64, i32>,
    pub names: HashMap<String, (String, i32)>,
    pub asked: RefCell<HashSet<String>>,
    pub wants: RefCell<Vec<shell::Req>>,
    pub cut: HashSet<String>,
    pub can_paste: bool,
    pub drop_hi: Option<String>,
    undo: Vec<Undo>,
    pub jobs: Vec<JobView>,
    bar: Option<ITaskbarList3>,
    /// 1 = close when the jobs are done, 2 = close as soon as they have stopped.
    closing: u8,
    /// Breadcrumb whose folder menu is loading.
    crumb: String,
    tip: Option<Tip>,
    tip_key: u32,
    tip_text: String,
    /// Folder the open tip is about.
    tip_dir: String,
    tip_last: Option<Instant>,
    pub sizes: HashMap<String, copy::Size>,
    /// Folders being measured: for the tip and for the details pane.
    pub sizing: RefCell<[String; 2]>,
    pub size_key: [Arc<AtomicU32>; 2],
    pub space: HashMap<String, (u64, u64)>,
    typed: (String, Option<Instant>),
    loader: Loader,
    pub tx: Tx,
    rx: Receiver<Msg>,
    watch: (u32, String),
    refresh_pending: bool,
    last_frame: Instant,
    tracking: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}
/// Run with the app borrowed. Returns None for messages Windows sends re-entrantly.
fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}
fn key(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}
fn ctrl() -> bool {
    key(VK_CONTROL)
}
fn shift() -> bool {
    key(VK_SHIFT)
}

impl Tab {
    /// Drop the items together with everything that refers to them by position.
    /// Must run whenever `loc` or `query` changes, so old items never show under a new address.
    fn wipe(&mut self) {
        self.list = Listing::default();
        self.order.clear();
        self.groups.clear();
        self.sel.clear();
        (self.nsel, self.focus, self.scroll, self.goal) = (0, usize::MAX, 0.0, 0.0);
        self.loaded.clear();
    }
}
impl App {
    pub fn tab(&self) -> &Tab {
        &self.tabs[self.cur]
    }
    fn t(&mut self) -> &mut Tab {
        &mut self.tabs[self.cur]
    }
    pub fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }
    fn timer(&self, id: usize, ms: u32) {
        unsafe { SetTimer(Some(self.hwnd), id, ms, None) };
    }
    fn stop(&self, id: usize) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), id);
        }
    }

    // ---------- navigation ----------

    fn new_tab(&mut self, loc: &str, front: bool) {
        self.next_id += 1;
        let t = Tab {
            id: self.next_id,
            loc: String::new(),
            back: vec![],
            fwd: vec![],
            seq: 0,
            list: Listing::default(),
            order: vec![],
            groups: vec![],
            sel: vec![],
            nsel: 0,
            focus: usize::MAX,
            anchor: 0,
            view: View::Details,
            by: Col::Name,
            desc: false,
            group: None,
            scroll: 0.0,
            goal: 0.0,
            query: String::new(),
            live: Default::default(),
            busy: false,
            err: None,
            want: vec![],
            loaded: String::new(),
        };
        let at = if self.tabs.is_empty() { 0 } else { self.cur + 1 };
        self.tabs.insert(at, t);
        let old = self.cur;
        self.cur = at;
        self.show(loc);
        if !front {
            self.cur = old;
            self.switched();
        }
    }
    fn close_tab(&mut self, i: usize) {
        if self.tabs.len() == 1 {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return;
        }
        self.tabs.remove(i).live.store(0, SeqCst);
        if self.cur > i || self.cur == self.tabs.len() {
            self.cur -= 1;
        }
        self.switched();
    }
    fn switched(&mut self) {
        self.edit = None;
        self.tip_hide();
        // Results that arrived while the tab was in the background are not in the view yet.
        if self.tab().order.len() != self.tab().list.items.len() {
            self.reorder(false);
        }
        self.hot = None;
        self.rewatch();
        self.set_title();
        self.redraw();
    }
    fn set_title(&self) {
        let s = format!("{} - File Explorer", self.title(&self.tab().loc));
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &shell::hs(&s));
        }
    }
    fn go(&mut self, loc: &str) {
        let loc = if loc.len() == 2 && loc.ends_with(':') { format!("{loc}\\") } else { loc.to_string() };
        if loc != self.tab().loc {
            let old = std::mem::take(&mut self.t().loc);
            self.t().back.push(old);
            self.t().fwd.clear();
        }
        self.show(&loc);
    }
    fn go_back(&mut self) {
        if let Some(l) = self.t().back.pop() {
            let old = std::mem::take(&mut self.t().loc);
            self.came_from(&old);
            self.t().fwd.push(old);
            self.show(&l);
        }
    }
    fn go_fwd(&mut self) {
        if let Some(l) = self.t().fwd.pop() {
            let old = std::mem::take(&mut self.t().loc);
            self.t().back.push(old);
            self.show(&l);
        }
    }
    fn go_up(&mut self) {
        if let Some(p) = parent(&self.tab().loc) {
            let old = self.tab().loc.clone();
            self.came_from(&old);
            self.go(&p);
        }
    }
    /// Select the folder we just left once its parent is listed.
    fn came_from(&mut self, old: &str) {
        self.t().want = vec![old.trim_end_matches('\\').rsplit('\\').next().unwrap_or("").to_string()];
    }
    fn show(&mut self, loc: &str) {
        self.edit = None;
        self.hot = None;
        self.tip_hide();
        self.forget_sizes();
        let t = &mut self.tabs[self.cur];
        t.loc = loc.into();
        t.query.clear();
        t.err = None;
        if t.loaded != loc {
            t.wipe();
        }
        // Per-folder view settings, packed into one number.
        let v = shell::reg_dword(FOLDERS, loc).unwrap_or_else(|| {
            if loc == shell::THIS_PC {
                6
            } else if loc.ends_with("\\Downloads") {
                5 | 1 << 4 | 1 << 8 | 2 << 12
            } else {
                5
            }
        });
        t.view = VIEWS[(v & 7) as usize];
        t.by = COLS[(v >> 4 & 3) as usize];
        t.desc = v >> 8 & 1 == 1;
        t.group = (v >> 12 & 7).checked_sub(1).map(|i| COLS[(i & 3) as usize]);
        self.reload();
        self.rewatch();
        self.set_title();
        self.redraw();
    }
    fn save_view(&self) {
        let t = self.tab();
        let v = VIEWS.iter().position(|&v| v == t.view).unwrap() | COLS.iter().position(|&c| c == t.by).unwrap() << 4 | (t.desc as usize) << 8 | t.group.map_or(0, |g| COLS.iter().position(|&c| c == g).unwrap() + 1) << 12;
        shell::reg_set(FOLDERS, &t.loc, v as u32);
    }
    /// Fetch what the current tab shows: its folder, or its search results.
    fn reload(&mut self) {
        self.next_id += 1;
        let (seq, hidden, tx) = (self.next_id, self.show_hidden, self.tx.clone());
        let t = &mut self.tabs[self.cur];
        t.seq = seq;
        t.busy = true;
        t.live.store(seq, SeqCst);
        if t.query.is_empty() {
            shell::load(tx, t.id, seq, t.loc.clone(), hidden, t.by, t.desc);
        } else {
            t.wipe();
            let root = if t.loc.starts_with("::") { std::env::var("USERPROFILE").unwrap_or("C:\\".into()) } else { t.loc.clone() };
            shell::search(tx, t.id, seq, root, t.query.clone(), hidden, t.live.clone());
        }
        self.redraw();
    }
    fn rewatch(&mut self) {
        let loc = self.tab().loc.clone();
        if self.watch.1 != loc {
            self.watch = (shell::watch(self.hwnd, self.watch.0, &loc), loc);
        }
    }
    fn start_search(&mut self) {
        if let Some(e) = self.edit.as_ref().filter(|e| e.kind == EditKind::Search) {
            self.set_query(String::from_utf16_lossy(&e.text).trim().to_string());
        }
    }
    fn set_query(&mut self, q: String) {
        let t = self.t();
        if q != t.query {
            t.query = q;
            t.wipe();
            self.reload();
        }
    }

    // ---------- listing ----------

    fn drain(&mut self) {
        self.tx.awake.store(false, SeqCst);
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::List { tab, seq, res } => {
                    let Some(i) = self.tabs.iter().position(|t| t.id == tab && t.seq == seq) else { continue };
                    self.listed(i, res);
                }
                Msg::Found { tab, seq, part, done } => {
                    let Some(i) = self.tabs.iter().position(|t| t.id == tab && t.seq == seq && !t.query.is_empty()) else { continue };
                    let any = !part.items.is_empty();
                    let t = &mut self.tabs[i];
                    t.list.append(part);
                    t.sel.resize(t.list.items.len(), false);
                    t.busy = !done;
                    // Re-sorting a huge result set on every batch would be wasteful.
                    if i == self.cur && (done || any && t.list.items.len() < 20_000) {
                        self.reorder(false);
                    }
                }
                Msg::Kind { id, icon, name } => {
                    self.kinds.insert(id, (icon, name));
                }
                Msg::Icon { key, icon } => {
                    self.icons.insert(key, icon);
                }
                Msg::Thumb { key, w, h, px } => self.g.put_thumb(key, w, h, &px),
                Msg::Nav(mut v) => {
                    // Keep expanded branches when the pane reloads.
                    let open: Vec<String> = self.nav.iter().filter(|n| n.open).map(|n| n.path.clone()).collect();
                    std::mem::swap(&mut self.nav, &mut v);
                    for p in open {
                        self.expand(&p);
                    }
                }
                Msg::Children { path, items } => {
                    if let Some(i) = self.nav.iter().position(|n| n.path == path && n.open) {
                        let (d, s) = (self.nav[i].depth, self.nav[i].section);
                        let end = self.nav[i + 1..].iter().position(|n| n.depth <= d).map_or(self.nav.len(), |k| i + 1 + k);
                        let kids: Vec<_> = items.into_iter().map(|n| NavItem { depth: d + 1, section: s, ..n }).collect();
                        self.nav[i].expandable = !kids.is_empty();
                        self.nav.splice(i + 1..end, kids);
                    }
                }
                Msg::Info { loc, name, icon } => {
                    self.names.insert(loc, (name, icon));
                    self.set_title();
                }
                Msg::Start(job, cut) => self.add_job(job, cut, false),
                Msg::Job => self.jobs_tick(),
                Msg::Tip { key, text } => {
                    if key == self.tip_key {
                        self.tip_text = text;
                        self.tip_show();
                    }
                }
                Msg::Size { path, size } => {
                    let here = path == self.tip_dir;
                    self.sizes.insert(path, size);
                    if here && self.tip.is_some() {
                        self.tip_show();
                    }
                }
                Msg::Crumb { loc, items } => {
                    // Clicking elsewhere in the meantime cancels the menu.
                    let at = self.regions.borrow().iter().find(|q| q.1 == Hit::Chevron(loc.clone())).map(|q| q.0);
                    if let Some(q) = at.filter(|_| self.crumb == loc) {
                        self.crumb.clear();
                        let icon = self.kinds.get(&shell::FOLDER).map_or(-1, |k| k.0);
                        let items = items.into_iter().map(|n| item(&n.name, Ico::Sys(if n.icon < 0 { icon } else { n.icon }), Cmd::Go(n.path))).collect();
                        self.popup(items, q.x, q.bottom() + 4.0, 32.0);
                    }
                }
                Msg::Space { path, space } => {
                    if let Some(s) = space {
                        self.space.insert(path, s);
                    }
                }
                Msg::Select(v) => {
                    self.t().want = v;
                    self.timer(T_REFRESH, 30);
                }
            }
        }
        self.redraw();
    }
    fn listed(&mut self, i: usize, res: std::result::Result<(Listing, Vec<u32>), String>) {
        let t = &mut self.tabs[i];
        t.busy = false;
        let same = t.loaded == t.loc;
        let keep: HashSet<Vec<u16>> = if same { (0..t.sel.len()).filter(|&k| t.sel[k]).map(|k| t.list.name(k).to_vec()).collect() } else { HashSet::new() };
        let focus = if same && t.focus < t.order.len() { Some(t.list.name(t.order[t.focus] as usize).to_vec()) } else { None };
        // An open rename box follows its file by name; positions change when the folder does.
        let editing = match &self.edit {
            Some(Edit { kind: EditKind::Rename(k), .. }) if i == self.cur && *k < t.list.items.len() => Some(t.list.name(*k).to_vec()),
            _ => None,
        };
        match res {
            Ok((l, o)) => {
                t.list = l;
                t.order = o;
                t.err = None;
            }
            Err(e) => {
                t.list = Listing::default();
                t.order.clear();
                t.err = Some(e);
            }
        }
        if let Some(n) = editing {
            t.want.clear();
            match (0..t.list.items.len()).find(|&k| same && t.list.name(k) == n) {
                Some(k) => self.edit.iter_mut().for_each(|e| e.kind = EditKind::Rename(k)),
                None => self.edit = None,
            }
        }
        t.loaded = t.loc.clone();
        t.sel = (0..t.list.items.len()).map(|k| keep.contains(t.list.name(k))).collect();
        if !same {
            t.scroll = 0.0;
            t.goal = 0.0;
            // Folders that are mostly pictures or videos open as large icons, like Explorer's templates.
            if shell::reg_dword(FOLDERS, &t.loc).is_none() && t.list.virt.is_empty() {
                let files = t.list.items.iter().filter(|e| !e.is_dir()).take(100);
                let (n, m) = files.fold((0, 0), |(n, m), e| (n + 1, m + is_media(&shell::kind_ext(e.kind)) as i32));
                if n > 2 && m * 2 > n {
                    t.view = View::L;
                }
            }
        }
        let want = std::mem::take(&mut t.want);
        let rename = want.iter().any(|w| w == "\0rename");
        if !want.is_empty() {
            let hit: Vec<usize> = (0..t.list.items.len()).filter(|&k| want.iter().any(|w| w.eq_ignore_ascii_case(&t.list.name_str(k)))).collect();
            if hit.is_empty() && same {
                t.want = want; // Not on disk yet; try again on the next refresh.
            } else {
                t.sel.fill(false);
                hit.iter().for_each(|&k| t.sel[k] = true);
            }
        }
        t.nsel = t.sel.iter().filter(|&&s| s).count();
        t.focus = usize::MAX;
        let picked = t.nsel > 0 && t.want.is_empty();
        regroup(&self.kinds, t);
        t.focus = t.order.iter().position(|&k| focus.as_deref().map_or(t.sel[k as usize], |f| f == t.list.name(k as usize))).unwrap_or(usize::MAX);
        if i == self.cur {
            if picked && (!same || rename) {
                let p = self.tab().order.iter().position(|&k| self.tab().sel[k as usize]).unwrap_or(0);
                self.t().focus = p;
                self.t().anchor = p;
                self.reveal(p, false);
                if rename {
                    self.begin_rename();
                }
            }
            self.scroll_to(self.tab().goal, true);
        }
    }
    fn reorder(&mut self, top: bool) {
        let t = &mut self.tabs[self.cur];
        t.order = shell::sort(&t.list, t.by, t.desc, &shell::type_name);
        t.sel.resize(t.list.items.len(), false);
        t.nsel = t.sel.iter().filter(|&&s| s).count();
        regroup(&self.kinds, t);
        t.focus = usize::MAX;
        if top {
            t.scroll = 0.0;
            t.goal = 0.0;
        }
        self.redraw();
    }

    // ---------- selection and scrolling ----------

    pub fn picked(&self) -> Vec<String> {
        let t = self.tab();
        t.order.iter().map(|&i| i as usize).filter(|&i| t.sel[i]).map(|i| t.list.path(i)).collect()
    }
    fn select(&mut self, pos: usize, mode: u8) {
        // 0 = only this, 1 = toggle, 2 = range from the anchor
        let t = self.t();
        let Some(&i) = t.order.get(pos) else { return };
        match mode {
            1 => {
                t.sel[i as usize] ^= true;
                t.anchor = pos;
            }
            2 => {
                t.sel.fill(false);
                let a = t.anchor.min(t.order.len() - 1);
                for k in a.min(pos)..=a.max(pos) {
                    let k = t.order[k] as usize;
                    t.sel[k] = true;
                }
            }
            _ => {
                t.sel.fill(false);
                t.sel[i as usize] = true;
                t.anchor = pos;
            }
        }
        t.focus = pos;
        t.nsel = t.sel.iter().filter(|&&s| s).count();
        self.redraw();
    }
    fn select_all(&mut self, f: impl Fn(bool) -> bool) {
        let t = self.t();
        t.sel.iter_mut().for_each(|s| *s = f(*s));
        t.nsel = t.sel.iter().filter(|&&s| s).count();
        self.redraw();
    }
    fn scroll_to(&mut self, y: f32, now: bool) {
        let max = self.lay().max_scroll();
        let t = self.t();
        t.goal = y.clamp(0.0, max);
        if now {
            t.scroll = t.goal;
        }
        self.last_frame = Instant::now();
        self.redraw();
    }
    fn reveal(&mut self, pos: usize, smooth: bool) {
        let l = self.lay();
        let q = l.rect(pos, 0.0);
        let g = self.tab().goal;
        let (a, b, page) = if l.horiz { (q.x - l.vp.x, q.right() - l.vp.x, l.vp.w) } else { (q.y - l.vp.y, q.bottom() - l.vp.y, l.vp.h) };
        let to = if a - 4.0 < g { a - 6.4 } else if b + 4.0 > g + page { b + 6.4 - page } else { g };
        self.scroll_to(to, !smooth);
    }

    // ---------- commands ----------

    fn dir(&self) -> Option<String> {
        let l = &self.tab().loc;
        (!l.starts_with("::") && self.tab().err.is_none()).then(|| l.clone())
    }
    fn open_item(&mut self, i: usize, new_tab: bool) {
        let t = self.tab();
        let p = t.list.path(i);
        let e = t.list.items[i];
        if e.is_dir() || shell::kind_ext(e.kind) == "zip" && t.list.virt.is_empty() {
            if new_tab { self.new_tab(&p, false) } else { self.go(&p) }
        } else {
            let dir = p.rsplit_once('\\').map_or(String::new(), |d| d.0.into());
            shell::open(self.hwnd.0 as isize, p, None, String::new(), dir);
        }
    }
    fn begin_rename(&mut self) {
        let t = self.tab();
        if t.nsel != 1 || !t.list.virt.is_empty() {
            return;
        }
        let i = t.sel.iter().position(|&s| s).unwrap();
        let text = t.list.name(i).to_vec();
        let end = if t.list.items[i].is_dir() { text.len() } else { text.iter().rposition(|&c| c == b'.' as u16).filter(|&d| d > 0).unwrap_or(text.len()) };
        let pos = t.order.iter().position(|&k| k as usize == i).unwrap_or(0);
        self.reveal(pos, false);
        self.start_edit(EditKind::Rename(i), text, end);
    }
    fn start_edit(&mut self, kind: EditKind, text: Vec<u16>, caret: usize) {
        self.edit = Some(Edit { kind, caret, text, anchor: 0, scroll: Cell::new(0.0), rect: Cell::new(R::default()), blink: true });
        self.timer(T_CARET, 530);
        self.redraw();
    }
    fn edit_address(&mut self) {
        let l = self.tab().loc.clone();
        let s: Vec<u16> = if l.starts_with("::") { self.title(&l) } else { l }.encode_utf16().collect();
        let n = s.len();
        self.start_edit(EditKind::Address, s, n);
    }
    fn edit_search(&mut self) {
        let s: Vec<u16> = self.tab().query.encode_utf16().collect();
        let n = s.len();
        self.start_edit(EditKind::Search, s, n);
    }
    fn commit_edit(&mut self, ok: bool) {
        let Some(e) = self.edit.take() else { return };
        self.stop(T_CARET);
        self.redraw();
        let s = String::from_utf16_lossy(&e.text).trim().to_string();
        match e.kind {
            EditKind::Rename(i) if ok && i < self.tab().list.items.len() => {
                let (path, old) = (self.tab().list.path(i), self.tab().list.name_str(i));
                if !s.is_empty() && s != old {
                    let dir = path.rsplit_once('\\').map_or("", |p| p.0);
                    self.undo.push(Undo::Rename(shell::join(dir, &s), old));
                    shell::run(self.tx.clone(), Op::Rename { path, to: s });
                }
            }
            EditKind::Address if ok && !s.is_empty() => self.go_typed(&s),
            EditKind::Search if !ok => self.set_query(String::new()),
            _ => {}
        }
    }
    fn go_typed(&mut self, s: &str) {
        let s = expand_env(s.trim_matches('"'));
        let p = std::path::Path::new(&s);
        let full = clean(&s, self.dir().as_deref().unwrap_or("C:\\"));
        if s.eq_ignore_ascii_case("home") {
            self.go(shell::HOME);
        } else if s.eq_ignore_ascii_case("this pc") {
            self.go(shell::THIS_PC);
        } else if s.starts_with("::") || std::path::Path::new(&full).is_dir() {
            self.go(&full);
        } else {
            // Files, programs, URLs and shell: links go through the shell, run from this folder.
            let (f, a) = if p.exists() { (s.as_str(), "") } else { s.split_once(' ').unwrap_or((&s, "")) };
            let dir = self.dir().unwrap_or_default();
            shell::open(self.hwnd.0 as isize, f.into(), None, a.into(), dir);
        }
    }
    fn exec(&mut self, c: Cmd) {
        let paths = self.picked();
        let dir = self.dir();
        let here = self.tab().loc.clone();
        let first = self.tab().sel.iter().position(|&s| s);
        match c {
            Cmd::None => {}
            Cmd::Back => self.go_back(),
            Cmd::Forward => self.go_fwd(),
            Cmd::Up => self.go_up(),
            Cmd::Refresh => {
                self.forget_sizes();
                self.g.forget_thumbs();
                self.icons.clear();
                shell::load_nav(self.tx.clone());
                self.reload();
            }
            Cmd::MenuNew | Cmd::MenuSort | Cmd::MenuView | Cmd::MenuMore => {
                let at = self.regions.borrow().iter().find(|q| q.1 == Hit::Cmd(c.clone())).map(|q| q.0);
                let items = self.bar_menu(&c);
                if let Some(q) = at {
                    self.popup(items, q.x + 4.0, q.bottom() + 2.0, 40.0);
                }
            }
            Cmd::NewFolder => {
                if let Some(dir) = dir {
                    shell::run(self.tx.clone(), Op::NewFolder { dir });
                }
            }
            Cmd::NewFile(ext) => {
                if let Some(dir) = dir {
                    shell::run(self.tx.clone(), Op::NewFile { dir, ext: ext.into() });
                }
            }
            Cmd::Cut | Cmd::Copy if !paths.is_empty() => {
                let cut = c == Cmd::Cut;
                if shell::copy(&paths, cut).is_ok() {
                    self.cut = if cut { paths.into_iter().collect() } else { HashSet::new() };
                }
            }
            Cmd::Paste => {
                if let Some(to) = dir {
                    shell::run(self.tx.clone(), Op::Paste { to });
                }
            }
            Cmd::Rename => self.begin_rename(),
            Cmd::Delete if !paths.is_empty() => shell::run(self.tx.clone(), Op::Delete { paths, permanent: shift() }),
            Cmd::Open => {
                if let Some(i) = first {
                    self.open_item(i, false);
                }
            }
            Cmd::OpenTab => {
                for p in paths {
                    self.new_tab(&p, false);
                }
            }
            Cmd::OpenWindow => {
                new_window(paths.first().unwrap_or(&here));
            }
            Cmd::OpenWith => {
                if let Some(p) = paths.first() {
                    shell::open(self.hwnd.0 as isize, p.clone(), Some("openas"), String::new(), String::new());
                }
            }
            Cmd::Terminal => {
                if let Some(d) = paths.first().cloned().or(dir) {
                    shell::open(self.hwnd.0 as isize, "wt.exe".into(), None, format!("-d \"{}\"", d.trim_end_matches('\\').to_string() + if d.ends_with(":\\") { "\\." } else { "" }), d);
                }
            }
            Cmd::CopyPath => {
                let v = if paths.is_empty() { vec![here] } else { paths };
                shell::set_text(&v.iter().map(|p| format!("\"{p}\"")).collect::<Vec<_>>().join("\r\n"));
            }
            Cmd::Share => self.modal = Some(Modal::Verb(here, paths, "Windows.ModernShare")),
            Cmd::Props => self.modal = Some(Modal::Verb(here, paths, "properties")),
            Cmd::Pin => {
                let v = if paths.is_empty() { vec![here.clone()] } else { paths };
                self.modal = Some(Modal::Verb(here, v, "pintohome"));
            }
            Cmd::Classic => self.modal = Some(Modal::Classic(here, paths)),
            Cmd::Undo => {
                match self.undo.pop() {
                    Some(Undo::Rename(path, to)) => shell::run(self.tx.clone(), Op::Rename { path, to }),
                    Some(Undo::New(paths)) => shell::run(self.tx.clone(), Op::Delete { paths, permanent: false }),
                    Some(Undo::Moved(v)) => self.add_job(copy::undo_move(self.tx.clone(), v), 0, true),
                    None => {}
                }
            }
            Cmd::SelectAll => self.select_all(|_| true),
            Cmd::SelectNone => self.select_all(|_| false),
            Cmd::Invert => self.select_all(|s| !s),
            Cmd::Sort(by) => {
                let t = self.t();
                (t.by, t.desc) = (by, false);
                self.save_view();
                self.reorder(false);
            }
            Cmd::Order(desc) => {
                self.t().desc = desc;
                self.save_view();
                self.reorder(false);
            }
            Cmd::Group(g) => {
                self.t().group = g;
                self.save_view();
                self.reorder(true);
            }
            Cmd::View(v) => {
                self.t().view = v;
                self.save_view();
                match self.tab().focus {
                    usize::MAX => self.scroll_to(0.0, true),
                    p => self.reveal(p, false),
                }
            }
            Cmd::DetailsPane => self.flag(|a| &mut a.details_on, "DetailsPane"),
            Cmd::NavPane => self.flag(|a| &mut a.nav_on, "NavPane"),
            Cmd::Compact => self.flag(|a| &mut a.compact, "Compact"),
            Cmd::ShowExt => self.flag(|a| &mut a.show_ext, "ShowExt"),
            Cmd::ShowHidden => {
                self.flag(|a| &mut a.show_hidden, "ShowHidden");
                self.reload();
            }
            Cmd::Options => shell::open(self.hwnd.0 as isize, "control.exe".into(), None, "folders".into(), String::new()),
            Cmd::Go(l) => self.go(&l),
            Cmd::GoTab(l) => self.new_tab(&l, false),
            Cmd::GoWindow(l) => new_window(&l),
            Cmd::Window(h) => self.caption(*h),
            Cmd::PropsOf(l) => self.modal = Some(Modal::Verb(here, vec![l], "properties")),
            _ => {}
        }
        self.redraw();
    }
    fn flag(&mut self, f: impl Fn(&mut App) -> &mut bool, name: &str) {
        let v = f(self);
        *v ^= true;
        let v = *v as u32;
        shell::reg_set(SETTINGS, name, v);
        let g = self.tab().goal;
        self.scroll_to(g, true);
    }
    fn expand(&mut self, path: &str) {
        if let Some(n) = self.nav.iter_mut().find(|n| n.path == path && n.expandable && n.section != 1) {
            n.open = true;
            shell::load_children(self.tx.clone(), path.into(), self.show_hidden);
        }
    }
    fn toggle_nav(&mut self, i: usize) {
        if self.nav[i].open {
            let d = self.nav[i].depth;
            let end = self.nav[i + 1..].iter().position(|n| n.depth <= d).map_or(self.nav.len(), |k| i + 1 + k);
            self.nav.drain(i + 1..end);
            self.nav[i].open = false;
        } else {
            let p = self.nav[i].path.clone();
            self.expand(&p);
        }
        self.redraw();
    }

    // ---------- copying and moving ----------

    fn transfer(&mut self, paths: Vec<String>, to: &str, mv: bool) {
        self.add_job(copy::start(self.tx.clone(), paths, to, mv), 0, false);
    }
    fn add_job(&mut self, job: Arc<Job>, cut: u32, undoing: bool) {
        let st = job.status();
        self.jobs.push(JobView { job, st, cut, undoing, show: 0.0, part: 0.0, pace: 0.0, rate: 0.0, hist: [0.0; GRAPH], last: (Instant::now(), 0.0, 0.0), over: None, undo_at: 0 });
        self.timer(T_JOBS, 30);
        self.jobs_tick();
    }
    fn jobs_tick(&mut self) {
        let now = Instant::now();
        let mut jobs = std::mem::take(&mut self.jobs);
        let mut k = 0;
        jobs.retain_mut(|v| {
            let hovered = matches!(self.hover, Hit::Job(i, _) if i == k);
            k += 1;
            v.st = v.job.status();
            let n = |a: &std::sync::atomic::AtomicU64| a.load(SeqCst) as f64;
            let (bytes, total) = (n(&v.job.bytes), n(&v.job.total));
            // Every file also costs time of its own, about as much as 64 KB of data.
            let (done, all) = (bytes + n(&v.job.files) * 65536.0, total + n(&v.job.count) * 65536.0);
            v.part = if all > 0.0 { (done / all).min(1.0) as f32 } else { 0.0 };
            let dt = (now - v.last.0).as_secs_f64();
            if dt >= 0.1 {
                let (rate, pace) = (((bytes - v.last.1) / dt).max(0.0) as f32, ((v.part - v.last.2) / dt as f32).max(0.0));
                let mix = |old: f32, new: f32, k: f32| if old == 0.0 { new } else { old + (new - old) * k };
                (v.rate, v.pace) = (mix(v.rate, rate, 0.35), mix(v.pace, pace, 0.2));
                let col = |p: f32| ((p * GRAPH as f32) as usize).min(GRAPH - 1);
                let (a, b) = (col(v.last.2), col(v.part));
                v.hist[a.min(b)..=b].fill(v.rate);
                v.last = (now, bytes, v.part);
            }
            let ask = v.st.phase == Phase::Ask;
            let want = v.job.began.elapsed().as_millis() > 400 && v.over.is_none() || ask || v.st.failed > 0 || v.show > 0.0;
            if want {
                v.show = (v.show + 0.2).min(1.0);
            }
            if v.st.phase == Phase::Done && v.over.is_none() {
                v.over = Some(now);
                self.job_done(v);
            }
            match v.over {
                Some(_) if v.st.failed > 0 => true,
                Some(_) if v.show == 0.0 || v.job.cancelled() => false,
                Some(t) => hovered || t.elapsed().as_secs() < 5,
                None => true,
            }
        });
        jobs.append(&mut self.jobs);
        self.jobs = jobs;
        self.taskbar();
        if self.jobs.iter().any(|v| v.show > 0.0) {
            self.redraw();
        }
        if self.jobs.is_empty() {
            self.stop(T_JOBS);
            self.redraw();
        }
        if self.closing > 0 {
            let stuck = self.jobs.iter().any(|v| v.st.phase == Phase::Ask || v.st.failed > 0 && !v.job.cancelled());
            unsafe {
                if stuck && self.closing == 1 {
                    // There is something to answer or to read, so come back.
                    self.closing = 0;
                    let _ = ShowWindow(self.hwnd, SW_SHOW);
                } else if self.jobs.iter().all(|v| v.over.is_some()) {
                    let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
    fn job_done(&mut self, v: &mut JobView) {
        let made = v.job.undo();
        let loc = self.tab().loc.trim_end_matches('\\').to_lowercase();
        let new: Vec<String> = made.iter().filter_map(|m| m.1.rsplit_once('\\')).filter(|p| p.0.to_lowercase() == loc).map(|p| p.1.into()).collect();
        if !new.is_empty() && self.tab().query.is_empty() {
            self.t().want = new;
            self.timer(T_REFRESH, 30);
        }
        if !made.is_empty() && !v.undoing {
            self.undo.push(if v.job.mv { Undo::Moved(made) } else { Undo::New(made.into_iter().map(|m| m.1).collect()) });
            v.undo_at = self.undo.len();
        }
        unsafe {
            if v.cut != 0 && v.st.failed == 0 && !v.job.cancelled() && GetClipboardSequenceNumber() == v.cut {
                let _ = OleSetClipboard(None);
                self.cut.clear();
            }
        }
    }
    fn job_act(&mut self, k: usize, act: Act) {
        let Some(v) = self.jobs.get(k) else { return };
        let job = v.job.clone();
        match act {
            Act::Body => return,
            Act::Pause => job.set_pause(!job.paused()),
            Act::Cancel => job.cancel(),
            Act::Say(how) => job.answer(how),
            Act::Retry => {
                shell::run(self.tx.clone(), Op::Windows { items: job.failures(), mv: job.mv });
                self.jobs.remove(k);
            }
            Act::Undo => {
                let last = v.undo_at == self.undo.len();
                self.jobs.remove(k);
                if last {
                    self.exec(Cmd::Undo);
                }
            }
            Act::Close => drop(self.jobs.remove(k)),
        }
        self.jobs_tick();
    }
    /// Progress on the taskbar button.
    fn taskbar(&mut self) {
        let live: Vec<&JobView> = self.jobs.iter().filter(|v| v.show > 0.0 && v.over.is_none()).collect();
        if live.is_empty() && self.bar.is_none() {
            return;
        }
        let part = live.iter().map(|v| v.part).sum::<f32>() / live.len().max(1) as f32;
        let state = if live.is_empty() {
            TBPF_NOPROGRESS
        } else if live.iter().any(|v| v.st.phase == Phase::Ask) {
            TBPF_ERROR
        } else if live.iter().all(|v| v.job.paused()) {
            TBPF_PAUSED
        } else {
            TBPF_NORMAL
        };
        let done = live.is_empty();
        unsafe {
            if self.bar.is_none() {
                self.bar = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok();
            }
            if let Some(b) = &self.bar {
                let _ = b.SetProgressState(self.hwnd, state);
                if !done {
                    let _ = b.SetProgressValue(self.hwnd, (part * 1000.0) as u64, 1000);
                }
            }
        }
        if done {
            self.bar = None;
        }
    }
    /// False when files are still being copied and the user has to decide first.
    fn may_close(&mut self) -> bool {
        let busy = self.jobs.iter().any(|v| v.st.phase != Phase::Done);
        if busy && self.closing == 0 {
            self.modal = Some(Modal::Quit);
        }
        !busy
    }

    // ---------- hover text ----------

    fn tip_hide(&mut self) {
        self.stop(T_TIP);
        self.tip_key += 1;
        if !std::mem::take(&mut self.tip_dir).is_empty() {
            self.stop_sizing(0);
        }
        if let Some(t) = self.tip.take() {
            self.tip_last = Some(Instant::now());
            unsafe {
                let _ = DestroyWindow(t.hwnd);
            }
        }
    }
    /// The pointer is over something else now. Moving from one tip to the next is quick.
    fn tip_soon(&mut self) {
        self.tip_hide();
        let quick = self.tip_last.is_some_and(|t| t.elapsed().as_millis() < 400);
        self.timer(T_TIP, if quick { 120 } else { 500 });
    }
    fn tip_due(&mut self) {
        self.stop(T_TIP);
        if self.drag != Drag::None || self.down != Hit::None || !self.menus.is_empty() || matches!(&self.edit, Some(e) if matches!(e.kind, EditKind::Rename(_))) {
            return;
        }
        if self.hover != Hit::Files {
            self.tip_text = self.hint(&self.hover).unwrap_or_default();
            return self.tip_show();
        }
        let t = self.tab();
        let Some(&i) = self.hot.and_then(|p| t.order.get(p)) else { return };
        let i = i as usize;
        let path = t.list.path(i);
        let dir = t.list.items[i].is_dir() && path.len() > 3 && !path.starts_with("::");
        shell::tip(self.tx.clone(), self.tip_key, path.clone(), self.cut_name(t, i), dir);
        if dir {
            self.want_size(0, &path);
            self.tip_dir = path;
        }
    }
    fn tip_show(&mut self) {
        let mut text = self.tip_text.clone();
        if let Some(s) = self.sizes.get(&self.tip_dir) {
            text += &format!("\nSize: {}\nContains: {}", size_text(s), contents_text(s));
        }
        if text.is_empty() {
            return;
        }
        let (tw, th) = self.g.measure(&text, F::L12W, 380.0);
        let (w, h) = (tw.ceil() + 18.0, th.ceil() + 13.0);
        let (pw, ph) = ((w * self.scale).ceil() as i32, (h * self.scale).ceil() as i32);
        unsafe {
            if let Some(t) = &self.tip {
                let _ = SetWindowPos(t.hwnd, None, 0, 0, pw, ph, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            } else {
                let mut at = POINT::default();
                let _ = GetCursorPos(&mut at);
                let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut mi);
                let below = at.y + (20.0 * self.scale) as i32;
                let y = if below + ph > mi.rcMonitor.bottom { at.y - ph - 6 } else { below };
                let x = at.x.min(mi.rcMonitor.right - pw);
                let Ok(hwnd) = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT, w!("ExplorerRsMenu"), w!("tip"), WS_POPUP, x, y, pw, ph, Some(self.hwnd), None, None, None) else { return };
                attr(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL.0);
                attr(hwnd, DWMWA_BORDER_COLOR, self.pal.menu_edge_ref as i32);
                let Ok(surf) = self.g.surface(hwnd, pw as u32, ph as u32) else {
                    let _ = DestroyWindow(hwnd);
                    return;
                };
                self.tip = Some(Tip { hwnd, surf });
            }
            let Some(mut t) = self.tip.take() else { return };
            if self.g.begin(&mut t.surf, pw as u32, ph as u32, self.scale).is_ok() {
                self.draw_tip(&text, w, h);
                let _ = self.g.end(&t.surf);
            }
            let _ = ShowWindow(t.hwnd, SW_SHOWNOACTIVATE);
            self.tip = Some(t);
        }
    }
    fn forget_sizes(&mut self) {
        self.stop_sizing(0);
        self.stop_sizing(1);
        self.sizes.clear();
        self.asked.borrow_mut().retain(|a| !a.starts_with("space:"));
    }

    // ---------- menus ----------

    fn popup(&mut self, items: Vec<Item>, x: f32, y: f32, row: f32) {
        self.close_menus(0);
        let mut p = POINT { x: (x * self.scale) as i32, y: (y * self.scale) as i32 };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut p);
        }
        self.open_menu(items, p, row, 0);
    }
    /// `flip` is the parent width in pixels, used when a submenu has to open to the left.
    fn open_menu(&mut self, items: Vec<Item>, at: POINT, row: f32, flip: i32) {
        if items.is_empty() {
            return;
        }
        let (w, full) = self.menu_size(&items, row);
        unsafe {
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut mi);
            let wa = mi.rcWork;
            let pw = (w * self.scale).ceil() as i32;
            let ph = ((full * self.scale).ceil() as i32).min(wa.bottom - wa.top - 16);
            let mut x = at.x;
            if x + pw > wa.right {
                x = if flip > 0 { x - flip - pw + 8 } else { wa.right - pw };
            }
            let y = if at.y + ph > wa.bottom { if flip == 0 && at.y - ph >= wa.top { at.y - ph } else { wa.bottom - ph - 4 } } else { at.y };
            let Ok(hwnd) = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("ExplorerRsMenu"),
                w!(""),
                WS_POPUP,
                x.max(wa.left),
                y.max(wa.top),
                pw,
                ph,
                Some(self.hwnd),
                None,
                None,
                None,
            ) else {
                return;
            };
            attr(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
            attr(hwnd, DWMWA_BORDER_COLOR, self.pal.menu_edge_ref as i32);
            let Ok(surf) = self.g.surface(hwnd, pw as u32, ph as u32) else {
                let _ = DestroyWindow(hwnd);
                return;
            };
            self.menus.push(Menu { hwnd, surf, items, hot: None, open: None, row, w, h: ph as f32 / self.scale, scroll: 0.0 });
            self.paint_menu(self.menus.len() - 1);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
    fn close_menus(&mut self, keep: usize) {
        while self.menus.len() > keep {
            let m = self.menus.pop().unwrap();
            unsafe {
                let _ = DestroyWindow(m.hwnd);
            }
        }
        if let Some(m) = self.menus.last_mut() {
            m.open = None;
        }
        self.stop(T_SUBMENU);
    }
    fn paint_menu(&mut self, i: usize) {
        let mut m = self.menus.remove(i);
        let (w, h) = ((m.w * self.scale).ceil() as u32, (m.h * self.scale).round() as u32);
        if self.g.begin(&mut m.surf, w, h, self.scale).is_ok() {
            self.draw_menu(&m);
            let _ = self.g.end(&m.surf);
        }
        self.menus.insert(i, m);
    }
    fn menu_move(&mut self, i: usize, x: f32, y: f32) {
        let hot = self.menu_hit(&self.menus[i], x, y);
        if self.menus[i].hot != hot {
            self.menus[i].hot = hot;
            self.paint_menu(i);
            self.timer(T_SUBMENU, 220);
        }
    }
    /// Open the submenu under the pointer (or close a stale one).
    fn submenu(&mut self) {
        self.stop(T_SUBMENU);
        let Some(i) = self.menus.iter().rposition(|m| m.hot.is_some()) else { return };
        let k = self.menus[i].hot.unwrap().0;
        if self.menus[i].open == Some(k) {
            return;
        }
        self.close_menus(i + 1);
        let m = &self.menus[i];
        let sub = m.items[k].sub.clone();
        if sub.is_empty() || !m.items[k].on {
            return;
        }
        let y = self.menu_y(m, k) - 4.0;
        let mut q = RECT::default();
        unsafe {
            let _ = GetWindowRect(m.hwnd, &mut q);
        }
        let row = m.row;
        self.menus[i].open = Some(k);
        self.open_menu(sub, POINT { x: q.right - 4, y: q.top + (y * self.scale) as i32 }, row, q.right - q.left);
    }
    fn menu_click(&mut self, i: usize) {
        let Some((k, s)) = self.menus[i].hot else { return };
        let it = &self.menus[i].items[k];
        let (cmd, on) = if it.strip.is_empty() { (it.cmd.clone(), it.on) } else { (it.strip[s].2.clone(), it.strip[s].3) };
        if !on || it.sep {
            return;
        }
        if !it.sub.is_empty() {
            self.submenu();
            return;
        }
        self.close_menus(0);
        self.exec(cmd);
    }
    fn menu_key(&mut self, vk: VIRTUAL_KEY) {
        let i = self.menus.len() - 1;
        let m = &self.menus[i];
        let n = m.items.len();
        let ok = |k: usize| !m.items[k].sep && m.items[k].on;
        match vk {
            VK_ESCAPE => self.close_menus(i),
            VK_LEFT if i > 0 => self.close_menus(i),
            VK_DOWN | VK_UP => {
                let step = if vk == VK_DOWN { 1 } else { n - 1 };
                let mut k = m.hot.map_or(if vk == VK_DOWN { n - 1 } else { 0 }, |h| h.0);
                for _ in 0..n {
                    k = (k + step) % n;
                    if ok(k) {
                        break;
                    }
                }
                self.menus[i].hot = Some((k, 0));
                self.paint_menu(i);
            }
            VK_RIGHT => match m.hot {
                Some((k, s)) if !m.items[k].strip.is_empty() => {
                    let s = (s + 1) % m.items[k].strip.len();
                    self.menus[i].hot = Some((k, s));
                    self.paint_menu(i);
                }
                Some(_) => {
                    self.submenu();
                    if self.menus.len() > i + 1 {
                        self.menu_key(VK_DOWN);
                    }
                }
                None => {}
            },
            VK_RETURN | VK_SPACE => self.menu_click(i),
            _ => {}
        }
    }
    fn context(&mut self, x: f32, y: f32) {
        self.can_paste = shell::can_paste();
        let items = self.context_items();
        self.popup(items, x, y, 32.0);
    }

    // ---------- mouse ----------

    fn hit(&self, x: f32, y: f32) -> Hit {
        self.regions.borrow().iter().rev().find(|q| q.0.has(x, y)).map_or(Hit::None, |q| q.1.clone())
    }
    fn mouse_move(&mut self, x: f32, y: f32) {
        self.mouse = (x, y);
        let (px, py) = self.press;
        match self.drag {
            Drag::Item if (x - px).abs() > 4.0 || (y - py).abs() > 4.0 => {
                self.drag = Drag::None;
                self.deferred = None;
                self.down = Hit::None;
                self.modal = Some(Modal::Drag(self.picked()));
            }
            Drag::Marquee(ox, oy) => {
                let l = self.lay();
                // Auto-scroll at the edges.
                if y < l.vp.y || y > l.vp.bottom() {
                    let d = if y < l.vp.y { y - l.vp.y } else { y - l.vp.bottom() };
                    let g = self.tab().goal + d;
                    self.scroll_to(g, true);
                }
                let s = self.tab().scroll;
                let (sx, sy) = if l.horiz { (s, 0.0) } else { (0.0, s) };
                let (cx, cy) = (x + sx, y + sy);
                let q = r(ox.min(cx), oy.min(cy), (ox - cx).abs(), (oy - cy).abs());
                let base = std::mem::take(&mut self.marquee_base);
                let t = &mut self.tabs[self.cur];
                for (p, &i) in t.order.iter().enumerate() {
                    let b = base.get(i as usize).copied().unwrap_or(false);
                    t.sel[i as usize] = b ^ l.rect(p, 0.0).hits(&q);
                }
                t.nsel = t.sel.iter().filter(|&&s| s).count();
                self.marquee_base = base;
                self.marquee = Some(r(q.x - sx, q.y - sy, q.w, q.h));
                self.redraw();
            }
            Drag::NavSplit => {
                self.nav_w = x.clamp(48.0, self.w - 240.0);
                self.redraw();
            }
            Drag::Column(i, x0, w0) => {
                self.cols[i] = (w0 + x - x0).max(40.0);
                self.redraw();
            }
            Drag::ListBar(at, from) => {
                let l = self.lay();
                let (len, pos) = if l.horiz { (l.vp.w, x) } else { (l.vp.h, y) };
                let k = (l.total / len).max(1.0);
                self.scroll_to(from + (pos - at) * k, true);
            }
            Drag::NavBar(at, from) => {
                let (page, total) = self.nav_extent();
                self.nav_scroll = (from + (y - at) * total / page).clamp(0.0, (total - page).max(0.0));
                self.redraw();
            }
            Drag::Text => {
                if let Some(e) = &self.edit {
                    let f = edit_font(e.kind);
                    let i = self.g.char_at(&e.text, f, x - e.rect.get().x + e.scroll.get());
                    self.edit.as_mut().unwrap().caret = i;
                    self.redraw();
                }
            }
            _ => {
                let h = self.hit(x, y);
                let hot = if h == Hit::Files { self.lay().at(x, y, self.tab().scroll) } else { None };
                if h != self.hover || hot != self.hot {
                    self.hover = h;
                    self.hot = hot;
                    self.tip_soon();
                    self.redraw();
                }
            }
        }
    }
    fn left_down(&mut self, x: f32, y: f32, double: bool) {
        self.tip_hide();
        self.crumb.clear();
        if !self.menus.is_empty() {
            self.close_menus(0);
            return;
        }
        let h = self.hit(x, y);
        self.press = (x, y);
        self.down = h.clone();
        if let Some(e) = &self.edit {
            if e.rect.get().has(x, y) {
                let i = self.g.char_at(&e.text, edit_font(e.kind), x - e.rect.get().x + e.scroll.get());
                let e = self.edit.as_mut().unwrap();
                e.caret = i;
                if double {
                    let word = |c: &u16| char::from_u32(*c as u32).is_some_and(|c| c.is_alphanumeric());
                    e.anchor = e.text[..i].iter().rposition(|c| !word(c)).map_or(0, |k| k + 1);
                    e.caret = e.text[i..].iter().position(|c| !word(c)).map_or(e.text.len(), |k| i + k);
                } else if !shift() {
                    e.anchor = i;
                }
                self.drag = Drag::Text;
                self.redraw();
                return;
            }
            let keep = e.kind == EditKind::Search && matches!(h, Hit::Files | Hit::ListBar);
            let rename = matches!(e.kind, EditKind::Rename(_));
            if !keep {
                self.commit_edit(rename);
            } else {
                self.edit = None;
            }
        }
        match h {
            Hit::Files => {
                match self.lay().at(x, y, self.tab().scroll) {
                    Some(p) => {
                        let i = self.tab().order[p] as usize;
                        if double {
                            self.drag = Drag::None;
                            self.select(p, 0);
                            self.open_item(i, false);
                            return;
                        }
                        if shift() {
                            self.select(p, 2);
                        } else if ctrl() {
                            self.select(p, 1);
                        } else if self.tab().sel[i] {
                            self.deferred = Some(p);
                        } else {
                            self.select(p, 0);
                        }
                        self.drag = Drag::Item;
                    }
                    None => {
                        if !ctrl() && !shift() {
                            self.select_all(|_| false);
                        }
                        self.marquee_base = self.tab().sel.clone();
                        let s = self.tab().scroll;
                        let (sx, sy) = if self.lay().horiz { (s, 0.0) } else { (0.0, s) };
                        self.drag = Drag::Marquee(x + sx, y + sy);
                    }
                }
            }
            Hit::NavSplit => self.drag = Drag::NavSplit,
            Hit::HeaderSplit(i) => {
                if double {
                    self.fit_column(i);
                } else {
                    self.drag = Drag::Column(i, x, self.cols[i]);
                }
            }
            Hit::ListBar => {
                let l = self.lay();
                let s = self.tab().scroll;
                let (len, pos) = if l.horiz { (l.vp.w, x - l.vp.x) } else { (l.vp.h, y - l.vp.y) };
                let (a, n) = (s / l.total * len, len / l.total * len);
                if pos >= a && pos < a + n {
                    self.drag = Drag::ListBar(if l.horiz { x } else { y }, s);
                } else {
                    self.scroll_to(s + if pos < a { -len } else { len }, false);
                }
            }
            Hit::NavBar => self.drag = Drag::NavBar(y, self.nav_scroll),
            Hit::Address => self.edit_address(),
            Hit::Search => self.edit_search(),
            Hit::Tab(i) => {
                if i != self.cur {
                    self.cur = i;
                    self.switched();
                }
            }
            Hit::NavArrow(i) => self.toggle_nav(i),
            Hit::Nav(i) if double => self.toggle_nav(i),
            _ => {}
        }
        self.redraw();
    }
    fn left_up(&mut self, x: f32, y: f32) {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        let down = std::mem::replace(&mut self.down, Hit::None);
        self.marquee = None;
        if drag == Drag::NavSplit {
            shell::reg_set(SETTINGS, "NavWidth", self.nav_w as u32);
        }
        if let Some(p) = self.deferred.take() {
            self.select(p, 0);
        }
        self.redraw();
        if down == Hit::None || down != self.hit(x, y) {
            return;
        }
        match down {
            Hit::TabClose(i) => self.close_tab(i),
            Hit::NewTab => self.new_tab(shell::HOME, true),
            Hit::Crumb(l) => self.go(&l),
            Hit::Chevron(l) => {
                shell::load_crumb(self.tx.clone(), l.clone(), self.show_hidden);
                self.crumb = l;
            }
            Hit::SearchGo => self.edit_search(),
            Hit::Cmd(c) => {
                if c == Cmd::MenuNew || c == Cmd::MenuMore {
                    self.can_paste = shell::can_paste();
                }
                self.exec(c);
            }
            Hit::Nav(i) => {
                let p = self.nav[i].path.clone();
                self.go(&p);
            }
            Hit::Header(i) => {
                let t = self.t();
                t.desc = t.by == COLS[i] && !t.desc;
                t.by = COLS[i];
                self.save_view();
                self.reorder(false);
            }
            Hit::Fav(f) => self.favs = f,
            Hit::Job(k, act) => self.job_act(k, act),
            Hit::Min | Hit::Max | Hit::Close => self.caption(down),
            _ => {}
        }
    }
    fn caption(&self, h: Hit) {
        let c = match h {
            Hit::Min => SC_MINIMIZE,
            Hit::Max if self.maxed => SC_RESTORE,
            Hit::Max => SC_MAXIMIZE,
            _ => SC_CLOSE,
        };
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_SYSCOMMAND, WPARAM(c as usize), LPARAM(0));
        }
    }
    fn right_up(&mut self, x: f32, y: f32) {
        self.tip_hide();
        self.commit_edit(false);
        self.close_menus(0);
        match self.hit(x, y) {
            Hit::Files => {
                match self.lay().at(x, y, self.tab().scroll) {
                    Some(p) => {
                        if !self.tab().sel[self.tab().order[p] as usize] {
                            self.select(p, 0);
                        }
                    }
                    None => self.select_all(|_| false),
                }
                self.context(x, y);
            }
            Hit::Nav(i) => {
                let n = &self.nav[i];
                let items = nav_items(n);
                self.popup(items, x, y, 32.0);
            }
            _ => {}
        }
    }
    fn middle_up(&mut self, x: f32, y: f32) {
        match self.hit(x, y) {
            Hit::Tab(i) | Hit::TabClose(i) => self.close_tab(i),
            Hit::Files => {
                if let Some(p) = self.lay().at(x, y, self.tab().scroll) {
                    let i = self.tab().order[p] as usize;
                    if self.tab().list.items[i].is_dir() {
                        self.open_item(i, true);
                    }
                }
            }
            Hit::Nav(i) => {
                let p = self.nav[i].path.clone();
                self.new_tab(&p, false);
            }
            Hit::Crumb(l) => self.new_tab(&l, false),
            _ => {}
        }
    }
    fn wheel(&mut self, x: f32, y: f32, d: f32) {
        self.tip_hide();
        self.close_menus(0);
        if ctrl() {
            let i = VIEWS.iter().position(|&v| v == self.tab().view).unwrap();
            let n = if d > 0.0 { i.saturating_sub(1) } else { (i + 1).min(7) };
            if n != i {
                self.exec(Cmd::View(VIEWS[n]));
            }
            return;
        }
        let mut lines = 3u32;
        unsafe {
            let _ = SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, Some(&mut lines as *mut _ as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        }
        let nav = self.nav_on && x < self.nav_w && y > TOP;
        if nav {
            let (page, total) = self.nav_extent();
            self.nav_scroll = (self.nav_scroll - d * lines as f32 * 32.0).clamp(0.0, (total - page).max(0.0));
            self.redraw();
        } else {
            let step = if lines > 100 { self.lay().vp.h } else { lines as f32 * 29.6 };
            let g = self.tab().goal - d * step;
            self.scroll_to(g, false);
        }
    }

    // ---------- keyboard ----------

    fn key_down(&mut self, vk: VIRTUAL_KEY, alt: bool) -> bool {
        self.tip_hide();
        if !self.menus.is_empty() {
            self.menu_key(vk);
            return true;
        }
        if self.edit.is_some() && !alt && self.edit_key(vk) {
            return true;
        }
        let (c, s) = (ctrl(), shift());
        if alt {
            match vk {
                VK_LEFT => self.go_back(),
                VK_RIGHT => self.go_fwd(),
                VK_UP => self.go_up(),
                VK_RETURN => self.exec(Cmd::Props),
                VK_D => self.edit_address(),
                VK_P => self.exec(Cmd::DetailsPane),
                VK_F4 => self.caption(Hit::Close),
                VK_SPACE => {
                    let v = window_items(self.maxed);
                    self.popup(v, 8.0, 40.0, 32.0);
                }
                _ => return false,
            }
            return true;
        }
        let ch = vk.0 as u8;
        match (c, s, vk) {
            (true, true, VK_TAB) | (true, false, VK_TAB) => {
                let n = self.tabs.len();
                self.cur = (self.cur + if s { n - 1 } else { 1 }) % n;
                self.switched();
            }
            (true, true, VK_N) => self.exec(Cmd::NewFolder),
            (true, true, VK_C) => self.exec(Cmd::CopyPath),
            (true, true, _) if (b'1'..=b'8').contains(&ch) => self.exec(Cmd::View(VIEWS[(ch - b'1') as usize])),
            (true, false, _) if (b'1'..=b'9').contains(&ch) => {
                self.cur = ((ch - b'1') as usize).min(self.tabs.len() - 1);
                self.switched();
            }
            (true, false, VK_A) => self.exec(Cmd::SelectAll),
            (true, false, VK_C) => self.exec(Cmd::Copy),
            (true, false, VK_X) => self.exec(Cmd::Cut),
            (true, false, VK_V) => self.exec(Cmd::Paste),
            (true, false, VK_Z) => self.exec(Cmd::Undo),
            (true, false, VK_D) => self.exec(Cmd::Delete),
            (true, false, VK_R) => self.exec(Cmd::Refresh),
            (true, false, VK_T) => self.new_tab(shell::HOME, true),
            (true, false, VK_W) => self.close_tab(self.cur),
            (true, false, VK_N) => {
                self.select_all(|_| false);
                self.exec(Cmd::OpenWindow);
            }
            (true, false, VK_L) => self.edit_address(),
            (true, false, VK_F | VK_E) | (false, false, VK_F3) => self.edit_search(),
            (_, _, VK_F4) if !c => self.edit_address(),
            (_, _, VK_F2) => self.exec(Cmd::Rename),
            (_, _, VK_F5) => self.exec(Cmd::Refresh),
            (_, _, VK_DELETE) => self.exec(Cmd::Delete),
            (false, _, VK_BACK) => self.go_back(),
            (_, _, VK_ESCAPE) => {
                self.cut.clear();
                self.select_all(|_| false);
            }
            (_, _, VK_RETURN) => {
                if self.tab().nsel > 1 && self.picked().len() < 16 {
                    let v: Vec<usize> = (0..self.tab().sel.len()).filter(|&i| self.tab().sel[i] && !self.tab().list.items[i].is_dir()).collect();
                    v.into_iter().for_each(|i| self.open_item(i, false));
                } else if let Some(i) = self.tab().sel.iter().position(|&x| x) {
                    self.open_item(i, c);
                }
            }
            (true, _, VK_SPACE) => {
                let f = self.tab().focus;
                self.select(f, 1);
            }
            (_, true, VK_F10) => self.exec(Cmd::Classic),
            (_, _, VK_APPS) => {
                let q = if self.tab().nsel > 0 { self.lay().rect(self.tab().focus.min(self.tab().order.len() - 1), self.tab().scroll) } else { self.lay().vp };
                self.context(q.x + 40.0, q.y + q.h.min(24.0));
            }
            (_, _, VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_PRIOR | VK_NEXT) => self.arrow(vk, c, s),
            _ => return false,
        }
        true
    }
    fn arrow(&mut self, vk: VIRTUAL_KEY, c: bool, s: bool) {
        let n = self.tab().order.len();
        if n == 0 {
            return;
        }
        let l = self.lay();
        let f = self.tab().focus;
        let to = if f >= n {
            if vk == VK_END { n - 1 } else { 0 }
        } else {
            let q = l.rect(f, 0.0);
            let (dx, dy) = l.pitch(f);
            let page = (l.vp.h / dy).floor().max(1.0);
            let near = |x: f32, y: f32| l.nearest(q.x + q.w / 2.0 + x, q.y + q.h / 2.0 + y, f);
            match vk {
                VK_HOME => 0,
                VK_END => n - 1,
                VK_UP => near(0.0, -dy),
                VK_DOWN => near(0.0, dy),
                VK_LEFT if l.horiz => near(-dx, 0.0),
                VK_RIGHT if l.horiz => near(dx, 0.0),
                VK_LEFT => if l.single() { f } else { f.saturating_sub(1) },
                VK_RIGHT => if l.single() { f } else { (f + 1).min(n - 1) },
                VK_PRIOR => near(0.0, -dy * page),
                _ => near(0.0, dy * page),
            }
        };
        if c && !s {
            self.t().focus = to;
        } else {
            self.select(to, if s { 2 } else { 0 });
        }
        self.reveal(to, false);
    }
    fn char(&mut self, c: u16) {
        if self.edit.is_some() {
            if c >= 32 && c != 127 {
                self.insert(&[c]);
            }
            return;
        }
        if c < 32 || !self.menus.is_empty() || ctrl() {
            return;
        }
        // Type to select, like Explorer: letters typed quickly build up a prefix.
        let fresh = self.typed.1.is_none_or(|t| t.elapsed().as_millis() > 1000);
        if fresh {
            self.typed.0.clear();
        }
        self.typed.0.extend(char::decode_utf16([c]).flatten().flat_map(|c| c.to_lowercase()));
        self.typed.1 = Some(Instant::now());
        let t = self.tab();
        let n = t.order.len();
        let q = &self.typed.0;
        let same = q.chars().all(|c| Some(c) == q.chars().next());
        let prefix: String = if same { q.chars().take(1).collect() } else { q.clone() };
        let start = if t.focus < n { t.focus + same as usize } else { 0 };
        let hit = (0..n).map(|k| (start + k) % n).find(|&p| t.list.name_str(t.order[p] as usize).to_lowercase().starts_with(&prefix));
        if let Some(p) = hit {
            self.select(p, 0);
            self.reveal(p, false);
        }
    }
    fn insert(&mut self, s: &[u16]) {
        let Some(e) = &mut self.edit else { return };
        let (a, b) = (e.caret.min(e.anchor), e.caret.max(e.anchor));
        let bad: &[u8] = if matches!(e.kind, EditKind::Rename(_)) { b"\\/:*?\"<>|" } else { b"" };
        let s: Vec<u16> = s.iter().copied().filter(|&c| c >= 32 && !(c < 128 && bad.contains(&(c as u8)))).collect();
        e.caret = a + s.len();
        e.text.splice(a..b, s);
        e.anchor = e.caret;
        self.edited();
    }
    fn edited(&mut self) {
        if let Some(e) = &mut self.edit {
            e.blink = true;
            if e.kind == EditKind::Search {
                self.timer(T_SEARCH, 200);
            }
            self.timer(T_CARET, 530);
        }
        self.redraw();
    }
    fn edit_key(&mut self, vk: VIRTUAL_KEY) -> bool {
        let (c, s) = (ctrl(), shift());
        let e = self.edit.as_mut().unwrap();
        let n = e.text.len();
        let gap = |ch: u16| ch == 32 || ch == b'\\' as u16 || ch == b'.' as u16 || ch == b'-' as u16 || ch == b'_' as u16;
        let left = |t: &[u16], i: usize| if !c { i.saturating_sub(1) } else { let k = t[..i].iter().rposition(|&x| !gap(x)).unwrap_or(0); t[..k].iter().rposition(|&x| gap(x)).map_or(0, |p| p + 1) };
        let right = |t: &[u16], i: usize| if !c { (i + 1).min(n) } else { t[i..].iter().position(|&x| gap(x)).map_or(n, |p| (i + p + 1).min(n)) };
        let has = e.caret != e.anchor;
        match vk {
            VK_RETURN => self.commit_edit(true),
            VK_ESCAPE => self.commit_edit(false),
            VK_LEFT | VK_RIGHT | VK_HOME | VK_END => {
                e.caret = match vk {
                    VK_HOME => 0,
                    VK_END => n,
                    VK_LEFT if has && !s && !c => e.caret.min(e.anchor),
                    VK_RIGHT if has && !s && !c => e.caret.max(e.anchor),
                    VK_LEFT => left(&e.text, e.caret),
                    _ => right(&e.text, e.caret),
                };
                if !s {
                    e.anchor = e.caret;
                }
                e.blink = true;
                self.redraw();
            }
            VK_BACK | VK_DELETE => {
                if !has {
                    e.anchor = if vk == VK_BACK { left(&e.text, e.caret) } else { right(&e.text, e.caret) };
                }
                self.insert(&[]);
            }
            VK_A if c => {
                e.anchor = 0;
                e.caret = n;
                self.redraw();
            }
            VK_C | VK_X if c => {
                if has {
                    shell::set_text(&String::from_utf16_lossy(&e.text[e.caret.min(e.anchor)..e.caret.max(e.anchor)]));
                    if vk == VK_X {
                        self.insert(&[]);
                    }
                }
            }
            VK_V if c => {
                if let Some(t) = shell::get_text() {
                    let t: Vec<u16> = t.lines().next().unwrap_or("").encode_utf16().collect();
                    self.insert(&t);
                }
            }
            VK_TAB if matches!(e.kind, EditKind::Rename(_)) => {
                let p = self.tab().focus;
                self.commit_edit(true);
                let to = if s { p.saturating_sub(1) } else { p + 1 };
                self.select(to, 0);
                self.begin_rename();
            }
            VK_DOWN if e.kind == EditKind::Search => {
                self.edit = None;
                self.arrow(VK_DOWN, false, false);
            }
            // Let function keys and window shortcuts through, swallow the rest.
            _ => return !(c && matches!(vk, VK_T | VK_W | VK_TAB | VK_N | VK_L | VK_F | VK_E)) && !(VK_F1.0..=VK_F12.0).contains(&vk.0),
        }
        true
    }

    // ---------- painting ----------

    fn paint(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().min(0.05);
        self.last_frame = now;
        let t = &mut self.tabs[self.cur];
        let gap = t.goal - t.scroll;
        let moving = gap.abs() > 0.3;
        t.scroll = if moving { t.scroll + gap * (1.0 - (-dt * 22.0).exp()) } else { t.goal };
        if self.surf.is_none() {
            self.surf = self.g.surface(self.hwnd, self.size.0, self.size.1).ok();
        }
        let Some(mut s) = self.surf.take() else { return };
        self.regions.borrow_mut().clear();
        self.wants.borrow_mut().clear();
        let ok = self.g.begin(&mut s, self.size.0, self.size.1, self.scale).and_then(|_| {
            self.render();
            #[cfg(debug_assertions)]
            FRAMES.with_borrow_mut(|f| f.push((now, now.elapsed().as_secs_f32() * 1000.0)));
            self.g.end(&s)
        });
        #[cfg(debug_assertions)]
        if let Err(e) = &ok {
            eprintln!("paint failed: {e}");
        }
        if ok.is_ok() {
            self.surf = Some(s);
        } else {
            // The graphics device went away (driver update, GPU switch): rebuild everything.
            drop(s);
            self.close_menus(0);
            if let Ok(g) = Gfx::new() {
                self.g = g;
                self.redraw();
            }
            return;
        }
        self.loader.want(self.wants.take());
        if moving {
            self.redraw();
        }
    }
    fn resized(&mut self, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        self.size = (w, h);
        self.w = w as f32 / self.scale;
        self.h = h as f32 / self.scale;
        self.maxed = unsafe { IsZoomed(self.hwnd).as_bool() };
        self.close_menus(0);
        let g = self.tab().goal;
        self.scroll_to(g, true);
        self.paint();
    }
}

#[cfg(debug_assertions)]
thread_local! {
    /// Start and drawing time (without waiting for the display) of every frame.
    static FRAMES: RefCell<Vec<(Instant, f32)>> = const { RefCell::new(vec![]) };
}
/// Prints how smooth the frames since the last call were.
#[cfg(debug_assertions)]
fn frame_stats() {
    FRAMES.with_borrow_mut(|f| {
        let f = std::mem::take(f);
        let top = |mut v: Vec<f32>| {
            v.sort_by(f32::total_cmp);
            let at = |k: f32| v.get(((v.len() as f32 * k) as usize).min(v.len().max(1) - 1)).copied().unwrap_or(0.0);
            format!("median {:.1}  95% {:.1}  worst {:.1} ms", at(0.5), at(0.95), at(1.0))
        };
        // Gaps of more than 60 ms are pauses between animations, not slow frames.
        let gaps: Vec<f32> = f.windows(2).map(|w| (w[1].0 - w[0].0).as_secs_f32() * 1000.0).filter(|g| *g < 60.0).collect();
        eprintln!("frames {}: drawing {} | frame to frame {}", f.len(), top(f.iter().map(|x| x.1).collect()), top(gaps));
    });
}
fn new_window(loc: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg(loc).spawn();
    }
}
pub fn is_media(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "heic" | "tif" | "tiff" | "mp4" | "mov" | "mkv" | "avi" | "webm" | "wmv" | "raw" | "dng" | "cr2" | "nef" | "arw")
}
/// The folder above, or None at a root.
/// Full path of a typed folder: absolute, backslashes only, no trailing one except for drives.
fn clean(s: &str, base: &str) -> String {
    let s = s.trim().trim_matches('"');
    if s.starts_with("::") {
        return s.into();
    }
    let s = if s.len() == 2 && s.ends_with(':') { format!("{s}\\") } else { s.into() };
    let p = std::path::absolute(std::path::Path::new(base).join(&s)).map_or(s, |p| p.to_string_lossy().into_owned());
    if p.len() > 3 { p.trim_end_matches('\\').into() } else { p }
}
fn parent(loc: &str) -> Option<String> {
    if loc.starts_with("::") {
        let top = loc == shell::HOME || loc == shell::THIS_PC;
        return Some(if top { format!("{}\\Desktop", std::env::var("USERPROFILE").ok()?) } else { shell::THIS_PC.into() });
    }
    let p = loc.trim_end_matches('\\');
    match p.rsplit_once('\\') {
        None => Some(shell::THIS_PC.into()),
        Some((d, _)) if d.ends_with(':') => Some(format!("{d}\\")),
        Some((d, _)) if d.trim_start_matches('\\').is_empty() => None,
        Some((d, _)) => Some(d.into()),
    }
}
fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.split('%');
    out.push_str(it.next().unwrap_or(""));
    while let Some(v) = it.next() {
        match (std::env::var(v), it.next()) {
            (Ok(x), Some(rest)) => {
                out.push_str(&x);
                out.push_str(rest);
            }
            (_, rest) => {
                out.push('%');
                out.push_str(v);
                if let Some(rest) = rest {
                    out.push('%');
                    out.push_str(rest);
                }
            }
        }
    }
    out
}

// ---------- drag and drop ----------

#[implement(IDropTarget)]
struct Dropper {
    hwnd: HWND,
    data: RefCell<Option<IDataObject>>,
    /// The shell's own drop target for the folder under the pointer.
    over: RefCell<(String, Option<IDropTarget>)>,
    helper: Option<IDropTargetHelper>,
    /// Dragging with the right button: the shell shows its "Copy here / Move here" menu.
    right: Cell<bool>,
}
thread_local! {
    /// Folder that our own running drag started in.
    static SOURCE: RefCell<String> = const { RefCell::new(String::new()) };
}
impl Dropper {
    fn update(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, eff: *mut DROPEFFECT) {
        let mut p = POINT { x: pt.x, y: pt.y };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut p);
            let loc = with(|a| {
                let l = a.drop_loc(p.x as f32 / a.scale, p.y as f32 / a.scale);
                if a.drop_hi != l {
                    a.drop_hi = l.clone();
                    a.redraw();
                }
                l
            })
            .flatten()
            .unwrap_or_default();
            let mut o = self.over.borrow_mut();
            if o.0 != loc {
                if let Some(t) = o.1.take() {
                    let _ = t.DragLeave();
                }
                let t = if loc.is_empty() { None } else { shell::drop_target(&loc) };
                if let (Some(t), Some(d)) = (&t, &*self.data.borrow()) {
                    let mut e = *eff;
                    let _ = t.DragEnter(d, keys, *pt, &mut e);
                }
                *o = (loc.clone(), t);
            }
            let same = SOURCE.with_borrow(|s| !s.is_empty() && s.eq_ignore_ascii_case(&loc)) && !keys.contains(MK_CONTROL);
            match &o.1 {
                Some(t) if !same => {
                    if t.DragOver(keys, *pt, eff).is_err() {
                        *eff = DROPEFFECT_NONE;
                    }
                }
                _ => *eff = DROPEFFECT_NONE,
            }
        }
    }
}
impl IDropTarget_Impl for Dropper_Impl {
    fn DragEnter(&self, d: Ref<'_, IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, eff: *mut DROPEFFECT) -> Result<()> {
        *self.data.borrow_mut() = d.cloned();
        self.right.set(keys.contains(MK_RBUTTON));
        self.update(keys, pt, eff);
        if let (Some(h), Some(d)) = (&self.helper, &*self.data.borrow()) {
            unsafe {
                let _ = h.DragEnter(self.hwnd, d, &POINT { x: pt.x, y: pt.y }, *eff);
            }
        }
        Ok(())
    }
    fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, eff: *mut DROPEFFECT) -> Result<()> {
        self.update(keys, pt, eff);
        if let Some(h) = &self.helper {
            unsafe {
                let _ = h.DragOver(&POINT { x: pt.x, y: pt.y }, *eff);
            }
        }
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        unsafe {
            if let Some(h) = &self.helper {
                let _ = h.DragLeave();
            }
            if let Some(t) = self.over.take().1 {
                let _ = t.DragLeave();
            }
        }
        self.data.take();
        with(|a| {
            a.drop_hi = None;
            a.redraw();
        });
        Ok(())
    }
    fn Drop(&self, d: Ref<'_, IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, eff: *mut DROPEFFECT) -> Result<()> {
        self.update(keys, pt, eff);
        unsafe {
            if let (Some(h), Some(d)) = (&self.helper, d.as_ref()) {
                let _ = h.Drop(d, &POINT { x: pt.x, y: pt.y }, *eff);
            }
            let (loc, t) = self.over.take();
            let v = d.as_ref().map(shell::files).unwrap_or_default();
            // Archivers drag files from a temporary folder that they empty right after the drop.
            let temp = std::env::temp_dir().to_string_lossy().to_lowercase();
            let safe = SOURCE.with_borrow(|s| !s.is_empty()) || !v.iter().any(|p| p.to_lowercase().starts_with(&temp));
            let e = *eff;
            if !self.right.get() && safe && (e == DROPEFFECT_COPY || e == DROPEFFECT_MOVE) && copy::can(&v, &loc) {
                if let Some(t) = t {
                    let _ = t.DragLeave();
                }
                with(|a| a.transfer(v, &loc, e == DROPEFFECT_MOVE));
                if e == DROPEFFECT_MOVE {
                    *eff = DROPEFFECT_NONE; // We remove the originals; the source must not.
                }
            } else {
                match (t, d.as_ref()) {
                    (Some(t), Some(d)) if *eff != DROPEFFECT_NONE => t.Drop(d, keys, *pt, eff)?,
                    (Some(t), _) => {
                        let _ = t.DragLeave();
                    }
                    _ => {}
                }
            }
        }
        self.data.take();
        with(|a| {
            a.drop_hi = None;
            a.redraw();
        });
        Ok(())
    }
}

/// Shell UI that pumps its own messages. Runs with nothing borrowed so painting keeps working.
fn run_modal(hwnd: HWND, m: Modal) {
    match m {
        Modal::Quit => {
            let label = |id, s: &'static HSTRING| TASKDIALOG_BUTTON { nButtonID: id, pszButtonText: PCWSTR(s.as_ptr()) };
            let b = [label(101, h!("Finish in the background, then close")), label(102, h!("Stop copying and close"))];
            let c = TASKDIALOGCONFIG {
                cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
                hwndParent: hwnd,
                dwFlags: TDF_USE_COMMAND_LINKS | TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
                dwCommonButtons: TDCBF_CANCEL_BUTTON,
                pszWindowTitle: w!("File Explorer"),
                pszMainInstruction: w!("Files are still being copied or moved"),
                cButtons: 2,
                pButtons: b.as_ptr(),
                nDefaultButton: 101,
                ..Default::default()
            };
            let mut id = 0;
            unsafe {
                // Only in version 6 of the library, which main() activates; linking to it directly would stop the app from starting.
                type Show = extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> HRESULT;
                if let Ok(l) = LoadLibraryW(w!("comctl32.dll"))
                    && let Some(f) = GetProcAddress(l, s!("TaskDialogIndirect"))
                {
                    let f: Show = std::mem::transmute(f);
                    let _ = f(&c, &mut id, std::ptr::null_mut(), std::ptr::null_mut());
                }
            }
            if id == 101 || id == 102 {
                with(|a| {
                    a.closing = (id - 100) as u8;
                    if id == 102 {
                        a.jobs.iter().for_each(|v| v.job.cancel());
                    }
                    a.timer(T_JOBS, 30);
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                });
            }
        }
        Modal::Classic(dir, paths) => {
            let mut p = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut p);
            }
            if shell::classic_menu(hwnd, &dir, &paths, p) {
                with(|a| a.begin_rename());
            }
        }
        Modal::Verb(dir, paths, v) => {
            let _ = shell::verb(hwnd, &dir, &paths, v);
        }
        Modal::Drag(paths) => {
            let Ok(d) = shell::data_object(&paths) else { return };
            SOURCE.set(paths.first().and_then(|p| p.rsplit_once('\\')).map_or(String::new(), |p| if p.0.ends_with(':') { format!("{}\\", p.0) } else { p.0.into() }));
            unsafe {
                let _ = SHDoDragDrop(Some(hwnd), &d, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK);
            }
            SOURCE.take();
        }
    }
}

// ---------- window ----------

fn attr(hwnd: HWND, a: DWMWINDOWATTRIBUTE, v: i32) {
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, a, &v as *const _ as _, 4);
    }
}
fn frame(hwnd: HWND) -> i32 {
    unsafe {
        let d = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d)
    }
}
fn pos(l: LPARAM) -> (f32, f32) {
    ((l.0 & 0xffff) as i16 as f32, (l.0 >> 16 & 0xffff) as i16 as f32)
}

extern "system" fn menu_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let on = |f: &mut dyn FnMut(&mut App, usize, f32, f32)| {
        with(|a| {
            if let Some(i) = a.menus.iter().position(|m| m.hwnd == hwnd) {
                let (x, y) = pos(l);
                f(a, i, x / a.scale, y / a.scale);
            }
        });
    };
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        // Tips let the mouse through.
        WM_NCHITTEST if with(|a| a.menus.iter().all(|m| m.hwnd != hwnd)) == Some(true) => return LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEMOVE => on(&mut |a, i, x, y| a.menu_move(i, x, y)),
        WM_LBUTTONUP | WM_RBUTTONUP => on(&mut |a, i, x, y| {
            a.menu_move(i, x, y);
            a.menu_click(i);
        }),
        WM_MOUSEWHEEL => on(&mut |a, i, _, _| {
            let d = (w.0 >> 16) as i16 as f32 / 120.0;
            let full = a.menu_size(&a.menus[i].items, a.menus[i].row).1;
            let m = &mut a.menus[i];
            m.scroll = (m.scroll - d * m.row * 3.0).clamp(0.0, (full - m.h).max(0.0));
            a.paint_menu(i);
        }),
        WM_PAINT => unsafe {
            let _ = ValidateRect(Some(hwnd), None);
            on(&mut |a, i, _, _| a.paint_menu(i));
            return LRESULT(0);
        },
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    LRESULT(0)
}

extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let def = || unsafe { DefWindowProcW(hwnd, msg, w, l) };
    let zero = LRESULT(0);
    match msg {
        WM_NCCALCSIZE if w.0 != 0 => unsafe {
            // Keep the side and bottom resize borders, give the title bar area to the client.
            let p = l.0 as *mut NCCALCSIZE_PARAMS;
            let top = (*p).rgrc[0].top;
            DefWindowProcW(hwnd, msg, w, l);
            (*p).rgrc[0].top = top + if IsZoomed(hwnd).as_bool() { frame(hwnd) } else { 0 };
            zero
        },
        WM_NCHITTEST => unsafe {
            let d = def();
            if d.0 != HTCLIENT as isize {
                return d;
            }
            let (x, y) = pos(l);
            let mut p = POINT { x: x as i32, y: y as i32 };
            let _ = ScreenToClient(hwnd, &mut p);
            let top = !IsZoomed(hwnd).as_bool() && p.y < frame(hwnd) * 2 / 3;
            let h = with(|a| a.hit(p.x as f32 / a.scale, p.y as f32 / a.scale)).unwrap_or(Hit::None);
            LRESULT(match h {
                _ if top => HTTOP,
                Hit::Min => HTMINBUTTON,
                Hit::Max => HTMAXBUTTON,
                Hit::Close => HTCLOSE,
                Hit::None => HTCAPTION,
                _ => HTCLIENT,
            } as isize)
        },
        WM_NCMOUSEMOVE => {
            with(|a| {
                let h = match w.0 as u32 {
                    HTMINBUTTON => Hit::Min,
                    HTMAXBUTTON => Hit::Max,
                    HTCLOSE => Hit::Close,
                    _ => Hit::None,
                };
                if a.hover != h || a.hot.is_some() {
                    a.hover = h;
                    a.hot = None;
                    a.tip_soon();
                    a.redraw();
                }
                track(hwnd, TME_LEAVE | TME_NONCLIENT);
            });
            def()
        }
        // For driving the window from a script: EXPLORER_RS_JOB is "copy|target folder|item|item...".
        #[cfg(debug_assertions)]
        0x8063 => {
            let v: Vec<String> = std::env::var("EXPLORER_RS_JOB").unwrap_or_default().split('|').map(String::from).collect();
            with(|a| a.transfer(v[2..].to_vec(), &v[1], v[0] == "move"));
            zero
        }
        #[cfg(debug_assertions)]
        0x8064 => {
            frame_stats();
            zero
        }
        #[cfg(debug_assertions)]
        WM_MOUSELEAVE if std::env::var_os("EXPLORER_RS_JOB").is_some() => zero,
        // The script marks its own moves, so the real pointer does not get in the way.
        #[cfg(debug_assertions)]
        WM_MOUSEMOVE if w.0 & 0x8000 == 0 && std::env::var_os("EXPLORER_RS_JOB").is_some() => zero,
        WM_NCMOUSELEAVE | WM_MOUSELEAVE => {
            with(|a| {
                a.tracking = false;
                a.tip_hide();
                if a.hover != Hit::None && a.drag == Drag::None {
                    a.hover = Hit::None;
                    a.hot = None;
                    a.redraw();
                }
            });
            zero
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if matches!(w.0 as u32, HTMINBUTTON | HTMAXBUTTON | HTCLOSE) => {
            with(|a| {
                a.down = a.hover.clone();
                a.redraw();
            });
            zero
        }
        WM_NCLBUTTONUP if matches!(w.0 as u32, HTMINBUTTON | HTMAXBUTTON | HTCLOSE) => {
            with(|a| {
                let d = std::mem::replace(&mut a.down, Hit::None);
                if d != Hit::None && d == a.hover {
                    a.caption(d);
                }
                a.redraw();
            });
            zero
        }
        WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN => {
            with(|a| {
                a.close_menus(0);
                a.commit_edit(false);
            });
            def()
        }
        WM_NCRBUTTONUP if w.0 as u32 == HTCAPTION => {
            let (x, y) = pos(l);
            let mut p = POINT { x: x as i32, y: y as i32 };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut p);
            }
            with(|a| {
                let v = window_items(a.maxed);
                a.popup(v, p.x as f32 / a.scale, p.y as f32 / a.scale, 32.0);
            });
            zero
        }
        WM_SIZE => {
            if w.0 as u32 != SIZE_MINIMIZED {
                with(|a| a.resized((l.0 & 0xffff) as u32, (l.0 >> 16 & 0xffff) as u32));
            }
            zero
        }
        WM_GETMINMAXINFO => unsafe {
            let p = l.0 as *mut MINMAXINFO;
            let s = GetDpiForWindow(hwnd) as i32;
            (*p).ptMinTrackSize = POINT { x: 420 * s / 96, y: 320 * s / 96 };
            zero
        },
        WM_DPICHANGED => unsafe {
            let q = &*(l.0 as *const RECT);
            with(|a| a.scale = (w.0 & 0xffff) as f32 / 96.0);
            let _ = SetWindowPos(hwnd, None, q.left, q.top, q.right - q.left, q.bottom - q.top, SWP_NOZORDER | SWP_NOACTIVATE);
            zero
        },
        WM_PAINT => {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            with(|a| a.paint());
            zero
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            let on = w.0 & 0xffff != 0;
            with(|a| {
                a.active = on;
                if !on {
                    a.tip_hide();
                    a.close_menus(0);
                    let rename = a.edit.as_ref().is_some_and(|e| matches!(e.kind, EditKind::Rename(_)));
                    if rename {
                        a.commit_edit(true);
                    }
                }
                a.redraw();
            });
            zero
        }
        WM_CLIPBOARDUPDATE => {
            with(|a| {
                a.can_paste = shell::can_paste();
                if unsafe { OleIsCurrentClipboard(None::<&IDataObject>).is_err() } && !a.cut.is_empty() && !a.can_paste {
                    a.cut.clear();
                }
                a.redraw();
            });
            zero
        }
        WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
            with(|a| a.theme());
            def()
        }
        shell::WM_WAKE => {
            with(|a| a.drain());
            zero
        }
        shell::WM_FSCHANGE => unsafe {
            let (mut p, mut e) = (std::ptr::null_mut(), 0);
            let lock = SHChangeNotification_Lock(HANDLE(w.0 as _), l.0 as u32, Some(&mut p), Some(&mut e));
            let _ = SHChangeNotification_Unlock(HANDLE(lock.0));
            with(|a| {
                if !std::mem::replace(&mut a.refresh_pending, true) {
                    // Big folders wait longer so constant changes cannot keep a core busy.
                    let ms = 40 + a.tab().list.items.len() as u32 / 100;
                    a.timer(T_REFRESH, ms.min(1500));
                }
            });
            zero
        },
        WM_TIMER => {
            with(|a| match w.0 {
                T_CARET => match &mut a.edit {
                    Some(e) => {
                        e.blink ^= true;
                        a.redraw();
                    }
                    None => a.stop(T_CARET),
                },
                T_REFRESH => {
                    a.stop(T_REFRESH);
                    a.refresh_pending = false;
                    if a.tab().query.is_empty() {
                        a.reload();
                    }
                }
                T_SEARCH => {
                    a.stop(T_SEARCH);
                    a.start_search();
                }
                T_SUBMENU => a.submenu(),
                T_TIP => a.tip_due(),
                T_JOBS => a.jobs_tick(),
                _ => {}
            });
            zero
        }
        WM_MOUSEMOVE => {
            let (x, y) = pos(l);
            with(|a| {
                if !std::mem::replace(&mut a.tracking, true) {
                    track(hwnd, TME_LEAVE);
                }
                a.mouse_move(x / a.scale, y / a.scale);
            });
            zero
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = pos(l);
            unsafe { SetCapture(hwnd) };
            with(|a| a.left_down(x / a.scale, y / a.scale, msg == WM_LBUTTONDBLCLK));
            zero
        }
        WM_LBUTTONUP => {
            let (x, y) = pos(l);
            with(|a| a.left_up(x / a.scale, y / a.scale));
            unsafe {
                let _ = ReleaseCapture();
            }
            zero
        }
        WM_CAPTURECHANGED => {
            // Something else took the mouse (a dialog, Alt+Tab): the button-up will never arrive.
            with(|a| {
                if a.drag != Drag::None || a.down != Hit::None {
                    a.drag = Drag::None;
                    a.down = Hit::None;
                    a.deferred = None;
                    a.marquee = None;
                    a.redraw();
                }
            });
            zero
        }
        WM_RBUTTONUP | WM_MBUTTONUP => {
            let (x, y) = pos(l);
            with(|a| if msg == WM_RBUTTONUP { a.right_up(x / a.scale, y / a.scale) } else { a.middle_up(x / a.scale, y / a.scale) });
            zero
        }
        WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            with(|a| a.close_menus(0));
            zero
        }
        WM_XBUTTONUP => {
            with(|a| if w.0 >> 16 == 1 { a.go_back() } else { a.go_fwd() });
            LRESULT(1)
        }
        WM_MOUSEWHEEL => {
            let (x, y) = pos(l);
            let mut p = POINT { x: x as i32, y: y as i32 };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut p);
            }
            with(|a| a.wheel(p.x as f32 / a.scale, p.y as f32 / a.scale, (w.0 >> 16) as i16 as f32 / 120.0));
            zero
        }
        WM_SETCURSOR if l.0 as u32 & 0xffff == HTCLIENT => {
            let c = with(|a| match (&a.hover, a.drag) {
                (_, Drag::NavSplit | Drag::Column(..)) | (Hit::NavSplit | Hit::HeaderSplit(_), _) => IDC_SIZEWE,
                (Hit::Search, _) => IDC_IBEAM,
                _ if a.edit.as_ref().is_some_and(|e| e.rect.get().has(a.mouse.0, a.mouse.1)) => IDC_IBEAM,
                _ => IDC_ARROW,
            });
            unsafe { SetCursor(LoadCursorW(None, c.unwrap_or(IDC_ARROW)).ok()) };
            LRESULT(1)
        }
        WM_KEYDOWN => {
            with(|a| a.key_down(VIRTUAL_KEY(w.0 as u16), false));
            zero
        }
        WM_SYSKEYDOWN => {
            if with(|a| a.key_down(VIRTUAL_KEY(w.0 as u16), true)) == Some(true) { zero } else { def() }
        }
        WM_SYSCHAR if w.0 != 32 => zero,
        WM_CHAR => {
            with(|a| a.char(w.0 as u16));
            zero
        }
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR => {
            // The classic shell menu draws some of its items through its owner window.
            let m = shell::MENU.with_borrow(|m| m.clone());
            let mut out = LRESULT(0);
            match m {
                Some(m) if unsafe { m.HandleMenuMsg2(msg, w, l, Some(&mut out)) }.is_ok() => out,
                _ => def(),
            }
        }
        WM_CLOSE => {
            if with(|a| a.may_close()) == Some(false) { zero } else { def() }
        }
        WM_DESTROY => {
            unsafe {
                let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(hwnd, &mut p);
                let q = p.rcNormalPosition;
                for (n, v) in [("X", q.left), ("Y", q.top), ("W", q.right - q.left), ("H", q.bottom - q.top), ("Max", (p.showCmd == SW_SHOWMAXIMIZED.0 as u32) as i32)] {
                    shell::reg_set(SETTINGS, n, v as u32);
                }
                let _ = OleFlushClipboard();
                PostQuitMessage(0);
            }
            zero
        }
        _ => def(),
    }
}
fn track(hwnd: HWND, f: TRACKMOUSEEVENT_FLAGS) {
    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: f, hwndTrack: hwnd, dwHoverTime: 0 };
    unsafe {
        let _ = TrackMouseEvent(&mut t);
    }
}
impl App {
    fn theme(&mut self) {
        let dark = shell::reg_dword("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", "AppsUseLightTheme") != Some(1);
        #[cfg(debug_assertions)]
        let dark = dark && std::env::var_os("EXPLORER_RS_LIGHT").is_none();
        self.pal = if dark { &DARK } else { &LIGHT };
        // AccentPalette: eight RGBA colours from lightest to darkest.
        let p = shell::reg_bytes("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent", "AccentPalette");
        let k = if dark { 4 } else { 16 };
        self.accent = p.get(k..k + 3).map_or(0xff4cc2ff, |c| 0xff00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32);
        attr(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark as i32);
        self.redraw();
    }
}

fn main() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // The slow parts of starting up do not depend on each other: graphics device, fonts, shell.
        std::thread::spawn(gfx::warm_fonts);
        let g = std::thread::spawn(|| Gfx::new().map(gfx::Handover));
        OleInitialize(None)?;
        // Modern common controls for shell dialogs, using the manifest inside shell32 instead of our own.
        let sys = shell::wide(&format!("{}\\System32\\shell32.dll", std::env::var("SystemRoot").unwrap_or("C:\\Windows".into())));
        let ctx = ACTCTXW { cbSize: size_of::<ACTCTXW>() as u32, dwFlags: 8 /* RESOURCE_NAME_VALID */, lpSource: PCWSTR(sys.as_ptr()), lpResourceName: PCWSTR(124 as _), ..Default::default() };
        let mut cookie = 0;
        if let Ok(h) = CreateActCtxW(&ctx) {
            let _ = ActivateActCtx(Some(h), &mut cookie);
        }
        // Dark classic menus (SetPreferredAppMode, exported by ordinal only).
        if let Ok(ux) = LoadLibraryW(w!("uxtheme.dll"))
            && let Some(f) = GetProcAddress(ux, PCSTR(135 as _))
        {
            let f: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            f(1);
        }
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let mut si = SHSTOCKICONINFO { cbSize: size_of::<SHSTOCKICONINFO>() as u32, ..Default::default() };
        let _ = SHGetStockIconInfo(SIID_FOLDER, SHGSI_ICON | SHGSI_LARGEICON, &mut si);
        let class = |name, f, style| WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, style, lpfnWndProc: Some(f), hInstance: inst, hIcon: si.hIcon, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), lpszClassName: name, ..Default::default() };
        RegisterClassExW(&class(w!("ExplorerRs"), proc, CS_DBLCLKS));
        RegisterClassExW(&class(w!("ExplorerRsMenu"), menu_proc, CS_DROPSHADOW));

        let set = |n: &str| shell::reg_dword(SETTINGS, n);
        let place = |n: &str| set(n).map_or(CW_USEDEFAULT, |v| v as i32);
        let (x, y) = (place("X"), place("Y"));
        // Ignore a saved position that is no longer on any monitor.
        let ok = x == CW_USEDEFAULT || !MonitorFromPoint(POINT { x: x + 80, y: y + 20 }, MONITOR_DEFAULTTONULL).is_invalid();
        let (x, y) = if ok { (x, y) } else { (CW_USEDEFAULT, CW_USEDEFAULT) };
        let hwnd = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, w!("ExplorerRs"), w!("File Explorer"), WS_OVERLAPPEDWINDOW & !WS_SYSMENU, x, y, set("W").map_or(1400, |v| v as i32), set("H").map_or(850, |v| v as i32), None, None, Some(inst), None)?;
        attr(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TABBEDWINDOW.0);
        let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 });
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE);

        let drop_helper = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok();
        let (tx, rx) = mpsc::channel();
        let tx = Tx { tx, hwnd: hwnd.0 as isize, awake: Arc::new(AtomicBool::new(false)) };
        shell::load_nav(tx.clone());
        let mut q = RECT::default();
        GetClientRect(hwnd, &mut q)?;
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let on = |n: &str, d: bool| set(n).map_or(d, |v| v != 0);
        const ADV: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced";
        let mut app = App {
            hwnd,
            g: g.join().map_err(|_| E_FAIL)??.0,
            surf: None,
            size: (q.right as u32, q.bottom as u32),
            scale,
            w: q.right as f32 / scale,
            h: q.bottom as f32 / scale,
            active: true,
            maxed: false,
            accent: 0xff4cc2ff,
            pal: &DARK,
            tabs: vec![],
            cur: 0,
            next_id: 0,
            nav: vec![],
            nav_w: set("NavWidth").map_or(160.0, |v| v as f32),
            nav_scroll: 0.0,
            nav_on: on("NavPane", true),
            details_on: on("DetailsPane", false),
            compact: on("Compact", shell::reg_dword(ADV, "UseCompactMode") == Some(1)),
            show_ext: on("ShowExt", shell::reg_dword(ADV, "HideFileExt") == Some(0)),
            show_hidden: on("ShowHidden", shell::reg_dword(ADV, "Hidden") == Some(1)),
            cols: [248.0, 144.0, 120.0, 80.0],
            favs: false,
            regions: Default::default(),
            hover: Hit::None,
            hot: None,
            down: Hit::None,
            drag: Drag::None,
            mouse: (0.0, 0.0),
            press: (0.0, 0.0),
            marquee: None,
            marquee_base: vec![],
            deferred: None,
            edit: None,
            menus: vec![],
            modal: None,
            kinds: HashMap::new(),
            icons: HashMap::new(),
            names: HashMap::new(),
            asked: Default::default(),
            wants: Default::default(),
            cut: HashSet::new(),
            can_paste: shell::can_paste(),
            drop_hi: None,
            undo: vec![],
            jobs: vec![],
            bar: None,
            closing: 0,
            crumb: String::new(),
            tip: None,
            tip_key: 0,
            tip_text: String::new(),
            tip_dir: String::new(),
            tip_last: None,
            sizes: HashMap::new(),
            sizing: Default::default(),
            size_key: Default::default(),
            space: HashMap::new(),
            typed: (String::new(), None),
            loader: Loader::start(tx.clone()),
            tx,
            rx,
            watch: (0, String::new()),
            refresh_pending: false,
            last_frame: Instant::now(),
            tracking: false,
        };
        app.theme();
        let arg = std::env::args().nth(1).map(|a| clean(&a, ""));
        app.new_tab(arg.as_deref().unwrap_or(shell::HOME), true);
        APP.set(Some(app));
        let _ = AddClipboardFormatListener(hwnd);
        let d: IDropTarget = Dropper { hwnd, data: Default::default(), over: Default::default(), helper: drop_helper, right: Default::default() }.into();
        let _ = RegisterDragDrop(hwnd, &d);
        let _ = ShowWindow(hwnd, if set("Max") == Some(1) { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });

        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
            if let Some(modal) = with(|a| a.modal.take()).flatten() {
                run_modal(hwnd, modal);
            }
        }
        let _ = RevokeDragDrop(hwnd);
        drop(APP.take());
        // Worker threads may still be inside shell extensions; do not wait for them.
        std::process::exit(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parents() {
        assert_eq!(parent("C:\\a\\b").as_deref(), Some("C:\\a"));
        assert_eq!(parent("C:\\a").as_deref(), Some("C:\\"));
        assert_eq!(parent("C:\\").as_deref(), Some(shell::THIS_PC));
        assert!(parent(shell::HOME).unwrap().ends_with("\\Desktop"));
        assert_eq!(parent("\\\\srv\\share").as_deref(), Some("\\\\srv"));
        assert_eq!(parent("\\\\srv"), None);
    }
    #[test]
    fn typed_paths() {
        for (s, want) in [("C:", "C:\\"), ("C:/Windows/", "C:\\Windows"), ("\"C:\\Windows\\\"", "C:\\Windows"), ("Fonts", "C:\\Windows\\Fonts"), ("..", "C:\\"), ("::{x}", "::{x}"), ("\\\\srv\\share\\", "\\\\srv\\share")] {
            assert_eq!(clean(s, "C:\\Windows"), want, "{s}");
        }
    }
    #[test]
    fn env() {
        let r = std::env::var("SystemRoot").unwrap();
        assert_eq!(expand_env("%SystemRoot%\\x"), format!("{r}\\x"));
        assert_eq!(expand_env("100%"), "100%");
        assert_eq!(expand_env("%nope_nope%\\x"), "%nope_nope%\\x");
    }
}
