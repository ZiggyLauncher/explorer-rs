//! Layout, drawing and menu contents. Sizes were measured from the real Explorer (in DIPs).
use crate::shell::{self, Col, Req};
use crate::copy::{Clash, Phase, Size, measure};
use crate::{Act, App, COLS, Cmd, Edit, EditKind, F, GRAPH, Group, Hit, Ico, Item, JobView, Menu, R, Tab, VIEWS, View, fade, r};
use std::collections::HashMap;
use std::sync::atomic::Ordering::SeqCst;

pub const TOP: f32 = 136.0;
const BAR: f32 = 40.8;
const STATUS: f32 = 24.8;
const HEAD: f32 = 25.6;
const PANE: f32 = 272.0;

pub struct Pal {
    chrome: u32,
    body: u32,
    line: u32,
    status: u32,
    field: u32,
    text: u32,
    text2: u32,
    sub: u32,
    off: u32,
    hover: u32,
    press: u32,
    nav_sel: u32,
    nav_line: u32,
    split: u32,
    head_line: u32,
    sel: u32,
    sel_edge: u32,
    row_hover: u32,
    thumb: u32,
    pin: u32,
    menu: u32,
    menu_line: u32,
    /// COLORREF for the DWM border of menus.
    pub menu_edge_ref: u32,
    input: u32,
    on_accent: u32,
}
pub static DARK: Pal = Pal {
    chrome: 0x733a3a3a,
    body: 0xff191919,
    line: 0xff3a3a3a,
    status: 0xff1c1c1c,
    field: 0x0fffffff,
    text: 0xffffffff,
    text2: 0xffdedede,
    sub: 0xffc5c5c5,
    off: 0xff757575,
    hover: 0x0fffffff,
    press: 0x0affffff,
    nav_sel: 0xff333333,
    nav_line: 0xff383838,
    split: 0xff2b2b2b,
    head_line: 0xff636363,
    sel: 0xff626262,
    sel_edge: 0xffdedede,
    row_hover: 0xff4d4d4d,
    thumb: 0xff959595,
    pin: 0xff97a3a9,
    menu: 0xff2b2b2b,
    menu_line: 0xff3d3d3d,
    menu_edge_ref: 0x003d3d3d,
    input: 0xff1f1f1f,
    on_accent: 0xff000000,
};
pub static LIGHT: Pal = Pal {
    chrome: 0xb3ffffff,
    body: 0xffffffff,
    line: 0xffe5e5e5,
    status: 0xffffffff,
    field: 0xb3ffffff,
    text: 0xff1a1a1a,
    text2: 0xff5a5a5a,
    sub: 0xff6d6d6d,
    off: 0xffa0a0a0,
    hover: 0x09000000,
    press: 0x06000000,
    nav_sel: 0xffd9d9d9,
    nav_line: 0xffe5e5e5,
    split: 0xffe5e5e5,
    head_line: 0xffe5e5e5,
    sel: 0xffcce8ff,
    sel_edge: 0xff99d1ff,
    row_hover: 0xffe5f3ff,
    thumb: 0xff8a8a8a,
    pin: 0xff7a868c,
    menu: 0xfff9f9f9,
    menu_line: 0xffe5e5e5,
    menu_edge_ref: 0x00d5d5d5,
    input: 0xffffffff,
    on_accent: 0xffffffff,
};

// Two-tone toolbar icons on a 16x16 grid: (neutral strokes, accent strokes).
type Art = (&'static str, &'static str);
const NEW: Art = ("O 7.7 7.6 7.1", "M 7.7 4.6 L 7.7 10.6 M 4.7 7.6 L 10.7 7.6");
const MONITOR: &str = "R 0.7 0.7 15.1 11.9 2.6 M 5.6 11.9 L 5.6 14.4 M 10.2 11.9 L 10.2 14.4 M 3.4 14.5 L 12.4 14.5";
const CROSS: &str = "M 0.4 0.4 L 9.4 9.4 M 9.4 0.4 L 0.4 9.4";
const NEEDLE: &str = "M 0 3.4 L 2.6 0";
const CUT: Art = ("M 3.3 0.6 L 9.7 10.8 M 12.7 0.6 L 6.3 10.8", "O 4 13 2.5 O 12 13 2.5");
const COPY: Art = ("M 4.6 4.4 C 2.4 4.4 1.1 5.4 1.1 7.2 L 1.1 12.2 C 1.1 13.9 2.2 14.9 3.9 14.9 L 7.6 14.9 C 8.9 14.9 9.6 14.5 9.9 13.7", "R 6.1 1.1 14.9 11.7 2.4");
const PASTE: Art = ("M 5.4 15.4 L 2.7 15.4 C 1.7 15.4 1.1 14.8 1.1 13.8 L 1.1 3 C 1.1 2 1.7 1.4 2.7 1.4 L 4 1.4 M 9.9 1.4 L 11 1.4 C 12 1.4 12.7 2 12.7 3 L 12.7 3.7 R 4 0.5 9.9 2.8 1.1", "R 7.3 5.4 14.9 15.4 1.5");
const RENAME: Art = ("M 8.4 2.2 L 2.6 2.2 C 1.3 2.2 0.5 3 0.5 4.3 L 0.5 11.7 C 0.5 13 1.3 13.8 2.6 13.8 L 8.4 13.8 M 12.4 2.2 L 13.4 2.2 C 14.7 2.2 15.5 3 15.5 4.3 L 15.5 11.7 C 15.5 13 14.7 13.8 13.4 13.8 L 12.4 13.8", "M 10.4 0.5 L 10.4 15.5 M 8.4 0.5 L 12.4 0.5 M 8.4 15.5 L 12.4 15.5 M 2.8 10.4 L 5.4 4.4 L 8 10.4 M 3.7 8.3 L 7.1 8.3");
const SHARE: Art = ("M 6.4 2.2 L 3.5 2.2 C 2 2.2 1.1 3.1 1.1 4.6 L 1.1 12.4 C 1.1 13.9 2 14.8 3.5 14.8 L 11.3 14.8 C 12.8 14.8 13.7 13.9 13.7 12.4 L 13.7 11.8", "M 10.3 1.2 L 15.4 6 L 10.3 10.8 L 10.3 8.3 C 7.4 8.3 5.5 9.2 4.1 10.9 C 4.4 7 6.6 4.2 10.3 3.8 Z");
const DELETE: Art = ("M 0.9 2.5 L 15.1 2.5 M 5.8 2.4 C 5.8 -0.2 10.2 -0.2 10.2 2.4 M 1.9 2.5 L 3.2 13.9 C 3.3 14.9 3.9 15.4 4.8 15.4 L 11.2 15.4 C 12.1 15.4 12.7 14.9 12.8 13.9 L 14.1 2.5 M 6.6 6.2 L 6.6 11.6 M 9.4 6.2 L 9.4 11.6", "");
const SORT: Art = ("M 4.4 1.9 L 4.4 13.8 M 0.4 6 L 4.4 1.9 L 8.4 6", "M 11.5 2.2 L 11.5 14 M 7.5 9.9 L 11.5 14 L 15.5 9.9");
const PANEL: Art = ("M 9.4 2.2 L 2.9 2.2 C 1.3 2.2 0.5 3 0.5 4.6 L 0.5 11.4 C 0.5 13 1.3 13.8 2.9 13.8 L 9.4 13.8", "M 9.6 2.2 L 13.1 2.2 C 14.7 2.2 15.5 3 15.5 4.6 L 15.5 11.4 C 15.5 13 14.7 13.8 13.1 13.8 L 9.6 13.8 Z M 11.6 5.6 L 13.4 5.6 M 11.6 8 L 13.4 8 M 11.6 10.4 L 13.4 10.4");
const UNDO: Art = ("M 3 1.8 L 3 6.6 L 7.8 6.6 M 3.2 6.4 C 5.6 3.4 9.4 3 11.6 5.2 C 13.9 7.5 13.6 10.6 11.4 12.6 L 8.6 15", "");
const V_XL: Art = ("R 1.5 1.3 14.5 12.3 1.6 M 4 14.7 L 12 14.7", "");
const V_L: Art = ("R 2.5 2.3 13.5 11.3 1.6 M 4 13.7 L 12 13.7", "");
const V_M: Art = ("R 3.5 2.3 12.5 9.7 1.6 M 4.6 11.9 L 11.4 11.9 M 6 14.1 L 10 14.1", "");
const V_S: Art = ("R 1.5 1.9 6.3 6.7 1.2 R 9.7 1.9 14.5 6.7 1.2 R 1.5 9.7 6.3 14.5 1.2 R 9.7 9.7 14.5 14.5 1.2", "");
const V_LIST: Art = ("M 0.8 3.4 L 6.6 3.4 M 0.8 6.5 L 6.6 6.5 M 0.8 9.6 L 6.6 9.6 M 0.8 12.7 L 6.6 12.7 M 9.4 3.4 L 15.2 3.4 M 9.4 6.5 L 15.2 6.5 M 9.4 9.6 L 15.2 9.6 M 9.4 12.7 L 15.2 12.7", "");
const V_DETAILS: Art = ("M 0.6 3.4 L 15.4 3.4 M 0.6 6.5 L 15.4 6.5 M 0.6 9.6 L 15.4 9.6 M 0.6 12.7 L 15.4 12.7", "");
const V_TILES: Art = ("R 0.7 2.3 5.3 6.5 1.2 R 0.7 9.7 5.3 13.9 1.2 M 8 4.4 L 15.4 4.4 M 8 11.8 L 15.4 11.8", "");
const V_CONTENT: Art = ("R 0.9 1.5 4.1 4.7 1 R 0.9 6.5 4.1 9.7 1 R 0.9 11.5 4.1 14.7 1 M 7.4 3.1 L 15 3.1 M 7.4 8.1 L 12.6 8.1 M 7.4 13.1 L 15 13.1", "");

fn view_art(v: View) -> Art {
    match v {
        View::XL => V_XL,
        View::L => V_L,
        View::M => V_M,
        View::S => V_S,
        View::List => V_LIST,
        View::Details => V_DETAILS,
        View::Tiles => V_TILES,
        View::Content => V_CONTENT,
    }
}
fn view_name(v: View) -> &'static str {
    match v {
        View::XL => "Extra large icons",
        View::L => "Large icons",
        View::M => "Medium icons",
        View::S => "Small icons",
        View::List => "List",
        View::Details => "Details",
        View::Tiles => "Tiles",
        View::Content => "Content",
    }
}
pub fn col_name(c: Col) -> &'static str {
    match c {
        Col::Name => "Name",
        Col::Date => "Date modified",
        Col::Type => "Type",
        Col::Size => "Size",
    }
}
pub fn edit_font(k: EditKind) -> F {
    if matches!(k, EditKind::Rename(_)) { F::N12 } else { F::T14 }
}
fn hash(parts: &[&[u16]], salt: u64) -> u64 {
    let mut h = 0xcbf29ce484222325u64 ^ salt;
    for p in parts {
        for &c in *p {
            h = (h ^ c as u64).wrapping_mul(0x100000001b3);
        }
        h = (h ^ 0x1_0000).wrapping_mul(0x100000001b3);
    }
    h
}

// ---------- list layout ----------

pub struct Grp {
    /// Header text position, then first row, relative to the top of the scrolled content.
    head: f32,
    y: f32,
    x: f32,
    start: usize,
    end: usize,
    cols: usize,
    rows: usize,
    cw: f32,
    ch: f32,
    iw: f32,
    ih: f32,
}
pub struct Lay {
    pub vp: R,
    grps: Vec<Grp>,
    pub total: f32,
    pub horiz: bool,
}
impl Lay {
    fn grp(&self, pos: usize) -> &Grp {
        &self.grps[self.grps.partition_point(|g| g.end <= pos).min(self.grps.len() - 1)]
    }
    fn cell(&self, g: &Grp, k: usize) -> (usize, usize) {
        if self.horiz { (k / g.rows, k % g.rows) } else { (k % g.cols, k / g.cols) }
    }
    /// Item rectangle in window coordinates.
    pub fn rect(&self, pos: usize, scroll: f32) -> R {
        if self.grps.is_empty() {
            return R::default();
        }
        let g = self.grp(pos);
        let (c, w) = self.cell(g, pos.saturating_sub(g.start));
        let (sx, sy) = if self.horiz { (scroll, 0.0) } else { (0.0, scroll) };
        r(self.vp.x + g.x + c as f32 * g.cw - sx, self.vp.y + g.y + w as f32 * g.ch - sy, g.iw, g.ih)
    }
    pub fn at(&self, x: f32, y: f32, scroll: f32) -> Option<usize> {
        if !self.vp.has(x, y) || self.grps.is_empty() {
            return None;
        }
        let (sx, sy) = if self.horiz { (scroll, 0.0) } else { (0.0, scroll) };
        let p = self.nearest(x + sx, y + sy, 0);
        self.rect(p, scroll).has(x, y).then_some(p)
    }
    /// Closest item to a content position (window coordinates with scroll 0).
    pub fn nearest(&self, x: f32, y: f32, from: usize) -> usize {
        let y = y - self.vp.y;
        let mut i = self.grps.partition_point(|g| g.y + self.rows(g) as f32 * g.ch <= y).min(self.grps.len() - 1);
        // Between two groups: keep moving away from where we came from.
        if y < self.grps[i].y && i > 0 && from >= self.grps[i].start {
            i -= 1;
        }
        let g = &self.grps[i];
        let c = ((x - self.vp.x - g.x) / g.cw).floor().max(0.0) as usize;
        let w = ((y - g.y) / g.ch).floor().max(0.0) as usize;
        let k = if self.horiz { c * g.rows + w.min(g.rows - 1) } else { w * g.cols + c.min(g.cols - 1) };
        (g.start + k).min(g.end - 1)
    }
    fn rows(&self, g: &Grp) -> usize {
        if self.horiz { g.rows } else { (g.end - g.start).div_ceil(g.cols) }
    }
    pub fn pitch(&self, pos: usize) -> (f32, f32) {
        let g = self.grp(pos);
        (g.cw, g.ch)
    }
    pub fn single(&self) -> bool {
        self.grps.iter().all(|g| g.cols == 1)
    }
    pub fn max_scroll(&self) -> f32 {
        (self.total - if self.horiz { self.vp.w } else { self.vp.h }).max(0.0)
    }
    /// Only the items that are on screen.
    fn visible(&self, scroll: f32) -> Vec<std::ops::Range<usize>> {
        self.grps
            .iter()
            .filter_map(|g| {
                let (a, b, per, step) = if self.horiz { (scroll - g.x, scroll + self.vp.w - g.x, g.rows, g.cw) } else { (scroll - g.y, scroll + self.vp.h - g.y, g.cols, g.ch) };
                let s = g.start + (a / step).floor().max(0.0) as usize * per;
                let e = (g.start + (b / step).ceil().max(0.0) as usize * per).min(g.end);
                (s < e).then_some(s..e)
            })
            .collect()
    }
}

/// Sort items into groups. Keeps the existing order inside each group.
pub fn regroup(kinds: &HashMap<u32, (i32, String)>, t: &mut Tab) {
    t.groups.clear();
    if t.list.split > 0 || t.order.is_empty() {
        return;
    }
    if t.loc == shell::THIS_PC && t.query.is_empty() {
        t.groups.push(Group { name: "Devices and drives".into(), start: 0, end: t.order.len() });
        return;
    }
    let Some(by) = t.group else { return };
    let days = shell::Days::now();
    let mut keyed: Vec<(i64, String, u32)> = t
        .order
        .iter()
        .map(|&i| {
            let e = &t.list.items[i as usize];
            let (k, n): (i64, String) = match by {
                Col::Date => days.group(e.time).map_or((99, "Unspecified".into()), |g| (g.0, g.1.into())),
                Col::Name => {
                    let c = t.list.name(i as usize).first().and_then(|&c| char::from_u32(c as u32)).unwrap_or(' ').to_ascii_uppercase();
                    let (k, s) = match c {
                        '0'..='9' => (0, "0 – 9"),
                        'A'..='H' => (1, "A – H"),
                        'I'..='P' => (2, "I – P"),
                        'Q'..='Z' => (3, "Q – Z"),
                        _ => (4, "Other"),
                    };
                    (k, s.into())
                }
                Col::Size => {
                    let (k, s) = match e.size {
                        _ if e.is_dir() => (-1, "Unspecified"),
                        0 => (0, "Empty (0 KB)"),
                        n if n <= 16 << 10 => (1, "Tiny (0 - 16 KB)"),
                        n if n <= 1 << 20 => (2, "Small (16 KB - 1 MB)"),
                        n if n <= 128 << 20 => (3, "Medium (1 - 128 MB)"),
                        n if n <= 1 << 30 => (4, "Large (128 MB - 1 GB)"),
                        n if n <= 4 << 30 => (5, "Huge (1 - 4 GB)"),
                        _ => (6, "Gigantic (> 4 GB)"),
                    };
                    (k, s.into())
                }
                Col::Type => (0, kinds.get(&e.kind).map_or_else(|| shell::type_name(e.kind), |k| k.1.clone())),
            };
            (k, n, i)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (p, (_, name, i)) in keyed.iter().enumerate() {
        t.order[p] = *i;
        match t.groups.last_mut() {
            Some(g) if g.name == *name => g.end = p + 1,
            _ => t.groups.push(Group { name: name.clone(), start: p, end: p + 1 }),
        }
    }
}

// ---------- menus ----------

pub fn item(label: &str, ico: Ico, cmd: Cmd) -> Item {
    Item { label: label.into(), ico, cmd, on: true, dot: false, sep: false, hint: "", sub: vec![], strip: vec![] }
}
fn sep() -> Item {
    Item { sep: true, on: false, ..item("", Ico::None, Cmd::None) }
}
fn art(a: Art) -> Ico {
    Ico::Path(a.0, a.1)
}
impl Item {
    fn when(self, on: bool) -> Item {
        Item { on, ..self }
    }
    fn dot(self, dot: bool) -> Item {
        Item { dot, ..self }
    }
    fn hint(self, hint: &'static str) -> Item {
        Item { hint, ..self }
    }
    fn sub(self, sub: Vec<Item>) -> Item {
        Item { sub, ..self }
    }
}
pub fn nav_items(n: &shell::NavItem) -> Vec<Item> {
    vec![
        item("Open", Ico::Glyph(0xe838), Cmd::Go(n.path.clone())),
        item("Open in new tab", Ico::Glyph(0xe8a7), Cmd::GoTab(n.path.clone())),
        item("Open in new window", Ico::Glyph(0xe78b), Cmd::GoWindow(n.path.clone())),
        sep(),
        item("Properties", Ico::Glyph(0xe90f), Cmd::PropsOf(n.path.clone())),
    ]
}

/// Title bar menu. The system one is unavailable because its buttons would show behind ours.
pub fn window_items(maxed: bool) -> Vec<Item> {
    vec![
        item("Restore", Ico::Glyph(0xe923), Cmd::Window(Hit::Max.into())).when(maxed),
        item("Minimize", Ico::Glyph(0xe921), Cmd::Window(Hit::Min.into())),
        item("Maximize", Ico::Glyph(0xe922), Cmd::Window(Hit::Max.into())).when(!maxed),
        sep(),
        item("Close", Ico::Glyph(0xe8bb), Cmd::Window(Hit::Close.into())).hint("Alt+F4"),
    ]
}

impl App {
    fn sort_items(&self) -> Vec<Item> {
        let t = self.tab();
        let mut v: Vec<Item> = COLS.iter().map(|&c| item(col_name(c), Ico::None, Cmd::Sort(c)).dot(t.by == c)).collect();
        v.push(sep());
        v.push(item("Ascending", Ico::None, Cmd::Order(false)).dot(!t.desc));
        v.push(item("Descending", Ico::None, Cmd::Order(true)).dot(t.desc));
        v
    }
    fn group_items(&self) -> Vec<Item> {
        let g = self.tab().group;
        let mut v: Vec<Item> = COLS.iter().map(|&c| item(col_name(c), Ico::None, Cmd::Group(Some(c))).dot(g == Some(c))).collect();
        v.push(sep());
        v.push(item("(None)", Ico::None, Cmd::Group(None)).dot(g.is_none()));
        v
    }
    fn view_items(&self) -> Vec<Item> {
        VIEWS.iter().map(|&v| item(view_name(v), art(view_art(v)), Cmd::View(v)).dot(self.tab().view == v)).collect()
    }
    fn new_items(&self) -> Vec<Item> {
        let kind = |k: u32| Ico::Sys(self.kinds.get(&k).map_or(-1, |k| k.0));
        vec![item("Folder", kind(shell::FOLDER), Cmd::NewFolder), sep(), item("Text Document", Ico::Glyph(0xe8a5), Cmd::NewFile("txt")), item("Bitmap image", Ico::Glyph(0xe91b), Cmd::NewFile("bmp"))]
    }
    pub fn bar_menu(&self, c: &Cmd) -> Vec<Item> {
        match c {
            Cmd::MenuNew => self.new_items(),
            Cmd::MenuSort => {
                let mut v = self.sort_items();
                v.push(sep());
                v.push(item("Group by", Ico::None, Cmd::None).sub(self.group_items()));
                v
            }
            Cmd::MenuView => {
                let mut v = self.view_items();
                v.push(sep());
                v.push(item("Details pane", art(PANEL), Cmd::DetailsPane).dot(self.details_on));
                v.push(sep());
                v.push(item("Show", Ico::None, Cmd::None).sub(vec![
                    item("Navigation pane", Ico::None, Cmd::NavPane).dot(self.nav_on),
                    item("Compact view", Ico::None, Cmd::Compact).dot(self.compact),
                    item("File name extensions", Ico::None, Cmd::ShowExt).dot(self.show_ext),
                    item("Hidden items", Ico::None, Cmd::ShowHidden).dot(self.show_hidden),
                ]));
                v
            }
            _ => vec![
                item("Undo", art(UNDO), Cmd::Undo).when(!self.undo.is_empty()),
                sep(),
                item("Pin to Quick access", Ico::Glyph(0xe718), Cmd::Pin),
                sep(),
                item("Select all", Ico::Glyph(0xe8b3), Cmd::SelectAll),
                item("Select none", Ico::Glyph(0xe8e6), Cmd::SelectNone),
                item("Invert selection", Ico::Glyph(0xe746), Cmd::Invert),
                sep(),
                item("Properties", Ico::Glyph(0xe90f), Cmd::Props),
                item("Options", Ico::Glyph(0xe713), Cmd::Options),
            ],
        }
    }
    pub fn context_items(&self) -> Vec<Item> {
        let t = self.tab();
        let real = t.list.virt.is_empty();
        let fs = !t.loc.starts_with("::");
        if t.nsel == 0 {
            return vec![
                item("View", art(V_L), Cmd::None).sub(self.view_items()),
                item("Sort by", art(SORT), Cmd::None).sub(self.sort_items()),
                item("Group by", art(V_CONTENT), Cmd::None).sub(self.group_items()),
                sep(),
                item("Undo", art(UNDO), Cmd::Undo).when(!self.undo.is_empty()).hint("Ctrl+Z"),
                item("Paste", art(PASTE), Cmd::Paste).when(fs && self.can_paste).hint("Ctrl+V"),
                item("New", art(NEW), Cmd::None).when(fs).sub(self.new_items()),
                sep(),
                item("Properties", Ico::Glyph(0xe90f), Cmd::Props).hint("Alt+Enter"),
                item("Open in Terminal", Ico::Glyph(0xe756), Cmd::Terminal).when(fs),
                sep(),
                item("Show more options", Ico::Glyph(0xe8a7), Cmd::Classic).hint("Shift+F10"),
            ];
        }
        let i = t.sel.iter().position(|&s| s).unwrap_or(0);
        let dir = t.list.items[i].is_dir();
        let one = t.nsel == 1;
        let mut v = vec![Item {
            strip: vec![
                (art(CUT), "Cut", Cmd::Cut, true),
                (art(COPY), "Copy", Cmd::Copy, true),
                (art(RENAME), "Rename", Cmd::Rename, one && real),
                (art(SHARE), "Share", Cmd::Share, !dir),
                (art(DELETE), "Delete", Cmd::Delete, true),
            ],
            ..item("", Ico::None, Cmd::None)
        }];
        v.push(sep());
        v.push(item("Open", Ico::Glyph(if dir { 0xe838 } else { 0xe8e5 }), Cmd::Open).hint("Enter"));
        if dir {
            v.push(item("Open in new tab", Ico::Glyph(0xe8a7), Cmd::OpenTab));
            v.push(item("Open in new window", Ico::Glyph(0xe78b), Cmd::OpenWindow).when(one));
            v.push(item("Pin to Quick access", Ico::Glyph(0xe718), Cmd::Pin));
        } else {
            v.push(item("Open with...", Ico::Glyph(0xe7ac), Cmd::OpenWith).when(one));
        }
        v.push(item("Copy as path", Ico::Glyph(0xe8c8), Cmd::CopyPath).hint("Ctrl+Shift+C"));
        v.push(item("Properties", Ico::Glyph(0xe90f), Cmd::Props).hint("Alt+Enter"));
        if dir && fs {
            v.push(sep());
            v.push(item("Open in Terminal", Ico::Glyph(0xe756), Cmd::Terminal).when(one));
        }
        v.push(sep());
        v.push(item("Show more options", Ico::Glyph(0xe8a7), Cmd::Classic).hint("Shift+F10"));
        v
    }

    fn item_h(i: &Item, row: f32) -> f32 {
        if i.sep { 3.2 } else if i.strip.is_empty() { row } else { 40.0 }
    }
    fn menu_pads(items: &[Item]) -> (f32, f32) {
        let dots = items.iter().any(|i| i.dot || matches!(i.cmd, Cmd::Sort(_) | Cmd::Order(_) | Cmd::Group(_) | Cmd::View(_) | Cmd::NavPane));
        let icons = items.iter().any(|i| !matches!(i.ico, Ico::None));
        let x = if dots { 43.0 } else { 15.0 };
        (x, if icons { x + 28.0 } else { x })
    }
    /// Menu width and full height for these entries.
    pub fn menu_size(&self, items: &[Item], row: f32) -> (f32, f32) {
        let tx = Self::menu_pads(items).1;
        let mut w: f32 = 0.0;
        for i in items {
            let hint = if i.hint.is_empty() { 0.0 } else { self.g.width(i.hint, F::T12) + 32.0 };
            w = w.max(tx + self.g.width(&i.label, F::T14) + 18.0 + hint + if i.sub.is_empty() { 0.0 } else { 20.0 });
            w = w.max(i.strip.len() as f32 * 44.0 + 8.0);
        }
        (w.min(560.0), items.iter().map(|i| Self::item_h(i, row)).sum::<f32>() + 4.0)
    }
    pub fn menu_y(&self, m: &Menu, k: usize) -> f32 {
        2.0 - m.scroll + m.items[..k].iter().map(|i| Self::item_h(i, m.row)).sum::<f32>()
    }
    pub fn menu_hit(&self, m: &Menu, x: f32, y: f32) -> Option<(usize, usize)> {
        if x < 0.0 || x >= m.w {
            return None;
        }
        let mut at = 2.0 - m.scroll;
        for (k, i) in m.items.iter().enumerate() {
            let h = Self::item_h(i, m.row);
            if y >= at && y < at + h {
                let s = if i.strip.is_empty() { 0 } else { ((x - 4.0).max(0.0) / 44.0) as usize };
                return (!i.sep && s < i.strip.len().max(1)).then_some((k, s));
            }
            at += h;
        }
        None
    }
    fn ico(&self, i: &Ico, x: f32, y: f32, on: bool) {
        let (p, a) = (self.pal, if on { 1.0 } else { 0.4 });
        match *i {
            Ico::None => {}
            Ico::Glyph(g) => self.g.glyph(g, F::G16, x + 8.0, y + 8.0, fade(p.text2, a)),
            Ico::Path(n, c) => {
                self.g.path(n, x, y, fade(p.text2, a));
                self.g.path(c, x, y, fade(self.accent, a));
            }
            Ico::Sys(k) => self.g.icon(k, x, y, 16.0, a),
        }
    }
    pub fn draw_menu(&self, m: &Menu) {
        let (g, p) = (&self.g, self.pal);
        g.fill(r(0.0, 0.0, m.w + 2.0, m.h + 2.0), p.menu);
        let (ix, tx) = Self::menu_pads(&m.items);
        let mut y = 2.0 - m.scroll;
        for (k, i) in m.items.iter().enumerate() {
            let h = Self::item_h(i, m.row);
            let cy = y + h / 2.0;
            let hot = m.hot.filter(|q| q.0 == k);
            if i.sep {
                g.hline(0.0, cy, m.w, p.menu_line);
            } else if !i.strip.is_empty() {
                for (s, b) in i.strip.iter().enumerate() {
                    let q = r(4.0 + s as f32 * 44.0, y + 2.0, 40.0, 36.0);
                    if b.3 && hot.is_some_and(|q| q.1 == s) {
                        g.round(q, 4.0, p.hover);
                    }
                    self.ico(&b.0, q.x + 12.0, q.y + 10.0, b.3);
                }
            } else {
                if i.on && (hot.is_some() || m.open == Some(k)) {
                    g.round(r(4.0, y + 2.0, m.w - 8.0, h - 4.0), 4.0, p.hover);
                }
                if i.dot {
                    g.round(r(18.8, cy - 2.0, 4.0, 4.0), 2.0, p.text);
                }
                let c = if i.on { p.text } else { p.off };
                self.ico(&i.ico, ix, cy - 8.0, i.on);
                g.text(&i.label, F::T14, r(tx, y, m.w - tx - 8.0, h), c);
                if !i.hint.is_empty() {
                    let w = g.width(i.hint, F::T12);
                    g.text(i.hint, F::T12, r(m.w - w - 14.0, y, w + 4.0, h), if i.on { p.sub } else { p.off });
                }
                if !i.sub.is_empty() {
                    g.glyph(0xe974, F::G10, m.w - 20.0, cy, c);
                }
            }
            y += h;
        }
    }

    // ---------- names ----------

    fn ask(&self, loc: &str) {
        if !self.asked.borrow().contains(loc) {
            self.asked.borrow_mut().insert(loc.into());
            shell::load_info(self.tx.clone(), loc.into());
        }
    }
    pub fn title(&self, loc: &str) -> String {
        if let Some(n) = self.names.get(loc) {
            return n.0.clone();
        }
        self.ask(loc);
        match loc {
            shell::HOME => "Home".into(),
            shell::THIS_PC => "This PC".into(),
            _ if loc.starts_with("::") => String::new(),
            _ => loc.trim_end_matches('\\').rsplit('\\').next().unwrap_or(loc).into(),
        }
    }
    fn loc_icon(&self, loc: &str) -> i32 {
        self.names.get(loc).map_or_else(|| self.kinds.get(&shell::FOLDER).map_or(-1, |k| k.0), |n| n.1)
    }
    /// (label, location) for each breadcrumb.
    fn crumbs(&self, loc: &str) -> Vec<(String, String)> {
        if loc == shell::HOME || loc == shell::THIS_PC {
            return vec![(self.title(loc), loc.into())];
        }
        let mut v = vec![];
        let mut cur = Some(loc.to_string());
        while let Some(l) = cur {
            v.push((self.title(&l), l.clone()));
            cur = crate::parent(&l).filter(|_| l != shell::THIS_PC);
        }
        v.reverse();
        v
    }
    pub fn shown_name<'a>(&self, t: &'a Tab, i: usize) -> &'a [u16] {
        let n = t.list.name(i);
        let e = &t.list.items[i];
        if e.is_dir() || !t.list.virt.is_empty() {
            return n;
        }
        // Explorer never shows .lnk and .url, whatever the setting.
        if self.show_ext && !matches!(shell::kind_ext(e.kind).as_str(), "lnk" | "url") {
            return n;
        }
        match n.iter().rposition(|&c| c == b'.' as u16) {
            Some(d) if d > 0 => &n[..d],
            _ => n,
        }
    }

    // ---------- layout ----------

    fn is_home(&self) -> bool {
        self.tab().loc == shell::HOME && self.tab().query.is_empty()
    }
    fn files_x(&self) -> f32 {
        if self.nav_on { self.nav_w } else { 0.0 }
    }
    fn files(&self) -> R {
        let x = self.files_x();
        r(x, TOP, self.w - x - if self.details_on { PANE } else { 0.0 }, self.h - STATUS - TOP)
    }
    fn has_header(&self) -> bool {
        self.tab().view == View::Details && !self.is_home()
    }
    fn columns(&self) -> f32 {
        self.cols.iter().sum::<f32>() + if self.tab().query.is_empty() { 0.0 } else { 280.0 }
    }
    pub fn lay(&self) -> Lay {
        let t = self.tab();
        let mut vp = self.files();
        let n = t.order.len();
        let g = &self.g;
        if self.is_home() {
            let split = t.list.split.min(n);
            let cols = ((vp.w - 90.0) / 284.0).floor().max(1.0) as usize;
            let mut grps = vec![];
            let mut y = 47.6;
            if split > 0 {
                grps.push(Grp { head: 24.8, y, x: 74.4, start: 0, end: split, cols, rows: 1, cw: g.px(284.0), ch: g.px(60.6), iw: g.px(276.0), ih: g.px(58.0) });
                y += split.div_ceil(cols) as f32 * g.px(60.6);
            }
            let head = y + 28.8;
            y += 114.4;
            let (from, n) = if self.favs { (split, t.list.favs.min(n)) } else { (t.list.favs.min(n), n) };
            if n > from {
                grps.push(Grp { head, y, x: 74.4, start: from, end: n, cols: 1, rows: 1, cw: vp.w - 90.0, ch: g.px(44.8), iw: vp.w - 106.0, ih: g.px(42.4) });
                y += (n - from) as f32 * g.px(44.8);
            }
            return Lay { vp, grps, total: y + 12.0, horiz: false };
        }
        if self.has_header() {
            vp.y += HEAD;
            vp.h -= HEAD;
        }
        let row = if self.compact { 24.0 } else { 29.6 };
        let x = 14.4;
        let inner = vp.w - x - 17.0;
        let icons = |s: f32, w: f32, lines: f32| (w, s + lines * 16.0 + 14.0, w - 4.0, s + lines * 16.0 + 10.0);
        let (cw, ch, iw, ih) = match t.view {
            View::Details => (inner, row, (self.columns() + 5.6).min(inner), g.px(24.8).min(row)),
            View::Content => (inner, 56.0, inner, 54.4),
            View::S | View::List => (248.0, row, 240.0, g.px(24.8).min(row)),
            View::Tiles => (264.0, 64.0, 258.0, 60.0),
            View::M => icons(48.0, 100.0, 2.0),
            View::L => icons(96.0, 124.0, 2.0),
            View::XL => icons(256.0, 276.0, 2.0),
        };
        let (cw, ch, iw, ih) = (g.px(cw), g.px(ch), g.px(iw), g.px(ih));
        let horiz = t.view == View::List && t.groups.is_empty();
        let single = matches!(t.view, View::Details | View::Content);
        let cols = if single { 1 } else { (inner / cw).floor().max(1.0) as usize };
        let mut y = 6.4;
        let mut grps = vec![];
        if n > 0 && horiz {
            let rows = ((vp.h - 22.0) / ch).floor().max(1.0) as usize;
            grps.push(Grp { head: 0.0, y, x, start: 0, end: n, cols: 1, rows, cw, ch, iw, ih });
            return Lay { vp, grps, total: n.div_ceil(rows) as f32 * cw + 2.0 * x, horiz };
        }
        if n > 0 && t.groups.is_empty() {
            grps.push(Grp { head: 0.0, y, x, start: 0, end: n, cols, rows: 1, cw, ch, iw, ih });
            y += n.div_ceil(cols) as f32 * ch;
        }
        for q in &t.groups {
            grps.push(Grp { head: y + 10.4, y: y + 24.0, x, start: q.start, end: q.end, cols, rows: 1, cw, ch, iw, ih });
            y += 24.0 + (q.end - q.start).div_ceil(cols) as f32 * ch + 8.0;
        }
        Lay { vp, grps, total: y + 6.4, horiz: false }
    }
    pub fn nav_extent(&self) -> (f32, f32) {
        let seps = self.nav.windows(2).filter(|w| w[0].section != w[1].section).count();
        (self.h - STATUS - TOP, 12.8 + (self.nav.len() + seps) as f32 * 32.0)
    }
    /// Where a drop at this point would land.
    pub fn drop_loc(&self, x: f32, y: f32) -> Option<String> {
        let t = self.tab();
        let l = match self.hit(x, y) {
            Hit::Files => match self.lay().at(x, y, t.scroll).map(|p| t.order[p] as usize) {
                Some(i) if t.list.items[i].is_dir() || matches!(shell::kind_ext(t.list.items[i].kind).as_str(), "exe" | "zip" | "lnk") => t.list.path(i),
                _ => t.loc.clone(),
            },
            Hit::Nav(i) => self.nav[i].path.clone(),
            Hit::Crumb(l) => l,
            Hit::Tab(i) => self.tabs[i].loc.clone(),
            _ => return None,
        };
        (!l.starts_with("::")).then_some(l)
    }
    pub fn fit_column(&mut self, c: usize) {
        let l = self.lay();
        let t = self.tab();
        let mut w: f32 = 40.0;
        for p in l.visible(t.scroll).into_iter().flatten() {
            let i = t.order[p] as usize;
            let s = self.cell_text(t, i, c);
            w = w.max(self.g.width(&s, F::L12) + if c == 0 { 32.0 } else { 14.0 });
        }
        self.cols[c] = w;
        self.redraw();
    }
    fn cell_text(&self, t: &Tab, i: usize, c: usize) -> String {
        let e = &t.list.items[i];
        match c {
            0 => String::from_utf16_lossy(self.shown_name(t, i)),
            1 => shell::date(e.time),
            2 => self.type_of(t, i),
            _ if e.is_dir() => String::new(),
            _ => shell::size_kb(e.size),
        }
    }
    fn type_of(&self, t: &Tab, i: usize) -> String {
        let e = &t.list.items[i];
        if !t.list.virt.is_empty() {
            return t.list.virt[e.dir as usize].kind.clone();
        }
        self.kinds.get(&e.kind).map(|k| k.1.clone()).unwrap_or_default()
    }

    // ---------- frame ----------

    fn zone(&self, q: R, h: Hit) {
        self.regions.borrow_mut().push((q, h));
    }
    /// Button background for the current pointer state; also registers the hit area.
    fn button(&self, q: R, rad: f32, h: Hit, on: bool) {
        if on {
            if self.down == h && self.hover == h {
                self.g.round(q, rad, self.pal.press);
            } else if self.hover == h && self.down == Hit::None {
                self.g.round(q, rad, self.pal.hover);
            }
            self.zone(q, h);
        }
    }
    pub fn render(&self) {
        let (g, p) = (&self.g, self.pal);
        // Everything below the tab strip is ours; the strip itself doubles as the title bar.
        self.zone(r(0.0, BAR, self.w, self.h), Hit::NavEmpty);
        g.fill(r(0.0, BAR, self.w, 48.0), p.chrome);
        g.fill(r(0.0, 88.8, self.w, self.h), p.body);
        self.draw_tabs();
        self.draw_address();
        self.draw_bar();
        g.hline(0.0, 88.8, self.w, p.line);
        g.hline(0.0, 135.2, self.w, p.line);
        if self.nav_on {
            self.draw_nav();
        }
        self.draw_files();
        if self.details_on {
            self.draw_details();
        }
        self.draw_status();
        self.draw_jobs();
    }
    fn draw_tabs(&self) {
        let (g, p) = (&self.g, self.pal);
        let n = self.tabs.len() as f32;
        let w = ((self.w - 8.8 - 48.0 - 150.0) / n).clamp(40.0, 240.0);
        for (i, t) in self.tabs.iter().enumerate() {
            let q = r(8.8 + i as f32 * w, 8.8, w, 32.0);
            let on = i == self.cur;
            if on {
                g.tab(q, 7.0, p.chrome);
            } else {
                if matches!(self.hover, Hit::Tab(k) | Hit::TabClose(k) if k == i) {
                    g.round(r(q.x + 2.0, q.y, q.w - 4.0, 28.0), 6.0, p.hover);
                }
                if i + 1 != self.cur && i + 1 < self.tabs.len() || i + 1 == self.tabs.len() {
                    g.vline(q.right(), q.y + 8.0, 14.0, p.line);
                }
            }
            self.zone(q, Hit::Tab(i));
            g.icon(self.loc_icon(&t.loc), q.x + 8.0, q.y + 8.0, 16.0, 1.0);
            g.text(&self.title(&t.loc), if on { F::T12B } else { F::T12 }, r(q.x + 33.6, q.y, w - 33.6 - 36.0, 32.0), if on { p.text } else { p.sub });
            if on || w > 90.0 {
                let c = r(q.right() - 36.0, q.y + 4.0, 32.0, 24.0);
                self.button(c, 4.0, Hit::TabClose(i), true);
                g.glyph(0xe711, F::G12, c.x + 16.2, c.y + 12.0, p.text);
            }
        }
        let x = 8.8 + n * w + 7.2;
        self.button(r(x, 13.6, 32.0, 24.0), 4.0, Hit::NewTab, true);
        g.glyph(0xe710, F::G12, x + 16.0, 25.6, p.text);
        // Caption buttons
        let c = if self.active { p.text } else { p.off };
        for (k, h) in [Hit::Close, Hit::Max, Hit::Min].into_iter().enumerate() {
            let q = r(self.w - 47.2 * (k + 1) as f32, 0.0, 47.2, 30.4);
            let hot = self.hover == h;
            if hot {
                g.fill(q, if h == Hit::Close { 0xffc42b1c } else { p.hover });
            }
            let c = if hot && h == Hit::Close { 0xffffffff } else { c };
            // One-pixel strokes, thinner than the font's own glyphs at this size.
            match h {
                Hit::Close => g.path(CROSS, self.w - 28.8, 10.4, c),
                Hit::Min => g.hline(self.w - 122.4, 14.4, 9.6, c),
                _ if self.maxed => g.glyph(0xe923, F::G10, q.x + 23.4, 15.2, c),
                _ => g.frame(r(self.w - 76.0, 10.4, 9.6, 9.6), 1.6, c),
            }
            self.zone(q, h);
        }
    }
    fn draw_address(&self) {
        let (g, p, t) = (&self.g, self.pal, self.tab());
        let cy = 64.8;
        for (k, (c, ic, on)) in [
            (Cmd::Back, 0xe72b, !t.back.is_empty()),
            (Cmd::Forward, 0xe72a, !t.fwd.is_empty()),
            (Cmd::Up, 0xe74a, crate::parent(&t.loc).is_some()),
            (Cmd::Refresh, 0xe72c, true),
        ]
        .into_iter()
        .enumerate()
        {
            let x = 27.6 + 48.0 * k as f32;
            self.button(r(x - 16.0, cy - 16.0, 32.0, 32.0), 4.0, Hit::Cmd(c), on);
            g.glyph(ic, F::G12, x, cy, if on { p.text } else { p.off });
        }
        let sw = 253.6f32.min(self.w * 0.24);
        let sx = self.w - 11.2 - sw;
        let a = r(201.6, 48.8, (sx - 8.0 - 201.6).max(60.0), 32.0);
        let e = self.edit.as_ref();
        self.zone(a, Hit::Address);
        if let Some(e) = e.filter(|e| e.kind == EditKind::Address) {
            self.draw_field(a, true);
            self.draw_edit(e, r(a.x + 10.0, a.y, a.w - 20.0, a.h), p.text);
        } else {
            self.draw_field(a, false);
            if t.loc == shell::HOME {
                g.glyph(0xe80f, F::G16, a.x + 21.6, cy, p.text);
            } else {
                g.path(MONITOR, a.x + 13.6, cy - 8.0, p.text2);
            }
            let v = self.crumbs(&t.loc);
            let ws: Vec<f32> = v.iter().map(|c| g.width(&c.0, F::T14)).collect();
            let need = |s: usize| ws[s..].iter().map(|w| w + 40.8).sum::<f32>();
            let room = a.w - 80.0;
            let first = (0..v.len()).find(|&s| need(s) < room).unwrap_or(v.len() - 1);
            let mut x = a.x + 64.8;
            let chevron = |x: f32, loc: &str| {
                let q = r(x, a.y + 4.0, 24.0, 24.0);
                self.button(q, 4.0, Hit::Chevron(loc.into()), true);
                let open = self.down == Hit::Chevron(loc.into());
                g.glyph(if open { 0xe972 } else { 0xe974 }, F::G12, q.x + 12.0, cy, p.text);
            };
            let up = if first > 0 { v[first - 1].1.clone() } else { shell::THIS_PC.into() };
            chevron(x - 24.8, &up);
            for (k, (name, loc)) in v.iter().enumerate().skip(first) {
                let w = ws[k].min(room - 40.0);
                let q = r(x, a.y + 4.0, w + 17.6, 24.0);
                self.button(q, 4.0, Hit::Crumb(loc.clone()), true);
                g.text(name, F::T14, r(x + 8.8, a.y - 0.8, w + 2.0, 32.0), p.text);
                x = q.right();
                if t.loc != shell::HOME {
                    chevron(x, loc);
                    x += 24.0;
                }
            }
        }
        let s = r(sx, 48.8, sw, 32.0);
        self.zone(s, Hit::Search);
        let on = e.filter(|e| e.kind == EditKind::Search);
        self.draw_field(s, on.is_some());
        let tr = r(s.x + 14.4, s.y, s.w - 50.0, s.h);
        match on {
            Some(e) => {
                if e.text.is_empty() {
                    g.text(&format!("Search {}", self.title(&t.loc)), F::T14, tr, p.off);
                }
                self.draw_edit(e, tr, p.text);
            }
            None if !t.query.is_empty() => g.text(&t.query, F::T14, tr, p.text),
            None => g.text(&format!("Search {}", self.title(&t.loc)), F::T14, tr, p.sub),
        }
        self.button(r(s.right() - 36.0, s.y + 5.2, 29.6, 21.6), 4.0, Hit::SearchGo, true);
        g.glyph(0xe721, F::G12, s.right() - 20.8, cy, p.text);
    }
    fn draw_field(&self, q: R, focus: bool) {
        let (g, p) = (&self.g, self.pal);
        if focus {
            g.round(q, 4.0, p.input);
            g.frame(q, 4.0, p.line);
            g.fill(r(q.x + 2.0, q.bottom() - 2.0, q.w - 4.0, 2.0), self.accent);
        } else {
            g.round(q, 4.0, p.field);
        }
    }
    fn draw_edit(&self, e: &Edit, q: R, c: u32) {
        let (g, f) = (&self.g, edit_font(e.kind));
        e.rect.set(q);
        let x = g.caret_x(&e.text, f, e.caret);
        let mut s = e.scroll.get();
        s = s.min(x).max(x - q.w + 2.0).max(0.0);
        e.scroll.set(s);
        g.clip(q);
        let mid = q.y + q.h / 2.0;
        if e.caret != e.anchor {
            let y = g.caret_x(&e.text, f, e.anchor);
            g.fill(r(q.x - s + x.min(y), mid - 9.0, (x - y).abs(), 18.0), fade(self.accent, 0.55));
        }
        g.text16(&e.text, f, r(q.x - s, q.y, 100000.0, q.h), c);
        if e.blink {
            g.vline(q.x - s + x, mid - 8.0, 16.0, c);
        }
        g.unclip();
    }
    fn draw_bar(&self) {
        let (g, p, t) = (&self.g, self.pal, self.tab());
        let cy = 113.6;
        let fs = !t.loc.starts_with("::");
        let some = t.nsel > 0;
        let real = t.list.virt.is_empty();
        let label = |x: f32, w: f32, tx: f32, name: &str, a: Art, c: Cmd, on: bool| {
            self.button(r(x, cy - 16.0, w, 32.0), 4.0, Hit::Cmd(c), on);
            self.ico(&art(a), tx - 24.0, cy - 8.0, on);
            g.text(name, F::T12, r(tx, cy - 16.0, w, 32.0), if on { p.text } else { p.off });
        };
        let arrow = |x: f32, on: bool| g.glyph(0xe972, F::G8, x, cy + 0.4, if on { p.sub } else { p.off });
        label(10.4, 78.0, 42.4, "New", NEW, Cmd::MenuNew, fs);
        arrow(76.0, fs);
        for x in [96.0, 388.8, 572.0] {
            g.vline(x, cy - 16.0, 32.0, p.nav_line);
        }
        let file = t.sel.iter().position(|&s| s).is_some_and(|i| !t.list.items[i].is_dir());
        for (k, (a, c, on)) in [
            (CUT, Cmd::Cut, some),
            (COPY, Cmd::Copy, some),
            (PASTE, Cmd::Paste, fs && self.can_paste),
            (RENAME, Cmd::Rename, t.nsel == 1 && real),
            (SHARE, Cmd::Share, some && file),
            (DELETE, Cmd::Delete, some),
        ]
        .into_iter()
        .enumerate()
        {
            let x = 122.4 + 48.0 * k as f32;
            self.button(r(x - 20.0, cy - 16.0, 40.0, 32.0), 4.0, Hit::Cmd(c), on);
            self.ico(&art(a), x - 8.0, cy - 8.0, on);
        }
        let home = self.is_home();
        label(397.6, 75.2, 429.6, "Sort", SORT, Cmd::MenuSort, !home);
        arrow(460.8, !home);
        label(484.0, 79.2, 516.0, "View", view_art(if home { View::Tiles } else { t.view }), Cmd::MenuView, true);
        arrow(551.2, true);
        self.button(r(577.0, cy - 16.0, 40.0, 32.0), 4.0, Hit::Cmd(Cmd::MenuMore), true);
        g.glyph(0xe712, F::G20, 597.4, cy, p.text);
        if self.w > 740.0 {
            let x = self.w - 95.2;
            if self.details_on {
                g.round(r(x + 3.0, cy - 16.0, 80.0, 32.0), 4.0, p.hover);
            }
            label(x + 3.0, 80.0, x + 36.0, "Details", PANEL, Cmd::DetailsPane, true);
        }
    }
    fn nav_current(&self) -> Option<usize> {
        let loc = &self.tab().loc;
        if let Some(i) = self.nav.iter().position(|n| n.path.eq_ignore_ascii_case(loc)) {
            return Some(i);
        }
        // Otherwise the deepest visible ancestor in the tree.
        let inside = |n: &&shell::NavItem| n.path == shell::THIS_PC && !loc.starts_with(['\\', ':']) || loc.to_lowercase().starts_with(&(n.path.trim_end_matches('\\').to_lowercase() + "\\"));
        let best = self.nav.iter().filter(|n| n.section != 1).filter(inside).max_by_key(|n| if n.path == shell::THIS_PC { 0 } else { n.path.len() })?;
        self.nav.iter().position(|n| std::ptr::eq(n, best))
    }
    fn pin(&self, x: f32, y: f32) {
        self.g.glyph(0xe841, F::G10, x + 0.8, y, self.pal.pin);
        self.g.path(NEEDLE, x - 4.0, y + 2.0, self.pal.pin);
    }
    fn draw_nav(&self) {
        let (g, p) = (&self.g, self.pal);
        let (page, total) = self.nav_extent();
        let vp = r(2.4, TOP, self.nav_w - 6.4, page);
        let bar = total > page;
        let right = vp.right() - if bar { 17.6 } else { 0.0 };
        self.zone(r(0.0, TOP, self.nav_w, page), Hit::NavEmpty);
        g.clip(vp);
        let cur = self.nav_current();
        let mut y = TOP + 6.4 - self.nav_scroll.min((total - page).max(0.0));
        for (i, n) in self.nav.iter().enumerate() {
            if i > 0 && self.nav[i - 1].section != n.section {
                g.hline(9.6, y + 16.0, right - 16.8, p.nav_line);
                y += 32.0;
            }
            let q = r(vp.x, y, right - vp.x, 32.0);
            y += 32.0;
            if q.bottom() < TOP || q.y > TOP + page {
                continue;
            }
            let drop = self.drop_hi.as_deref() == Some(&n.path);
            if cur == Some(i) || drop {
                g.fill(q, p.nav_sel);
            } else if self.hover == Hit::Nav(i) || self.hover == Hit::NavArrow(i) {
                g.fill(q, p.split);
            }
            self.zone(q, Hit::Nav(i));
            let dx = n.depth as f32 * 12.0;
            let cy = q.y + 16.0;
            if n.expandable && n.section != 1 {
                let c = r(8.0 + dx, q.y + 4.0, 20.0, 24.0);
                g.glyph(if n.open { 0xe972 } else { 0xe974 }, F::G12, 17.6 + dx, cy, if self.hover == Hit::NavArrow(i) { p.text } else { p.text2 });
                self.zone(c, Hit::NavArrow(i));
            }
            let ic = if n.icon >= 0 { n.icon } else { self.kinds.get(&shell::FOLDER).map_or(-1, |k| k.0) };
            g.icon(ic, 34.4 + dx, cy - 8.0, 16.0, 1.0);
            let tx = 54.4 + dx;
            g.text_cut(&n.name, F::L12, r(tx, q.y, right - tx - if n.pinned { 20.0 } else { 0.0 }, 32.0), p.text);
            if n.pinned {
                self.pin(right - 8.8, cy);
            }
        }
        g.unclip();
        if bar {
            self.scrollbar(r(right, TOP, 17.6, page), page, total, self.nav_scroll, false, Hit::NavBar);
        }
        let sx = self.nav_w - 2.4;
        g.vline(sx, TOP, page, p.split);
        self.zone(r(self.nav_w - 5.6, TOP, 6.4, page), Hit::NavSplit);
    }
    fn scrollbar(&self, q: R, page: f32, total: f32, scroll: f32, horiz: bool, h: Hit) {
        let hot = self.hover == h || self.down == h;
        // Leave room for the arrow buttons at both ends, like the system scrollbar.
        let q = if horiz { r(q.x + 16.0, q.y, q.w - 32.0, q.h) } else { r(q.x, q.y + 16.0, q.w, q.h - 32.0) };
        let len = if horiz { q.w } else { q.h };
        let k = len / total;
        let n = (page * k).max(24.0);
        let at = scroll / (total - page).max(1.0) * (len - n);
        let t = if hot { 6.0 } else { 2.0 };
        let b = if horiz { r(q.x + at, q.bottom() - 9.0 - t / 2.0, n, t) } else { r(q.x + 9.0 - t / 2.0, q.y + at, t, n) };
        self.g.round(b, t / 2.0, self.pal.thumb);
        self.zone(q, h);
    }

    // ---------- files ----------

    fn icon_of(&self, t: &Tab, i: usize) -> i32 {
        let e = &t.list.items[i];
        if !t.list.virt.is_empty() {
            return t.list.virt[e.dir as usize].icon;
        }
        let base = self.kinds.get(&e.kind).map(|k| k.0);
        if base.is_none() {
            self.wants.borrow_mut().push(Req::Kind(e.kind));
        }
        // Read-only or system folders can carry their own icon in desktop.ini.
        let own = if e.is_dir() { e.attr & 5 != 0 } else { shell::own_icon(&shell::kind_ext(e.kind)) };
        if own {
            let key = self.path_key(t, i, 0);
            match self.icons.get(&key) {
                Some(&k) => return k,
                None => self.wants.borrow_mut().push(Req::Icon(key, t.list.path(i))),
            }
        }
        base.unwrap_or(-1)
    }
    fn path_key(&self, t: &Tab, i: usize, salt: u64) -> u64 {
        let e = &t.list.items[i];
        let d: Vec<u16> = if t.list.virt.is_empty() { t.list.dirs[e.dir as usize].encode_utf16().collect() } else { t.list.virt[e.dir as usize].path.encode_utf16().collect() };
        hash(&[&d, t.list.name(i)], salt)
    }
    /// Thumbnail if there is one, otherwise the icon.
    fn picture(&self, t: &Tab, i: usize, q: R, alpha: f32) {
        let e = &t.list.items[i];
        let px = (q.w * self.scale).round();
        let key = self.path_key(t, i, e.time ^ (px as u64) << 48);
        match self.g.thumb(key, q, alpha) {
            Some(true) => {}
            done => {
                if done.is_none() {
                    self.wants.borrow_mut().push(Req::Thumb(key, t.list.path(i), px as i32));
                }
                self.g.icon(self.icon_of(t, i), q.x, q.y, q.w, alpha);
            }
        }
    }
    fn draw_files(&self) {
        let (g, p, t) = (&self.g, self.pal, self.tab());
        let area = self.files();
        self.zone(area, Hit::Files);
        let l = self.lay();
        let scroll = t.scroll;
        let home = self.is_home();
        g.clip(l.vp);
        if home {
            self.home_heads(&l);
        } else {
            for (q, w) in t.groups.iter().zip(&l.grps) {
                g.text(&q.name, F::L12, r(l.vp.x + 20.0, l.vp.y + w.head - scroll - 10.0, l.vp.w, 20.0), p.text);
            }
        }
        for range in l.visible(scroll) {
            for pos in range {
                self.draw_item(t, pos, l.rect(pos, scroll), home);
            }
        }
        if let Some(m) = self.marquee {
            g.fill(m, fade(self.accent, 0.25));
            g.frame(m, 0.0, self.accent);
        }
        g.unclip();
        let note = match (&t.err, t.order.is_empty()) {
            (Some(e), _) => Some(e.as_str()),
            (_, true) if t.busy && !t.query.is_empty() => Some("Working on it..."),
            (_, true) if t.busy => None,
            (_, true) if !t.query.is_empty() => Some("No items match your search."),
            (_, true) => Some("This folder is empty."),
            _ => None,
        };
        if let Some(n) = note {
            let w = g.width(n, F::L12).min(area.w - 20.0);
            g.text(n, F::L12, r(area.x + (area.w - w) / 2.0, l.vp.y + 12.0, w + 2.0, 20.0), p.text2);
        }
        if self.has_header() {
            self.draw_header(area);
        }
        if l.max_scroll() > 0.0 {
            if l.horiz {
                self.scrollbar(r(l.vp.x, l.vp.bottom() - 16.8, l.vp.w, 16.8), l.vp.w, l.total, scroll, true, Hit::ListBar);
            } else {
                self.scrollbar(r(l.vp.right() - 16.8, l.vp.y, 16.8, l.vp.h), l.vp.h, l.total, scroll, false, Hit::ListBar);
            }
        }
    }
    fn draw_header(&self, a: R) {
        let (g, p, t) = (&self.g, self.pal, self.tab());
        let mut x = a.x + 24.0;
        let folder = !t.query.is_empty();
        for i in 0..4 + folder as usize {
            let w = self.cols.get(i).copied().unwrap_or(280.0);
            let q = r(x, a.y, w, HEAD);
            if i < 4 {
                if self.hover == Hit::Header(i) {
                    g.fill(q, p.row_hover);
                }
                self.zone(q, Hit::Header(i));
                if t.by == COLS[i] {
                    g.glyph(if t.desc { 0xe972 } else { 0xe971 }, F::G8, x + w / 2.0, a.y + 2.4, p.text2);
                }
            }
            g.text(COLS.get(i).map_or("Folder", |&c| col_name(c)), F::L12, r(x + 5.6, a.y - 0.4, w - 8.0, HEAD), p.text2);
            x += w;
            g.vline(x - 0.8, a.y, HEAD, p.head_line);
            if i < 4 {
                self.zone(r(x - 4.0, a.y, 8.0, HEAD), Hit::HeaderSplit(i));
            }
        }
    }
    fn home_heads(&self, l: &Lay) {
        let (g, p, t) = (&self.g, self.pal, self.tab());
        let (x, y) = (l.vp.x, l.vp.y - t.scroll);
        if t.list.split > 0 {
            g.glyph(0xe972, F::G12, x + 32.4, y + 24.8, p.text);
            g.text("Quick access", F::T14B, r(x + 58.4, y + 8.8, 200.0, 32.0), p.text);
        } else if t.busy {
            return;
        }
        let rows = l.grps.first().filter(|_| t.list.split > 0).map_or(0.0, |q| self.g.px(60.6) * l.rows(q) as f32);
        let h = y + 47.6 + rows + 28.8;
        g.glyph(0xe972, F::G12, x + 32.4, h, p.text);
        for (at, w, name, ic, f) in [(58.4, 90.4, "Recent", 0xe823, false), (156.8, 103.2, "Favorites", 0xe734, true)] {
            let q = r(x + at, h - 15.6, w, 31.2);
            let on = self.favs == f;
            g.round(q, 15.6, if on { self.accent } else if self.hover == Hit::Fav(f) { p.nav_sel } else { p.split });
            let c = if on { p.on_accent } else { p.text };
            g.glyph(ic, F::G16, q.x + 20.0, h, c);
            g.text(name, F::T14, r(q.x + 36.0, h - 16.0, w, 32.0), c);
            self.zone(q, Hit::Fav(f));
        }
        if self.favs && t.list.favs == t.list.split {
            g.text("After you've favorited some files, we'll show them here.", F::L12, r(x + 90.4, h + 30.0, 400.0, 24.0), p.text2);
            return;
        }
        for (at, s) in [(90.4, "Name"), (476.0, "Date accessed"), (704.0, "Activity")] {
            if at < l.vp.w - 60.0 {
                g.text(s, F::T14, r(x + at, h + 35.2, 200.0, 32.0), p.text);
            }
        }
    }
    fn draw_item(&self, t: &Tab, pos: usize, q: R, home: bool) {
        let (g, p) = (&self.g, self.pal);
        let i = t.order[pos] as usize;
        let e = &t.list.items[i];
        let sel = t.sel[i];
        let hot = self.hot == Some(pos);
        let drop = self.drop_hi.as_ref().is_some_and(|d| e.is_dir() && *d == t.list.path(i));
        if sel || drop {
            g.fill(q, if hot { fade(p.sel, 1.0) } else { p.sel });
            g.frame(q, 0.0, if t.focus == pos { self.accent } else { p.sel_edge });
        } else if hot {
            g.fill(q, p.row_hover);
        } else if t.focus == pos {
            g.frame(q, 0.0, p.off);
        }
        let dim = !self.cut.is_empty() && self.cut.contains(&t.list.path(i)) || e.attr & 2 != 0;
        let a = if dim { 0.5 } else { 1.0 };
        let (c1, c2) = (fade(p.text, a), fade(p.text2, a));
        let name = self.shown_name(t, i);
        let edit = self.edit.as_ref().filter(|e| e.kind == EditKind::Rename(i));
        let label = |f: F, b: R| match edit {
            Some(e) => {
                let b = if f == F::L12C { r(b.x, b.y, b.w, 22.0) } else { r(b.x - 3.0, b.y + b.h / 2.0 - 11.0, b.w, 22.0) };
                g.fill(b, p.input);
                g.frame(b, 0.0, self.accent);
                self.draw_edit(e, r(b.x + 4.0, b.y, b.w - 8.0, b.h), p.text);
            }
            None => g.text16(name, f, b, c1),
        };
        let line = |s: &str, y: f32, x: f32, c: u32| g.text(s, F::L12, r(x, y, q.right() - x - 4.0, 16.0), c);
        if home {
            let v = &t.list.virt[e.dir as usize];
            let mid = q.y + q.h / 2.0;
            let small = |s: &str, y: f32, c: u32| g.text(s, F::T12, r(q.x + 75.2, y, q.w - 80.0, 16.0), c);
            if pos < t.list.split {
                g.icon(v.icon, q.x + 16.0, mid - 24.0, 48.0, a);
                let top = mid - 24.0;
                small(&String::from_utf16_lossy(name), top, c1);
                // Cloud folders show the account name.
                let cloud = self.nav.iter().find(|n| n.section == 0 && n.path == v.path);
                small(cloud.map_or(&v.sub, |n| &n.name), top + 16.0, p.sub);
                if v.pinned {
                    self.pin(q.x + 84.8, top + 40.4);
                }
            } else {
                let b = r(q.x + 16.0, mid - 16.0, 32.0, 32.0);
                if crate::is_media(&v.path.rsplit('.').next().unwrap_or("").to_lowercase()) {
                    self.picture(t, i, b, a);
                } else {
                    g.icon(v.icon, b.x, b.y, b.w, a);
                }
                let w = 330.0;
                g.text16(name, F::T12, r(q.x + 60.8, mid - 16.4, w, 16.0), c1);
                g.text(&v.sub, F::T12, r(q.x + 60.8, mid - 0.4, w, 16.0), p.sub);
                g.text(&shell::date(e.time), F::T12, r(q.x + 401.6, q.y, 200.0, q.h), p.text2);
            }
            return;
        }
        match t.view {
            View::Details => {
                let left = q.x - 14.4;
                g.icon(self.icon_of(t, i), left + 18.4, q.y + (q.h - 16.0) / 2.0 - 0.5, 16.0, a);
                let mut x = left + 24.0;
                label(F::N12, r(left + 38.4, q.y, self.cols[0] - 18.0, q.h));
                x += self.cols[0];
                for c in 1..4 {
                    let w = self.cols[c];
                    if x + w > self.files().right() {
                        break;
                    }
                    let s = self.cell_text(t, i, c);
                    g.text(&s, if c == 3 { F::L12R } else { F::L12 }, r(x + 5.6, q.y + 0.8, w - 11.0, q.h), c2);
                    x += w;
                }
                if !t.query.is_empty() {
                    g.text(&t.list.dirs[e.dir as usize], F::L12, r(x + 5.6, q.y + 0.8, q.right() - x - 5.0, q.h), c2);
                }
            }
            View::S | View::List => {
                g.icon(self.icon_of(t, i), q.x + 4.0, q.y + (q.h - 16.0) / 2.0, 16.0, a);
                label(F::N12, r(q.x + 24.0, q.y + 0.8, q.w - 28.0, q.h));
            }
            View::Tiles => {
                self.picture(t, i, r(q.x + 6.0, q.y + 6.0, 48.0, 48.0), a);
                let x = q.x + 62.0;
                let drive = if t.loc == shell::THIS_PC { self.space_of(&t.list.path(i)).filter(|s| s.1 > 0) } else { None };
                label(F::N12, r(x, q.y + if drive.is_some() { 4.0 } else { 8.0 }, q.w - 68.0, 16.0));
                match drive {
                    Some((free, total)) => {
                        let used = 1.0 - free as f32 / total as f32;
                        let b = r(x, q.y + 24.0, q.w - 74.0, 12.0);
                        g.fill(b, p.nav_sel);
                        g.fill(r(b.x, b.y, b.w * used, b.h), if used > 0.9 { 0xffda2626 } else { self.accent });
                        line(&format!("{} free of {}", shell::size_short(free), shell::size_short(total)), q.y + 39.0, x, c2);
                    }
                    None => {
                        line(&self.type_of(t, i), q.y + 24.0, x, fade(p.sub, a));
                        if !e.is_dir() {
                            line(&shell::size_short(e.size), q.y + 40.0, x, fade(p.sub, a));
                        }
                    }
                }
            }
            View::Content => {
                self.picture(t, i, r(q.x + 6.0, q.y + 11.0, 32.0, 32.0), a);
                label(F::N12, r(q.x + 48.0, q.y + 10.0, q.w * 0.5, 16.0));
                g.text(&self.type_of(t, i), F::L12, r(q.x + 48.0, q.y + 28.0, q.w * 0.5, 16.0), fade(p.sub, a));
                let x = q.x + 60.0 + q.w * 0.5;
                line(&format!("Date modified: {}", shell::date(e.time)), q.y + 10.0, x, c2);
                if !e.is_dir() {
                    line(&format!("Size: {}", shell::size_short(e.size)), q.y + 28.0, x, c2);
                }
            }
            View::M | View::L | View::XL => {
                let s = [256.0, 96.0, 48.0][VIEWS.iter().position(|&v| v == t.view).unwrap()];
                self.picture(t, i, r(q.x + (q.w - s) / 2.0, q.y + 4.0, s, s), a);
                label(F::L12C, r(q.x + 4.0, q.y + s + 7.0, q.w - 8.0, 32.0));
            }
        }
    }
    fn draw_details(&self) {
        let (g, p, t) = (&self.g, self.pal, self.tab());
        let q = r(self.w - PANE, TOP, PANE, self.h - STATUS - TOP);
        self.zone(q, Hit::NavEmpty);
        g.fill(q, p.body);
        g.vline(q.x, q.y, q.h, p.split);
        g.clip(q);
        let x = q.x + 20.0;
        let w = q.w - 40.0;
        let mut y = q.y + 20.0;
        if t.nsel == 1 {
            let i = t.sel.iter().position(|&s| s).unwrap();
            let e = &t.list.items[i];
            self.picture(t, i, r(q.x + (q.w - 128.0) / 2.0, y, 128.0, 128.0), 1.0);
            y += 144.0;
            let name = t.list.name_str(i);
            let h = g.measure(&name, F::L12W, w).1;
            g.text(&name, F::L12W, r(x, y, w, h + 2.0), p.text);
            y += h + 20.0;
            g.text("Details", F::T14B, r(x, y, w, 20.0), p.text);
            y += 30.0;
            let path = t.list.path(i);
            let dir = path.rsplit_once('\\').map_or("", |d| d.0).to_string();
            let mut rows = vec![("Type", self.type_of(t, i))];
            if !e.is_dir() {
                self.stop_sizing(1);
                rows.push(("Size", shell::size_short(e.size)));
            } else if path.len() > 3 && !path.starts_with("::") {
                self.want_size(1, &path);
                if let Some(s) = self.sizes.get(&path) {
                    rows.push(("Size", size_text(s)));
                    rows.push(("Contains", contents_text(s)));
                }
            }
            rows.push(("File location", dir));
            rows.push(("Date modified", shell::date(e.time)));
            for (k, v) in rows.into_iter().filter(|r| !r.1.is_empty()) {
                g.text(k, F::L12, r(x, y, w, 16.0), p.sub);
                let h = g.measure(&v, F::L12W, w).1;
                g.text(&v, F::L12W, r(x, y + 18.0, w, h + 2.0), p.text);
                y += h + 30.0;
            }
        } else {
            self.stop_sizing(1);
            g.icon(self.loc_icon(&t.loc), q.x + (q.w - 96.0) / 2.0, y, 96.0, 1.0);
            y += 112.0;
            let s = if t.nsel > 1 { format!("{} items selected", t.nsel) } else { format!("{} ({} items)", self.title(&t.loc), t.order.len()) };
            g.text(&s, F::T14B, r(x, y, w, 20.0), p.text);
            y += 32.0;
            let hint = if t.nsel > 1 { shell::size_short(self.picked_size()) } else { "Select a single file to get more information.".into() };
            g.text(&hint, F::L12W, r(x, y, w, 60.0), p.sub);
        }
        g.unclip();
    }
    // ---------- folder and drive sizes ----------

    pub fn stop_sizing(&self, slot: usize) {
        if !std::mem::take(&mut self.sizing.borrow_mut()[slot]).is_empty() {
            self.size_key[slot].fetch_add(1, SeqCst);
        }
    }
    /// Start adding up a folder unless that is done or running already.
    pub fn want_size(&self, slot: usize, path: &str) {
        if self.sizes.get(path).is_some_and(|s| s.done) || self.sizing.borrow()[slot] == path {
            return;
        }
        self.stop_sizing(slot);
        self.sizing.borrow_mut()[slot] = path.into();
        measure(self.tx.clone(), path.into(), self.size_key[slot].load(SeqCst), self.size_key[slot].clone());
    }
    /// Drives that sleep or are offline can take seconds to answer, so never ask while drawing.
    fn space_of(&self, path: &str) -> Option<(u64, u64)> {
        if self.asked.borrow_mut().insert(format!("space:{path}")) {
            shell::load_space(self.tx.clone(), path.into());
        }
        self.space.get(path).copied()
    }

    // ---------- hover text ----------

    pub fn draw_tip(&self, text: &str, w: f32, h: f32) {
        self.g.fill(r(0.0, 0.0, w + 2.0, h + 2.0), self.pal.menu);
        self.g.text(text, F::L12W, r(9.0, 6.0, w - 16.0, h), self.pal.text);
    }
    /// The full name, when the view has to cut it off.
    pub fn cut_name(&self, t: &Tab, i: usize) -> Option<String> {
        let s = String::from_utf16_lossy(self.shown_name(t, i));
        let room = match t.view {
            _ if self.is_home() => return None,
            View::Details => self.cols[0] - 20.0,
            View::XL | View::L | View::M => return (self.g.measure(&s, F::L12W, self.lay().pitch(0).0 - 12.0).1 > 34.0).then_some(s),
            _ => self.lay().rect(0, 0.0).w - 30.0,
        };
        (self.g.width(&s, F::N12) > room).then_some(s)
    }
    /// Hover text for buttons, worded like Explorer's.
    pub fn hint(&self, h: &Hit) -> Option<String> {
        let t = self.tab();
        let to = |l: Option<&String>| l.map_or(String::new(), |l| format!(" to {}", self.title(l)));
        Some(match h {
            Hit::NewTab => "Add new tab (Ctrl+T)".into(),
            Hit::TabClose(_) => "Close tab (Ctrl+W)".into(),
            Hit::Tab(i) => {
                let l = &self.tabs.get(*i)?.loc;
                if l.starts_with("::") { self.title(l) } else { l.clone() }
            }
            Hit::Min => "Minimize".into(),
            Hit::Max => if self.maxed { "Restore Down" } else { "Maximize" }.into(),
            Hit::Close => "Close".into(),
            Hit::Search | Hit::SearchGo => "Search (Ctrl+F)".into(),
            Hit::Cmd(c) => match c {
                Cmd::Back => format!("Back{} (Alt+Left Arrow)", to(t.back.last())),
                Cmd::Forward => format!("Forward{} (Alt+Right Arrow)", to(t.fwd.last())),
                Cmd::Up => format!("Up{} (Alt+Up Arrow)", to(crate::parent(&t.loc).as_ref())),
                Cmd::Refresh => format!("Refresh {} (F5)", self.title(&t.loc)),
                Cmd::MenuNew => "Create a new item in this folder".into(),
                Cmd::Cut => "Cut (Ctrl+X)".into(),
                Cmd::Copy => "Copy (Ctrl+C)".into(),
                Cmd::Paste => "Paste (Ctrl+V)".into(),
                Cmd::Rename => "Rename (F2)".into(),
                Cmd::Share => "Share the selected files".into(),
                Cmd::Delete => "Delete (Del)".into(),
                Cmd::MenuSort => "Sort and group options".into(),
                Cmd::MenuView => "Layout and view options".into(),
                Cmd::MenuMore => "See more".into(),
                Cmd::DetailsPane => "Show or hide the details pane (Alt+P)".into(),
                Cmd::View(View::Details) => "Displays information about each item in the window. (Ctrl+Shift+6)".into(),
                Cmd::View(_) => "Display items by using large thumbnails. (Ctrl+Shift+2)".into(),
                _ => return None,
            },
            Hit::Nav(i) => {
                let n = self.nav.get(*i)?;
                if n.path.starts_with("::") { n.name.clone() } else { format!("{}\n{}", n.name, n.path) }
            }
            Hit::Job(k, a) => match a {
                Act::Pause => if self.jobs.get(*k)?.job.paused() { "Resume" } else { "Pause" }.into(),
                Act::Cancel => "Cancel".into(),
                Act::Retry => "Try again with the Windows copy engine, which can ask for administrator permission".into(),
                Act::Say(Clash::Both) => "Add a number to the names of the new files".into(),
                _ => return None,
            },
            _ => return None,
        })
    }

    // ---------- copy and move panels ----------

    fn draw_jobs(&self) {
        let mut y = self.h - STATUS - 12.0;
        for (k, v) in self.jobs.iter().enumerate().filter(|j| j.1.show > 0.0) {
            let h = match v.st.phase {
                Phase::Run => 164.0,
                Phase::Ask => 116.0,
                Phase::Done if v.st.failed > 0 => 136.0,
                Phase::Done => 78.0,
            };
            y -= h;
            if y < TOP {
                break;
            }
            let slide = (1.0 - v.show).powi(3) * 40.0;
            self.draw_job(k, v, r(self.w - 376.0, y + slide, 360.0, h));
            y -= 10.0;
        }
    }
    fn draw_job(&self, k: usize, v: &JobView, q: R) {
        let (g, p, j) = (&self.g, self.pal, &v.job);
        for (d, a) in [(5.0, 0x0a), (3.0, 0x12), (1.5, 0x1c)] {
            g.round(r(q.x - d, q.y - d + 2.0, q.w + 2.0 * d, q.h + 2.0 * d), 8.0 + d, a << 24);
        }
        g.round(q, 8.0, p.menu);
        g.frame(q, 8.0, p.menu_line);
        self.zone(q, Hit::Job(k, Act::Body));
        let (x, w) = (q.x + 16.0, q.w - 32.0);
        let close = if v.st.phase == Phase::Done { Act::Close } else { Act::Cancel };
        let small = |n: f32, act: Act, ic: u16| {
            let b = r(q.right() - 12.0 - 28.0 * n, q.y + 10.0, 28.0, 28.0);
            self.button(b, 4.0, Hit::Job(k, act), true);
            g.glyph(ic, F::G12, b.x + 14.0, b.y + 14.0, p.text);
        };
        small(1.0, close, 0xe711);
        let count = |n: u64| format!("{} item{}", group(n), if n == 1 { "" } else { "s" });
        let n = j.count.load(SeqCst).max(j.items as u64);
        let to = self.title(&j.to);
        let title = |s: &str, room: f32| g.text(s, F::T14B, r(x, q.y + 12.0, w - room, 24.0), p.text);
        let buttons = |v: &[(&str, Act)]| {
            let mut bx = x;
            for (i, (s, act)) in v.iter().enumerate() {
                let bw = g.width(s, F::T12) + 28.0;
                let (b, h) = (r(bx, q.bottom() - 44.0, bw, 30.0), Hit::Job(k, *act));
                g.round(b, 4.0, if i == 0 { self.accent } else { p.nav_sel });
                self.button(b, 4.0, h, true);
                g.text(s, F::T12, r(b.x + 14.0, b.y, bw, b.h), if i == 0 { p.on_accent } else { p.text });
                bx += bw + 8.0;
            }
        };
        let (bytes, total) = (j.bytes.load(SeqCst), j.total.load(SeqCst));
        match v.st.phase {
            Phase::Run => {
                small(2.0, Act::Pause, if j.paused() { 0xe768 } else { 0xe769 });
                title(&format!("{} {} to {to}", if j.mv { "Moving" } else { "Copying" }, count(n)), 60.0);
                g.text(&v.st.now, F::T12, r(x, q.y + 34.0, w, 18.0), p.sub);
                // Speed over progress: the filled part is what is done.
                let b = r(x, q.y + 60.0, w, 52.0);
                let c = if j.paused() { p.off } else { self.accent };
                g.fill(b, p.nav_sel);
                g.fill(r(b.x, b.y, b.w * v.part, b.h), fade(c, 0.25));
                let top = v.hist.iter().fold(1.0f32, |a, &b| a.max(b)) * 1.25;
                let cw = b.w / GRAPH as f32;
                let cols = (v.part * GRAPH as f32).ceil() as usize;
                for (i, s) in v.hist.iter().take(cols).enumerate() {
                    let ch = s / top * b.h;
                    let cx = b.x + i as f32 * cw;
                    let cw = cw.min(b.x + b.w * v.part - cx);
                    g.fill(r(cx, b.bottom() - ch, cw, ch), fade(c, 0.45));
                    g.fill(r(cx, b.bottom() - ch, cw, 1.6), c);
                }
                let left = if v.pace > 0.0 { (1.0 - v.part) / v.pace } else { f32::MAX };
                let speed = if j.paused() { "Paused".into() } else { format!("{}/s", shell::size_short(v.rate as u64)) };
                let row = |y: f32, a: &str, b: &str, c: u32| {
                    g.text(a, F::T12, r(x, y, w, 18.0), c);
                    let bw = g.width(b, F::T12);
                    g.text(b, F::T12, r(x + w - bw, y, bw + 2.0, 18.0), c);
                };
                row(q.y + 118.0, &speed, &if j.paused() { String::new() } else { time_left(left) }, p.text);
                row(q.y + 137.0, &format!("{} of {}", shell::size_short(bytes), shell::size_short(total)), &format!("{} of {}", group(j.files.load(SeqCst)), count(n)), p.sub);
            }
            Phase::Ask => {
                let c = v.st.clashes as u64;
                title(&format!("{} already in {to}", if c == 1 { "1 file is".into() } else { format!("{} files are", group(c)) }), 32.0);
                g.text(&if c == 1 { v.st.first_clash.clone() } else { "Everything else is done.".into() }, F::T12, r(x, q.y + 38.0, w, 18.0), p.sub);
                buttons(&[("Replace", Act::Say(Clash::Replace)), ("Skip", Act::Say(Clash::Skip)), ("Keep both", Act::Say(Clash::Both))]);
            }
            Phase::Done if v.st.failed > 0 => {
                title(&format!("{} could not be {}", count(v.st.failed as u64), if j.mv { "moved" } else { "copied" }), 32.0);
                g.text(&v.st.first_failed, F::L12W, r(x, q.y + 40.0, w, 34.0), p.sub);
                buttons(&[("Try with Windows", Act::Retry), ("Close", Act::Close)]);
            }
            Phase::Done => {
                title(&format!("{} {} to {to}", if j.mv { "Moved" } else { "Copied" }, count(n)), 32.0);
                let s = v.st.secs.max(0.001);
                g.text(&format!("{} in {}", shell::size_short(total), if s < 60.0 { format!("{s:.1} seconds") } else { format!("{} min {} s", s as u64 / 60, s as u64 % 60) }), F::T12, r(x, q.y + 40.0, w, 18.0), p.sub);
                if v.undo_at > 0 {
                    let b = r(q.right() - 72.0, q.y + 38.0, 56.0, 26.0);
                    g.round(b, 4.0, p.nav_sel);
                    self.button(b, 4.0, Hit::Job(k, Act::Undo), true);
                    g.text("Undo", F::T12, r(b.x + 14.0, b.y, 40.0, b.h), p.text);
                }
            }
        }
    }
    fn picked_size(&self) -> u64 {
        let t = self.tab();
        t.list.items.iter().zip(&t.sel).filter(|(e, s)| **s && !e.is_dir()).map(|(e, _)| e.size).sum()
    }
    fn draw_status(&self) {
        let (g, p, t) = (&self.g, self.pal, self.tab());
        let q = r(0.0, self.h - STATUS, self.w, STATUS);
        g.fill(q, p.status);
        let mut x = 13.6;
        let mut part = |s: String| {
            let w = g.width(&s, F::L12);
            g.text(&s, F::L12, r(x, q.y, w + 4.0, q.h), p.text2);
            x += w + 9.6;
            g.vline(x, q.y + 6.4, 12.0, p.text);
            x += 10.0;
        };
        let s = |n: usize| if n == 1 { "" } else { "s" };
        let n = t.order.len();
        if !(t.busy && n == 0) {
            part(format!("{n} item{}", s(n)));
        }
        if t.nsel > 0 {
            let size = self.picked_size();
            let files = t.list.items.iter().zip(&t.sel).any(|(e, &s)| s && !e.is_dir());
            part(format!("{} item{} selected{}", t.nsel, s(t.nsel), if files { format!("  {}", shell::size_short(size)) } else { String::new() }));
        }
        if self.is_home() {
            return;
        }
        for (k, v) in [View::L, View::Details].into_iter().enumerate() {
            let b = r(self.w - 4.0 - 24.8 * (k + 1) as f32, q.y, 24.8, 24.8);
            let h = Hit::Cmd(Cmd::View(v));
            if t.view == v {
                g.fill(b, p.row_hover);
                g.frame(b, 0.0, p.head_line);
            } else if self.hover == h {
                g.fill(b, p.nav_sel);
            }
            let d = if v == View::L { g.hair() } else { 0.0 };
            let i = r(g.px(b.x + 4.4) - d, g.px(b.y + 4.4) - d, 16.0, 16.0);
            g.round(i, 1.6, 0xffc4c1c1);
            if v == View::L {
                g.fill(r(i.x + 2.4, i.y + 2.4, 11.2, 9.6), 0xff000000);
                g.fill(r(i.x + 3.2, i.y + 3.2, 9.6, 8.0), 0xffffffff);
                g.hline(i.x + 2.4, i.y + 12.8, 11.2, 0xff000000);
            } else {
                for y in 0..4 {
                    g.hline(i.x + 2.4, i.y + 3.2 + 3.2 * y as f32, 11.2, 0xff000000);
                }
            }
            self.zone(b, h);
        }
    }
}

pub fn size_text(s: &Size) -> String {
    format!("{}{}", shell::size_short(s.bytes), if s.done { "" } else { " and counting" })
}
pub fn contents_text(s: &Size) -> String {
    let n = |n: u64, w: &str| format!("{} {w}{}", group(n), if n == 1 { "" } else { "s" });
    format!("{}, {}", n(s.files, "file"), n(s.dirs, "folder"))
}
/// 1234567 -> 1,234,567
fn group(n: u64) -> String {
    let s = n.to_string();
    s.char_indices().flat_map(|(i, c)| (i > 0 && (s.len() - i) % 3 == 0).then_some(',').into_iter().chain([c])).collect()
}
fn time_left(secs: f32) -> String {
    match secs {
        s if s < 5.0 => "A few seconds left".into(),
        s if s < 60.0 => format!("About {} seconds left", (s / 5.0).ceil() as u32 * 5),
        s if s < 90.0 => "About a minute left".into(),
        s if s < 3600.0 => format!("About {} minutes left", (s / 60.0).round()),
        s if s < 360000.0 => format!("About {} hours {} minutes left", s as u32 / 3600, s as u32 % 3600 / 60),
        _ => "Calculating...".into(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wording() {
        assert_eq!([0, 999, 1000, 1234567].map(group), ["0", "999", "1,000", "1,234,567"]);
        assert_eq!([3.0, 12.0, 70.0, 150.0, 7300.0].map(time_left), ["A few seconds left", "About 15 seconds left", "About a minute left", "About 3 minutes left", "About 2 hours 1 minutes left"]);
    }
}
