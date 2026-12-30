//! File system and Windows shell access. Anything slow runs off the UI thread and reports back as a `Msg`.
use crate::copy;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemServices::{SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::System::Time::*;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub const HOME: &str = "::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}";
pub const THIS_PC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
const GALLERY: &str = "::{E88865EA-0E1C-4E20-9AA6-EDCD0212C87C}";
const NETWORK: &str = "::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}";
const LINUX: &str = "::{B2B4A4D1-2754-4140-A2EB-9A76D9D7CDC6}";
const QUICK: &str = "shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}";
pub const WM_WAKE: u32 = WM_APP + 1;
pub const WM_FSCHANGE: u32 = WM_APP + 2;
pub const FOLDER: u32 = 0;
const DIR: u32 = FILE_ATTRIBUTE_DIRECTORY.0;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
pub fn hs(s: &str) -> HSTRING {
    HSTRING::from(s)
}
fn from_buf(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
}
unsafe fn take(p: PWSTR) -> String {
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

// ---------- listings ----------

#[derive(Clone, Copy)]
pub struct Entry {
    off: u32,
    len: u32,
    /// Index into `Listing::dirs` (file system) or `Listing::virt` (shell items).
    pub dir: u32,
    pub attr: u32,
    pub size: u64,
    pub time: u64,
    pub kind: u32,
}
impl Entry {
    pub fn is_dir(&self) -> bool {
        self.attr & DIR != 0
    }
}
/// Extra data for items that come from the shell namespace instead of a plain directory.
pub struct Virt {
    pub path: String,
    pub sub: String,
    pub icon: i32,
    pub kind: String,
    pub pinned: bool,
}
#[derive(Default)]
pub struct Listing {
    names: Vec<u16>,
    pub items: Vec<Entry>,
    pub dirs: Vec<String>,
    pub virt: Vec<Virt>,
    /// On-disk names of folders that show a localized name instead (desktop.ini).
    real: HashMap<u32, String>,
    /// Home only: how many leading items are quick-access folders.
    pub split: usize,
    /// Home only: where the favourite (pinned) files end and the recent ones begin.
    pub favs: usize,
}
impl Listing {
    pub fn name(&self, i: usize) -> &[u16] {
        let e = &self.items[i];
        &self.names[e.off as usize..(e.off + e.len) as usize]
    }
    pub fn name_str(&self, i: usize) -> String {
        String::from_utf16_lossy(self.name(i))
    }
    pub fn path(&self, i: usize) -> String {
        let e = &self.items[i];
        if !self.virt.is_empty() {
            return self.virt[e.dir as usize].path.clone();
        }
        let dir = &self.dirs[e.dir as usize];
        match self.real.get(&(i as u32)) {
            Some(n) => join(dir, n),
            None => join(dir, &self.name_str(i)),
        }
    }
    fn push(&mut self, name: &[u16], mut e: Entry) {
        e.off = self.names.len() as u32;
        e.len = name.len() as u32;
        self.names.extend_from_slice(name);
        self.items.push(e);
    }
    /// Swap in localized names. Only read-only or system folders can have one, so this stays cheap.
    fn localize(&mut self) {
        for i in 0..self.items.len() {
            let e = self.items[i];
            if !e.is_dir() || e.attr & 5 == 0 {
                continue;
            }
            let path = self.path(i);
            if let Some(n) = localized(&path).filter(|n| *n != self.name_str(i)) {
                self.real.insert(i as u32, self.name_str(i));
                let n: Vec<u16> = n.encode_utf16().collect();
                self.items[i].off = self.names.len() as u32;
                self.items[i].len = n.len() as u32;
                self.names.extend(n);
            }
        }
    }
    /// Merge a batch of search results.
    pub fn append(&mut self, o: Listing) {
        let (d, n) = (self.dirs.len() as u32, self.names.len() as u32);
        self.dirs.extend(o.dirs);
        self.names.extend(o.names);
        self.items.extend(o.items.into_iter().map(|e| Entry { off: e.off + n, dir: e.dir + d, ..e }));
    }
}
fn localized(path: &str) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut id = 0;
    unsafe {
        SHGetLocalizedName(&hs(path), &mut buf, &mut id).ok()?;
        let src = hs(&format!("@{},-{}", from_buf(&buf), id));
        let mut out = [0u16; 260];
        SHLoadIndirectString(&src, &mut out, None).ok()?;
        Some(from_buf(&out)).filter(|s| !s.is_empty())
    }
}
pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('\\') { format!("{dir}{name}") } else { format!("{dir}\\{name}") }
}
pub fn long(p: &str) -> String {
    if p.starts_with("\\\\?\\") || p.starts_with("::") {
        p.into()
    } else if let Some(u) = p.strip_prefix("\\\\") {
        format!("\\\\?\\UNC\\{u}")
    } else {
        format!("\\\\?\\{p}")
    }
}

/// Extensions are interned so an entry only stores a small id. 0 = folder, 1 = no extension.
static KINDS: LazyLock<Mutex<(HashMap<Vec<u16>, u32>, Vec<String>)>> =
    LazyLock::new(|| Mutex::new((HashMap::new(), vec!["".into(), "".into()])));

pub fn kind_ext(id: u32) -> String {
    KINDS.lock().unwrap().1.get(id as usize).cloned().unwrap_or_default()
}
/// Kinds whose icon lives in the file itself.
pub fn own_icon(ext: &str) -> bool {
    matches!(ext, "exe" | "lnk" | "ico" | "cur" | "ani" | "scr" | "url" | "msc" | "appref-ms" | "cpl")
}
struct Interner {
    seen: HashMap<Vec<u16>, u32>,
}
impl Interner {
    fn id(&mut self, name: &[u16]) -> u32 {
        let Some(dot) = name.iter().rposition(|&c| c == b'.' as u16) else { return 1 };
        let mut buf = [0u16; 24];
        let ext = &name[dot + 1..];
        if ext.is_empty() || ext.len() > buf.len() {
            return 1;
        }
        for (b, &c) in buf.iter_mut().zip(ext) {
            *b = if (65..=90).contains(&c) { c + 32 } else { c };
        }
        let key = &buf[..ext.len()];
        if let Some(&i) = self.seen.get(key) {
            return i;
        }
        let mut k = KINDS.lock().unwrap();
        let next = k.1.len() as u32;
        let id = *k.0.entry(key.to_vec()).or_insert(next);
        if id == next {
            k.1.push(String::from_utf16_lossy(key));
        }
        self.seen.insert(key.to_vec(), id);
        id
    }
}

/// `f` gets each name and whether a search should go into it, and says whether to keep the item.
fn scan(l: &mut Listing, path: &str, hidden: bool, int: &mut Interner, mut f: impl FnMut(&[u16], bool) -> bool) -> Result<()> {
    let dir = l.dirs.len() as u32;
    l.dirs.push(path.into());
    let pat = wide(&join(&long(path), "*"));
    let mut fd = WIN32_FIND_DATAW::default();
    unsafe {
        let h = FindFirstFileExW(
            PCWSTR(pat.as_ptr()),
            FindExInfoBasic,
            &mut fd as *mut _ as _,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )?;
        loop {
            let n = fd.cFileName.iter().position(|&c| c == 0).unwrap_or(260);
            let name = &fd.cFileName[..n];
            let dot = b'.' as u16;
            let attr = fd.dwFileAttributes;
            let hid = attr & FILE_ATTRIBUTE_HIDDEN.0 != 0;
            let sys = attr & FILE_ATTRIBUTE_SYSTEM.0 != 0;
            // Junctions and symbolic links; OneDrive folders have other tags.
            let link = attr & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 && matches!(fd.dwReserved0, 0xa000_0003 | 0xa000_000c);
            if name != [dot] && name != [dot, dot] && !(hid && (sys || !hidden)) && f(name, attr & DIR != 0 && !link) {
                let kind = if attr & DIR != 0 { FOLDER } else { int.id(name) };
                let t = fd.ftLastWriteTime;
                l.push(
                    name,
                    Entry {
                        off: 0,
                        len: 0,
                        dir,
                        attr,
                        size: (fd.nFileSizeHigh as u64) << 32 | fd.nFileSizeLow as u64,
                        time: (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64,
                        kind,
                    },
                );
            }
            if FindNextFileW(h, &mut fd).is_err() {
                break;
            }
        }
        let _ = FindClose(h);
    }
    Ok(())
}

pub fn list_dir(path: &str, hidden: bool) -> Result<Listing> {
    let mut l = Listing::default();
    let mut int = Interner { seen: HashMap::new() };
    scan(&mut l, path, hidden, &mut int, |_, _| true)?;
    Ok(l)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Col {
    Name,
    Date,
    Type,
    Size,
}

fn sort_key(name: &[u16], buf: &mut Vec<u16>, out: &mut Vec<u8>) {
    const FLAGS: u32 = LCMAP_SORTKEY | NORM_IGNORECASE.0 | NORM_IGNOREKANATYPE.0 | NORM_IGNOREWIDTH.0 | SORT_DIGITSASNUMBERS.0;
    // For sort keys the capacity is counted in bytes, so passing the length in u16s leaves half unused.
    buf.resize(buf.len().max(name.len() * 32 + 512), 0);
    unsafe {
        let n = LCMapStringEx(PCWSTR::null(), FLAGS, name, Some(buf), None, None, LPARAM(0)).max(0) as usize;
        out.extend_from_slice(std::slice::from_raw_parts(buf.as_ptr() as *const u8, n));
    }
}

/// Explorer order: folders first, natural name order; descending is the exact reverse.
pub fn sort(l: &Listing, by: Col, desc: bool, kind_name: &dyn Fn(u32) -> String) -> Vec<u32> {
    let n = l.items.len();
    if l.split > 0 {
        return (0..n as u32).collect();
    }
    let threads = if n > 8000 { std::thread::available_parallelism().map_or(4, |x| x.get().min(8)) } else { 1 };
    let chunk = n.div_ceil(threads).max(1);
    // (leading 8 key bytes, chunk, start, end): most comparisons never leave the first integer.
    let work = |c: usize| {
        let mut keys = Vec::with_capacity(chunk * 32);
        let mut idx = Vec::with_capacity(chunk);
        let mut buf = vec![];
        for i in c * chunk..((c + 1) * chunk).min(n) {
            let s = keys.len();
            sort_key(l.name(i), &mut buf, &mut keys);
            let mut p = [0u8; 8];
            let m = (keys.len() - s).min(8);
            p[..m].copy_from_slice(&keys[s..s + m]);
            idx.push((u64::from_be_bytes(p), i as u32, s as u32, keys.len() as u32));
        }
        (keys, idx)
    };
    let parts: Vec<_> = if threads == 1 {
        vec![work(0)]
    } else {
        std::thread::scope(|s| {
            let work = &work;
            let hs: Vec<_> = (0..threads).map(|c| s.spawn(move || work(c))).collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        })
    };
    let mut kind_rank: HashMap<u32, String> = HashMap::new();
    if by == Col::Type {
        for (i, e) in l.items.iter().enumerate() {
            kind_rank.entry(e.kind).or_insert_with(|| if l.virt.is_empty() { kind_name(e.kind).to_lowercase() } else { l.virt[l.items[i].dir as usize].kind.clone() });
        }
    }
    let mut v: Vec<(u64, u32, u32, u32)> = parts.iter().flat_map(|p| p.1.iter().copied()).collect();
    let key = |a: &(u64, u32, u32, u32)| &parts[a.1 as usize / chunk].0[a.2 as usize..a.3 as usize];
    v.sort_unstable_by(|a, b| {
        let (x, y) = (&l.items[a.1 as usize], &l.items[b.1 as usize]);
        let o = y.is_dir().cmp(&x.is_dir()).then_with(|| match by {
            Col::Name => std::cmp::Ordering::Equal,
            Col::Date => x.time.cmp(&y.time),
            Col::Size => x.size.cmp(&y.size),
            Col::Type => kind_rank[&x.kind].cmp(&kind_rank[&y.kind]),
        });
        o.then_with(|| a.0.cmp(&b.0)).then_with(|| key(a).cmp(key(b))).then(a.1.cmp(&b.1))
    });
    let mut out: Vec<u32> = v.into_iter().map(|t| t.1).collect();
    if desc {
        out.reverse();
    }
    out
}

// ---------- shell namespace ----------

/// Owned absolute PIDL.
pub struct Pidl(pub *mut ITEMIDLIST);
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0 as _)) }
    }
}
pub fn pidl(parse: &str) -> Result<Pidl> {
    let mut p = std::ptr::null_mut();
    let name = if parse.starts_with("::") { format!("shell:{parse}") } else { parse.to_string() };
    unsafe { SHParseDisplayName(&hs(&name), None, &mut p, 0, None)? };
    Ok(Pidl(p))
}
fn info(p: &Pidl, flags: SHGFI_FLAGS) -> SHFILEINFOW {
    let mut fi = SHFILEINFOW::default();
    unsafe { SHGetFileInfoW(PCWSTR(p.0 as _), Default::default(), Some(&mut fi), size_of::<SHFILEINFOW>() as u32, SHGFI_PIDL | flags) };
    fi
}
/// Display name and icon of any location.
pub fn describe(parse: &str) -> (String, i32) {
    match pidl(parse) {
        Ok(p) => {
            let fi = info(&p, SHGFI_DISPLAYNAME | SHGFI_SYSICONINDEX);
            (from_buf(&fi.szDisplayName), fi.iIcon)
        }
        _ => (parse.rsplit('\\').next().unwrap_or(parse).into(), -1),
    }
}
fn item(parse: &str) -> Result<IShellItem2> {
    unsafe { SHCreateItemFromIDList(pidl(parse)?.0) }
}

const PKEY_PINNED: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x30C8EEF4_A832_41E2_AB32_E3C3CA28FD29), pid: 4 };
const PKEY_SIZE: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xB725F130_47EF_101A_A5F1_02608C9EEBAC), pid: 12 };
const PKEY_MODIFIED: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xB725F130_47EF_101A_A5F1_02608C9EEBAC), pid: 14 };
const PKEY_ACCESSED: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xB725F130_47EF_101A_A5F1_02608C9EEBAC), pid: 16 };

struct VItem {
    name: String,
    path: String,
    folder: bool,
    icon: i32,
    kind: String,
    size: u64,
    modified: u64,
    accessed: u64,
    pinned: bool,
}
fn enum_items(parse: &str, only_dirs: bool, hidden: bool) -> Result<Vec<VItem>> {
    let root = pidl(parse)?;
    let mut out = vec![];
    unsafe {
        let folder: IShellFolder = SHBindToObject(None, root.0, None)?;
        let mut en: Option<IEnumIDList> = None;
        let mut fl = SHCONTF_FOLDERS.0;
        if !only_dirs {
            fl |= SHCONTF_NONFOLDERS.0;
        }
        if hidden {
            fl |= SHCONTF_INCLUDEHIDDEN.0;
        }
        folder.EnumObjects(HWND::default(), fl as u32, &mut en).ok()?;
        let Some(en) = en else { return Ok(out) };
        loop {
            let mut one = [std::ptr::null_mut()];
            let mut got = 0;
            if en.Next(&mut one, Some(&mut got)) != S_OK || got == 0 {
                break;
            }
            let child = Pidl(one[0]);
            let abs = Pidl(ILCombine(Some(root.0), Some(child.0)));
            let Ok(it) = SHCreateItemFromIDList::<IShellItem2>(abs.0) else { continue };
            let attr = it.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM).unwrap_or_default();
            let fi = info(&abs, SHGFI_SYSICONINDEX | SHGFI_TYPENAME);
            let time = |k| it.GetFileTime(k).map_or(0, |t| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64);
            out.push(VItem {
                name: it.GetDisplayName(SIGDN_NORMALDISPLAY).map(|p| take(p)).unwrap_or_default(),
                path: it.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING).map(|p| take(p)).unwrap_or_default(),
                folder: attr.contains(SFGAO_FOLDER) && !attr.contains(SFGAO_STREAM),
                icon: fi.iIcon,
                kind: from_buf(&fi.szTypeName),
                size: it.GetUInt64(&PKEY_SIZE).unwrap_or(0),
                modified: time(&PKEY_MODIFIED),
                accessed: time(&PKEY_ACCESSED),
                pinned: it.GetBool(&PKEY_PINNED).is_ok_and(|b| b.as_bool()),
            });
        }
    }
    Ok(out)
}
/// "C:\Users\me\Desktop\x\file" -> "Desktop\x", the way Home shows locations.
fn friendly_parent(path: &str) -> String {
    let parent = path.rsplit_once('\\').map_or("", |p| p.0);
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    match parent.strip_prefix(&home) {
        Some("") => "Stored locally".into(),
        Some(r) => r.trim_start_matches('\\').into(),
        None if parent.is_empty() || parent.ends_with(':') || path.starts_with("::") => "Stored locally".into(),
        None => parent.into(),
    }
}
fn list_virtual(loc: &str, hidden: bool) -> Result<Listing> {
    let mut l = Listing::default();
    let home = loc == HOME;
    let mut items = enum_items(if home { QUICK } else { loc }, false, hidden)?;
    if home {
        // Pinned folders in their own order, frequent folders by name, then files by last use.
        items.sort_by(|a, b| {
            (!a.folder, !a.pinned).cmp(&(!b.folder, !b.pinned)).then_with(|| match (a.folder, a.pinned) {
                (true, true) => std::cmp::Ordering::Equal,
                (true, false) => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                _ => b.accessed.max(b.modified).cmp(&a.accessed.max(a.modified)),
            })
        });
        l.split = items.iter().filter(|i| i.folder).count();
        l.favs = l.split + items.iter().filter(|i| !i.folder && i.pinned).count();
    }
    for v in items {
        let name: Vec<u16> = v.name.encode_utf16().collect();
        let dir = l.virt.len() as u32;
        let sub = match home {
            true if v.folder && v.pinned => "Stored locally".into(),
            true => friendly_parent(&v.path),
            _ => String::new(),
        };
        l.push(
            &name,
            Entry {
                off: 0,
                len: 0,
                dir,
                attr: if v.folder { DIR } else { 0 },
                size: v.size,
                time: if home { v.accessed.max(v.modified) } else { v.modified },
                kind: if v.folder { FOLDER } else { 1 },
            },
        );
        l.virt.push(Virt { path: v.path, sub, icon: v.icon, kind: v.kind, pinned: v.pinned });
    }
    Ok(l)
}

#[derive(Clone)]
pub struct NavItem {
    pub name: String,
    pub path: String,
    pub icon: i32,
    pub pinned: bool,
    /// 0 = top block, 1 = quick access, 2 = This PC / Network / Linux.
    pub section: u8,
    pub depth: u8,
    pub expandable: bool,
    pub open: bool,
}

fn nav_roots() -> Vec<NavItem> {
    let mut v = vec![];
    let mut add = |path: &str, section, expandable| {
        if pidl(path).is_err() {
            return;
        }
        let (name, icon) = describe(path);
        let path = if path == HOME || path == THIS_PC || section != 0 { path.to_string() } else { real_path(path).unwrap_or(path.into()) };
        v.push(NavItem { name, path, icon, pinned: false, section, depth: 0, expandable, open: false });
    };
    add(HOME, 0, false);
    add(GALLERY, 0, false);
    // Cloud providers (OneDrive, Dropbox, ...) register themselves here.
    for id in reg_subkeys("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Desktop\\NameSpace") {
        if id.starts_with('{') && reg_dword(&format!("Software\\Classes\\CLSID\\{id}"), "System.IsPinnedToNameSpaceTree") == Some(1) {
            add(&format!("::{id}"), 0, true);
        }
    }
    for i in enum_items(QUICK, true, false).unwrap_or_default() {
        if i.folder {
            v.push(NavItem { name: i.name, path: i.path, icon: i.icon, pinned: i.pinned, section: 1, depth: 0, expandable: false, open: false });
        }
    }
    let mut add = |path: &str| {
        if pidl(path).is_ok() {
            let (name, icon) = describe(path);
            v.push(NavItem { name, path: path.into(), icon, pinned: false, section: 2, depth: 0, expandable: true, open: false });
        }
    };
    add(THIS_PC);
    add(NETWORK);
    add(LINUX);
    v
}
/// File system path behind a namespace item (OneDrive -> C:\Users\me\OneDrive).
fn real_path(parse: &str) -> Option<String> {
    unsafe { item(parse).ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok().map(|p| take(p)) }
}
pub fn subfolders(path: &str, hidden: bool) -> Vec<NavItem> {
    let nav = |name, path, icon| NavItem { name, path, icon, pinned: false, section: 2, depth: 0, expandable: true, open: false };
    if !path.starts_with("::") {
        if let Ok(l) = list_dir(path, hidden) {
            let order = sort(&l, Col::Name, false, &|_| String::new());
            return order.iter().map(|&i| i as usize).filter(|&i| l.items[i].is_dir()).map(|i| nav(l.name_str(i), l.path(i), -1)).collect();
        }
    }
    enum_items(path, true, hidden).unwrap_or_default().into_iter().filter(|i| i.folder).map(|i| nav(i.name, i.path, i.icon)).collect()
}

// ---------- background work ----------

pub enum Msg {
    List { tab: u32, seq: u32, res: std::result::Result<(Listing, Vec<u32>), String> },
    Found { tab: u32, seq: u32, part: Listing, done: bool },
    Kind { id: u32, icon: i32, name: String },
    Icon { key: u64, icon: i32 },
    Thumb { key: u64, w: u32, h: u32, px: Vec<u8> },
    Nav(Vec<NavItem>),
    Children { path: String, items: Vec<NavItem> },
    Info { loc: String, name: String, icon: i32 },
    /// A copy or move job was started; the number is the clipboard state to clear after a cut.
    Start(Arc<copy::Job>, u32),
    /// A copy or move job changed state.
    Job,
    /// Hover text for the item under the pointer.
    Tip { key: u32, text: String },
    /// Size of a folder, sent repeatedly while counting.
    Size { path: String, size: copy::Size },
    /// Subfolders for the menu behind a breadcrumb.
    Crumb { loc: String, items: Vec<NavItem> },
    /// Free and total bytes of a drive.
    Space { path: String, space: Option<(u64, u64)> },
    /// Select these names when the current folder next refreshes.
    Select(Vec<String>),
}
#[derive(Clone)]
pub struct Tx {
    pub tx: Sender<Msg>,
    pub hwnd: isize,
    pub awake: Arc<AtomicBool>,
}
impl Tx {
    pub fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        if !self.awake.swap(true, SeqCst) {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.hwnd as _)), WM_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
}
fn sta(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || unsafe {
        let _ = OleInitialize(None);
        f();
        OleUninitialize();
    });
}
pub fn load(tx: Tx, tab: u32, seq: u32, loc: String, hidden: bool, by: Col, desc: bool) {
    sta(move || {
        let res = if loc.starts_with("::") {
            list_virtual(&loc, hidden)
        } else {
            // Archives and other browsable files are not directories; the shell can still list them.
            list_dir(&loc, hidden).or_else(|e| if std::path::Path::new(&loc).is_file() { list_virtual(&loc, hidden) } else { Err(e) })
        };
        let res = res.map_err(|e| e.message()).map(|mut l| {
            l.localize();
            let order = sort(&l, by, desc, &type_name);
            (l, order)
        });
        tx.send(Msg::List { tab, seq, res });
    });
}
pub fn load_nav(tx: Tx) {
    sta(move || tx.send(Msg::Nav(nav_roots())));
}
pub fn load_children(tx: Tx, path: String, hidden: bool) {
    sta(move || {
        let items = subfolders(&path, hidden);
        tx.send(Msg::Children { path, items });
    });
}
pub fn load_info(tx: Tx, loc: String) {
    sta(move || {
        let (name, icon) = describe(&loc);
        tx.send(Msg::Info { loc, name, icon });
    });
}

fn matches(name: &[u16], q: &[u16], wild: bool) -> bool {
    let low = |c: u16| char::from_u32(c as u32).and_then(|c| c.to_lowercase().next()).map_or(c, |c| c as u16);
    if !wild {
        return q.len() <= name.len() && name.windows(q.len()).any(|w| w.iter().zip(q).all(|(&a, &b)| low(a) == b));
    }
    let (mut n, mut p, mut star) = (0, 0, None);
    while n < name.len() {
        if p < q.len() && (q[p] == b'?' as u16 || q[p] == low(name[n])) {
            n += 1;
            p += 1;
        } else if p < q.len() && q[p] == b'*' as u16 {
            star = Some((p, n));
            p += 1;
        } else if let Some((sp, sn)) = star {
            p = sp + 1;
            n = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    q[p..].iter().all(|&c| c == b'*' as u16)
}
/// Parallel recursive name search. Stops as soon as `live` moves past `seq`.
pub fn search(tx: Tx, tab: u32, seq: u32, root: String, query: String, hidden: bool, live: Arc<AtomicU32>) {
    std::thread::spawn(move || {
        let q: Vec<u16> = query.trim().to_lowercase().encode_utf16().collect();
        let wild = query.contains(['*', '?']);
        let queue = (Mutex::new((vec![root], 0usize)), Condvar::new());
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    let mut int = Interner { seen: HashMap::new() };
                    let mut l = Listing::default();
                    let mut last = std::time::Instant::now();
                    loop {
                        let dir = {
                            let mut g = queue.0.lock().unwrap();
                            loop {
                                if live.load(SeqCst) != seq {
                                    queue.1.notify_all();
                                    return;
                                }
                                if let Some(d) = g.0.pop() {
                                    g.1 += 1;
                                    break Some(d);
                                }
                                if g.1 == 0 {
                                    break None;
                                }
                                g = queue.1.wait_timeout(g, std::time::Duration::from_millis(50)).unwrap().0;
                            }
                        };
                        let Some(dir) = dir else { break };
                        let mut subs = vec![];
                        let before = l.items.len();
                        let _ = scan(&mut l, &dir, hidden, &mut int, |n, d| {
                            if d {
                                subs.push(join(&dir, &String::from_utf16_lossy(n)));
                            }
                            matches(n, &q, wild)
                        });
                        if l.items.len() == before {
                            l.dirs.pop();
                        }
                        let mut g = queue.0.lock().unwrap();
                        g.0.append(&mut subs);
                        g.1 -= 1;
                        drop(g);
                        queue.1.notify_all();
                        if !l.items.is_empty() && last.elapsed().as_millis() > 80 {
                            tx.send(Msg::Found { tab, seq, part: std::mem::take(&mut l), done: false });
                            last = std::time::Instant::now();
                        }
                    }
                    queue.1.notify_all();
                    tx.send(Msg::Found { tab, seq, part: l, done: false });
                });
            }
        });
        tx.send(Msg::Found { tab, seq, part: Listing::default(), done: true });
    });
}

pub enum Req {
    Kind(u32),
    Icon(u64, String),
    Thumb(u64, String, i32),
}
/// Work queue for icons and thumbnails. Every frame replaces it, so items scrolled past are dropped.
#[derive(Clone)]
pub struct Loader(Arc<(Mutex<Vec<Req>>, Condvar)>);
impl Loader {
    pub fn start(tx: Tx) -> Self {
        let q = Loader(Arc::new((Mutex::new(vec![]), Condvar::new())));
        for _ in 0..3 {
            let (q, tx) = (q.0.clone(), tx.clone());
            sta(move || loop {
                let req = {
                    let mut g = q.0.lock().unwrap();
                    loop {
                        match g.pop() {
                            Some(r) => break r,
                            None => g = q.1.wait(g).unwrap(),
                        }
                    }
                };
                tx.send(match req {
                    Req::Kind(id) => {
                        let (icon, name) = kind_info(id);
                        Msg::Kind { id, icon, name }
                    }
                    Req::Icon(key, path) => Msg::Icon { key, icon: file_icon(&path) },
                    Req::Thumb(key, path, px) => {
                        let (w, h, px) = thumb(&path, px).unwrap_or_default();
                        Msg::Thumb { key, w, h, px }
                    }
                });
            });
        }
        q
    }
    pub fn want(&self, mut reqs: Vec<Req>) {
        reqs.reverse();
        let mut g = self.0.0.lock().unwrap();
        if reqs.is_empty() && g.is_empty() {
            return;
        }
        *g = reqs;
        drop(g);
        self.0.1.notify_all();
    }
}
fn kind_info(id: u32) -> (i32, String) {
    let ext = kind_ext(id);
    let (name, attr) = match id {
        FOLDER => ("folder".into(), FILE_ATTRIBUTE_DIRECTORY),
        1 => ("file".into(), FILE_ATTRIBUTE_NORMAL),
        _ => (format!("x.{ext}"), FILE_ATTRIBUTE_NORMAL),
    };
    let mut fi = SHFILEINFOW::default();
    unsafe {
        SHGetFileInfoW(&hs(&name), attr, Some(&mut fi), size_of::<SHFILEINFOW>() as u32, SHGFI_USEFILEATTRIBUTES | SHGFI_SYSICONINDEX | SHGFI_TYPENAME)
    };
    (fi.iIcon, from_buf(&fi.szTypeName))
}
pub fn type_name(id: u32) -> String {
    static CACHE: LazyLock<Mutex<HashMap<u32, String>>> = LazyLock::new(Default::default);
    if let Some(s) = CACHE.lock().unwrap().get(&id) {
        return s.clone();
    }
    let s = kind_info(id).1;
    CACHE.lock().unwrap().insert(id, s.clone());
    s
}
/// Image-list index in the low 24 bits, overlay (shortcut arrow, sync state) in the high 8.
fn file_icon(path: &str) -> i32 {
    let mut fi = SHFILEINFOW::default();
    unsafe {
        SHGetFileInfoW(&hs(path), Default::default(), Some(&mut fi), size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX | SHGFI_ICON | SHGFI_SMALLICON | SHGFI_OVERLAYINDEX);
        let _ = DestroyIcon(fi.hIcon);
    }
    fi.iIcon
}
fn thumb(path: &str, px: i32) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let f: IShellItemImageFactory = item(path).ok()?.cast().ok()?;
        let size = SIZE { cx: px, cy: px };
        // While another process extracts the same file the shell says "pending" and would hand out an icon.
        const PENDING: HRESULT = HRESULT(0x8004B205u32 as i32);
        let mut got = f.GetImage(size, SIIGBF_THUMBNAILONLY);
        for wait in [40, 80, 160] {
            if !matches!(&got, Err(e) if e.code() == PENDING || e.code() == HRESULT(0x8000000Au32 as i32)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(wait));
            got = f.GetImage(size, SIIGBF_THUMBNAILONLY);
        }
        // Icons top out at 256 pixels; asking for more gives a badly scaled copy.
        let icon = SIZE { cx: px.min(256), cy: px.min(256) };
        let bmp = got.or_else(|_| f.GetImage(icon, SIIGBF_ICONONLY)).ok()?;
        let r = bitmap_bits(bmp);
        let _ = DeleteObject(bmp.into());
        r
    }
}
/// Top-down premultiplied BGRA.
pub fn bitmap_bits(bmp: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut b = BITMAP::default();
        if GetObjectW(bmp.into(), size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as _)) == 0 {
            return None;
        }
        let (w, h) = (b.bmWidth, b.bmHeight.abs());
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let n = GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if n == 0 {
            return None;
        }
        if px.chunks_exact(4).all(|p| p[3] == 0) {
            px.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        }
        Some((w as u32, h as u32, px))
    }
}

/// Watch one folder; Windows posts `WM_FSCHANGE` when anything in it changes.
pub fn watch(hwnd: HWND, old: u32, loc: &str) -> u32 {
    unsafe {
        if old != 0 {
            let _ = SHChangeNotifyDeregister(old);
        }
        let Ok(p) = pidl(loc) else { return 0 };
        let e = SHChangeNotifyEntry { pidl: p.0, fRecursive: false.into() };
        SHChangeNotifyRegister(hwnd, SHCNRF_InterruptLevel | SHCNRF_ShellLevel | SHCNRF_NewDelivery, (SHCNE_DISKEVENTS.0 | SHCNE_DRIVEADD.0 | SHCNE_DRIVEREMOVED.0 | SHCNE_MEDIAINSERTED.0 | SHCNE_MEDIAREMOVED.0) as i32, WM_FSCHANGE, 1, &e)
    }
}

// ---------- operations ----------

fn items_array(paths: &[String]) -> Result<IShellItemArray> {
    let ids: Vec<Pidl> = paths.iter().filter_map(|p| pidl(p).ok()).collect();
    let raw: Vec<*const ITEMIDLIST> = ids.iter().map(|p| p.0 as _).collect();
    unsafe { SHCreateShellItemArrayFromIDLists(&raw) }
}
pub fn data_object(paths: &[String]) -> Result<IDataObject> {
    unsafe { items_array(paths)?.BindToHandler(None, &BHID_DataObject) }
}
fn drop_effect_format() -> u16 {
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) as u16 }
}
fn fmt(cf: u16) -> FORMATETC {
    FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }
}
pub fn copy(paths: &[String], cut: bool) -> Result<()> {
    unsafe { OleSetClipboard(&clip_object(paths, cut)?) }
}
fn clip_object(paths: &[String], cut: bool) -> Result<IDataObject> {
    unsafe {
        let d = data_object(paths)?;
        let g = GlobalAlloc(GMEM_MOVEABLE, 4)?;
        *(GlobalLock(g) as *mut u32) = if cut { DROPEFFECT_MOVE.0 } else { DROPEFFECT_COPY.0 | DROPEFFECT_LINK.0 };
        let _ = GlobalUnlock(g);
        let m = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: g }, pUnkForRelease: Default::default() };
        d.SetData(&fmt(drop_effect_format()), &m, true)?;
        Ok(d)
    }
}
/// Files are only moved when the source asked for a move and nothing else.
fn is_cut(d: &IDataObject) -> bool {
    unsafe {
        let Ok(m) = d.GetData(&fmt(drop_effect_format())) else { return false };
        let p = GlobalLock(m.u.hGlobal) as *const u32;
        let cut = !p.is_null() && *p & (DROPEFFECT_MOVE.0 | DROPEFFECT_COPY.0) == DROPEFFECT_MOVE.0;
        let _ = GlobalUnlock(m.u.hGlobal);
        ReleaseStgMedium(&m as *const _ as *mut _);
        cut
    }
}
/// File system paths in a data object. Empty when it holds anything else.
pub fn files(d: &IDataObject) -> Vec<String> {
    unsafe {
        let Ok(m) = d.GetData(&fmt(CF_HDROP.0)) else { return vec![] };
        let h = HDROP(m.u.hGlobal.0);
        let v = (0..DragQueryFileW(h, u32::MAX, None))
            .map(|i| {
                let mut b = vec![0u16; DragQueryFileW(h, i, None) as usize + 1];
                DragQueryFileW(h, i, Some(&mut b));
                from_buf(&b)
            })
            .collect();
        ReleaseStgMedium(&m as *const _ as *mut _);
        v
    }
}
/// The text Explorer shows when the pointer rests on a file: type, size, date, dimensions...
pub fn tip(tx: Tx, key: u32, path: String, name: Option<String>, dir: bool) {
    sta(move || {
        let mut v: Vec<String> = name.into_iter().collect();
        if dir {
            if let Ok(t) = std::fs::metadata(long(&path)).and_then(|m| m.created()) {
                let t = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64 / 100);
                v.push(format!("Date created: {}", date(t + 116_444_736_000_000_000)));
            }
        } else {
            let q = || -> Result<String> {
                unsafe {
                    let q: IQueryInfo = item(&path)?.BindToHandler(None, &BHID_SFUIObject)?;
                    Ok(take(q.GetInfoTip(QITIPF_USESLOWTIP)?))
                }
            };
            v.extend(q().unwrap_or_default().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()));
        }
        tx.send(Msg::Tip { key, text: v.join("\n") });
    });
}
pub fn load_crumb(tx: Tx, loc: String, hidden: bool) {
    sta(move || {
        let items = subfolders(&loc, hidden);
        tx.send(Msg::Crumb { loc, items });
    });
}
pub fn load_space(tx: Tx, path: String) {
    std::thread::spawn(move || {
        let space = free_space(&path);
        tx.send(Msg::Space { path, space });
    });
}
pub fn can_paste() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() || IsClipboardFormatAvailable(RegisterClipboardFormatW(w!("Shell IDList Array"))).is_ok() }
}
pub fn set_text(s: &str) {
    let w = wide(s);
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
            std::ptr::copy_nonoverlapping(w.as_ptr(), GlobalLock(g) as *mut u16, w.len());
            let _ = GlobalUnlock(g);
            let _ = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(g.0)));
        }
        let _ = CloseClipboard();
    }
}
pub fn get_text() -> Option<String> {
    unsafe {
        OpenClipboard(None).ok()?;
        let r = GetClipboardData(CF_UNICODETEXT.0 as u32).ok().and_then(|h| {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            let s = (!p.is_null()).then(|| PCWSTR(p).to_string().ok()).flatten();
            let _ = GlobalUnlock(g);
            s
        });
        let _ = CloseClipboard();
        r
    }
}

pub enum Op {
    Paste { to: String },
    /// Hand items to Windows' own engine, which can ask for administrator rights: (from, target folder).
    Windows { items: Vec<(String, String)>, mv: bool },
    Delete { paths: Vec<String>, permanent: bool },
    Rename { path: String, to: String },
    NewFolder { dir: String },
    NewFile { dir: String, ext: String },
}
/// Copies and moves use our own engine; the rest runs through IFileOperation, so elevation and the Recycle Bin are the system's own.
pub fn run(tx: Tx, op: Op) {
    sta(move || unsafe {
        let _ = run_op(&tx, op);
    });
}
/// Copy or move a data object into a folder. Returns false if the user cancelled.
unsafe fn paste(tx: &Tx, f: &IFileOperation, d: &IDataObject, mv: bool, to: &str) -> Result<bool> {
    unsafe {
        let undo = FOF_ALLOWUNDO | FOFX_ADDUNDORECORD;
        let dst: IShellItem = SHCreateItemFromIDList(pidl(to)?.0)?;
        let arr: IShellItemArray = SHCreateShellItemArrayFromDataObject(d)?;
        let mut names = vec![];
        let mut same = false;
        for i in 0..arr.GetCount()? {
            let src = take(arr.GetItemAt(i)?.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)?);
            if let Some((dir, n)) = src.rsplit_once('\\') {
                same |= dir.eq_ignore_ascii_case(to.trim_end_matches('\\'));
                names.push(n.to_string());
            }
        }
        if mv && same {
            return Ok(false);
        }
        // Copying into the same folder makes "name - Copy" instead of asking to overwrite.
        f.SetOperationFlags(if same { undo | FOF_RENAMEONCOLLISION } else { undo })?;
        if !same {
            tx.send(Msg::Select(names));
        }
        if mv { f.MoveItems(d, &dst)? } else { f.CopyItems(d, &dst)? }
        f.PerformOperations()?;
        Ok(!f.GetAnyOperationsAborted()?.as_bool())
    }
}
unsafe fn run_op(tx: &Tx, op: Op) -> Result<()> {
    unsafe {
        let f: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        f.SetOwnerWindow(HWND(tx.hwnd as _))?;
        let undo = FOF_ALLOWUNDO | FOFX_ADDUNDORECORD;
        let dst = |p: &str| -> Result<IShellItem> { SHCreateItemFromIDList(pidl(p)?.0) };
        match op {
            Op::Paste { to } => {
                let d = OleGetClipboard()?;
                let mv = is_cut(&d);
                let v = files(&d);
                if copy::can(&v, &to) {
                    let seq = if mv { GetClipboardSequenceNumber() } else { 0 };
                    tx.send(Msg::Start(copy::start(tx.clone(), v, &to, mv), seq));
                    return Ok(());
                }
                if paste(tx, &f, &d, mv, &to)? && mv {
                    let _ = OleSetClipboard(None);
                }
            }
            Op::Windows { items, mv } => {
                f.SetOperationFlags(undo)?;
                for (from, to) in items {
                    if mv { f.MoveItem(&dst(&from)?, &dst(&to)?, None, None)? } else { f.CopyItem(&dst(&from)?, &dst(&to)?, None, None)? }
                }
                f.PerformOperations()?;
            }
            Op::Delete { paths, permanent } => {
                f.SetOperationFlags(if permanent { FOF_WANTNUKEWARNING } else { undo | FOFX_RECYCLEONDELETE | FOF_WANTNUKEWARNING })?;
                f.DeleteItems(&items_array(&paths)?)?;
                f.PerformOperations()?;
            }
            Op::Rename { path, to } => {
                f.SetOperationFlags(undo)?;
                f.RenameItem(&dst(&path)?, &hs(&to), None)?;
                tx.send(Msg::Select(vec![to]));
                f.PerformOperations()?;
            }
            Op::NewFolder { dir } => {
                let name = unique(&dir, "New folder", "");
                tx.send(Msg::Select(vec![name.clone(), "\0rename".into()]));
                if std::fs::create_dir(join(&dir, &name)).is_err() {
                    f.SetOperationFlags(undo)?;
                    f.NewItem(&dst(&dir)?, FILE_ATTRIBUTE_DIRECTORY.0, &hs(&name), None, None)?;
                    f.PerformOperations()?;
                }
            }
            Op::NewFile { dir, ext } => {
                let base = if ext == "txt" { "New Text Document".to_string() } else { format!("New {}", ext.to_uppercase()) };
                let name = unique(&dir, &base, &format!(".{ext}"));
                tx.send(Msg::Select(vec![name.clone(), "\0rename".into()]));
                f.SetOperationFlags(undo)?;
                f.NewItem(&dst(&dir)?, FILE_ATTRIBUTE_NORMAL.0, &hs(&name), None, None)?;
                f.PerformOperations()?;
            }
        }
        Ok(())
    }
}
fn unique(dir: &str, base: &str, ext: &str) -> String {
    (1..)
        .map(|i| if i == 1 { format!("{base}{ext}") } else { format!("{base} ({i}){ext}") })
        .find(|n| std::fs::symlink_metadata(join(dir, n)).is_err())
        .unwrap()
}
pub fn open(hwnd: isize, path: String, verb: Option<&'static str>, args: String, dir: String) {
    sta(move || unsafe {
        let _ = CoAllowSetForegroundWindow(None::<&IUnknown>, None);
        let (p, d, a, v) = (hs(&path), hs(&dir), hs(&args), hs(verb.unwrap_or("")));
        let id = pidl(&path).ok();
        let mut s = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_LOG_USAGE,
            hwnd: HWND(hwnd as _),
            lpFile: PCWSTR(p.as_ptr()),
            lpParameters: PCWSTR(a.as_ptr()),
            lpDirectory: PCWSTR(d.as_ptr()),
            lpVerb: if verb.is_some() { PCWSTR(v.as_ptr()) } else { PCWSTR::null() },
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        if let Some(id) = id.as_ref().filter(|_| args.is_empty()) {
            s.fMask |= SEE_MASK_INVOKEIDLIST;
            s.lpIDList = id.0 as _;
        }
        let _ = ShellExecuteExW(&mut s);
    });
}

fn context_menu(hwnd: HWND, dir: &str, paths: &[String]) -> Result<IContextMenu> {
    unsafe {
        if paths.is_empty() {
            let f: IShellFolder = SHBindToObject(None, pidl(dir)?.0, None)?;
            f.CreateViewObject(hwnd)
        } else {
            items_array(paths)?.BindToHandler(None, &BHID_SFUIObject)
        }
    }
}
fn invoke(m: &IContextMenu, hwnd: HWND, verb: PCSTR, dir: &str, pt: POINT) -> Result<()> {
    let d = std::ffi::CString::new(dir).unwrap_or_default();
    let dw = hs(dir);
    let mut ci = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: 0x4000 | 0x2000_0000, // CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE
        hwnd,
        lpVerb: verb,
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: pt,
        ..Default::default()
    };
    let wide_verb: HSTRING;
    if verb.0 as usize > 0xffff {
        wide_verb = hs(&unsafe { verb.to_string() }.unwrap_or_default());
        ci.lpVerbW = PCWSTR(wide_verb.as_ptr());
    } else {
        ci.lpVerbW = PCWSTR(verb.0 as _);
    }
    if !dir.starts_with("::") {
        ci.lpDirectory = PCSTR(d.as_ptr() as _);
        ci.lpDirectoryW = PCWSTR(dw.as_ptr());
    }
    unsafe { m.InvokeCommand(&ci as *const _ as *const CMINVOKECOMMANDINFO) }
}
/// Run a shell verb ("properties", "pintohome", ...) on the items, or on the folder background.
pub fn verb(hwnd: HWND, dir: &str, paths: &[String], verb: &str) -> Result<()> {
    unsafe {
        let m = context_menu(hwnd, dir, paths)?;
        let h = CreatePopupMenu()?;
        m.QueryContextMenu(h, 0, 1, 0x7fff, CMF_NORMAL).ok()?;
        let v = std::ffi::CString::new(verb).unwrap();
        let r = invoke(&m, hwnd, PCSTR(v.as_ptr() as _), dir, POINT::default());
        let _ = DestroyMenu(h);
        r
    }
}
thread_local! {
    /// Receives owner-draw and submenu messages while the classic menu is open.
    pub static MENU: std::cell::RefCell<Option<IContextMenu3>> = const { std::cell::RefCell::new(None) };
}
/// The full classic menu with every installed shell extension. Returns true if "rename" was picked.
pub fn classic_menu(hwnd: HWND, dir: &str, paths: &[String], pt: POINT) -> bool {
    unsafe {
        let Ok(m) = context_menu(hwnd, dir, paths) else { return false };
        let Ok(h) = CreatePopupMenu() else { return false };
        let _ = m.QueryContextMenu(h, 0, 1, 0x7fff, CMF_NORMAL | CMF_EXPLORE | CMF_CANRENAME);
        MENU.set(m.cast().ok());
        let id = TrackPopupMenuEx(h, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, pt.x, pt.y, hwnd, None).0;
        MENU.set(None);
        let mut rename = false;
        if id > 0 {
            let mut v = [0u8; 64];
            let _ = m.GetCommandString((id - 1) as usize, GCS_VERBA, None, PSTR(v.as_mut_ptr()), 64);
            rename = v.starts_with(b"rename\0");
            if !rename {
                let _ = invoke(&m, hwnd, PCSTR((id - 1) as usize as _), dir, pt);
            }
        }
        let _ = DestroyMenu(h);
        rename
    }
}
pub fn drop_target(loc: &str) -> Option<IDropTarget> {
    unsafe { item(loc).ok()?.BindToHandler(None, &BHID_SFUIObject).ok() }
}

// ---------- formatting and settings ----------

pub fn date(t: u64) -> String {
    let Some(st) = local(t).filter(|_| t != 0) else { return String::new() };
    unsafe {
        let (mut d, mut h) = ([0u16; 64], [0u16; 64]);
        GetDateFormatEx(PCWSTR::null(), DATE_SHORTDATE, Some(&st), PCWSTR::null(), Some(&mut d), PCWSTR::null());
        GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&st), PCWSTR::null(), Some(&mut h));
        format!("{} {}", from_buf(&d), from_buf(&h))
    }
}
fn local(t: u64) -> Option<SYSTEMTIME> {
    unsafe {
        let ft = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
        let (mut utc, mut st) = (SYSTEMTIME::default(), SYSTEMTIME::default());
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut st).ok()?;
        Some(st)
    }
}
/// Days since 1970-01-01 (proleptic Gregorian).
fn day_number(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}
/// Date groups as Explorer names them, relative to today.
pub struct Days {
    today: i64,
    y: i64,
    m: i64,
}
impl Days {
    pub fn now() -> Self {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64 / 100);
        let s = local(t + 116_444_736_000_000_000).unwrap_or_default();
        Self::on(s.wYear as i64, s.wMonth as i64, s.wDay as i64)
    }
    fn on(y: i64, m: i64, d: i64) -> Self {
        Days { today: day_number(y, m, d), y, m }
    }
    pub fn group(&self, t: u64) -> Option<(i64, &'static str)> {
        let s = local(t).filter(|_| t != 0)?;
        Some(self.name(s.wYear as i64, s.wMonth as i64, s.wDay as i64))
    }
    fn name(&self, y: i64, m: i64, d: i64) -> (i64, &'static str) {
        let day = day_number(y, m, d);
        // 1970-01-01 was a Thursday; weeks start on Sunday.
        let week = |d: i64| (d + 4).div_euclid(7);
        let months = (self.y - y) * 12 + self.m - m;
        match self.today - day {
            n if n < 0 => (0, "In the future"),
            0 => (1, "Today"),
            1 => (2, "Yesterday"),
            _ if week(day) == week(self.today) => (3, "Earlier this week"),
            _ if week(day) + 1 == week(self.today) => (4, "Last week"),
            _ if months == 0 => (5, "Earlier this month"),
            _ if months == 1 => (6, "Last month"),
            _ if y == self.y => (7, "Earlier this year"),
            _ => (8, "A long time ago"),
        }
    }
}
pub fn size_kb(n: u64) -> String {
    let mut b = [0u16; 48];
    unsafe { StrFormatKBSizeW(n as i64, &mut b) };
    from_buf(&b)
}
pub fn size_short(n: u64) -> String {
    let mut b = [0u16; 48];
    unsafe { StrFormatByteSizeW(n as i64, &mut b) };
    from_buf(&b)
}
pub fn free_space(path: &str) -> Option<(u64, u64)> {
    let (mut free, mut total) = (0, 0);
    unsafe { GetDiskFreeSpaceExW(&hs(path), Some(&mut free), Some(&mut total), None).ok()? };
    Some((free, total))
}
pub fn reg_dword(key: &str, name: &str) -> Option<u32> {
    let (mut v, mut n) = (0u32, 4u32);
    unsafe { RegGetValueW(HKEY_CURRENT_USER, &hs(key), &hs(name), RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as _), Some(&mut n)).ok().ok()? };
    Some(v)
}
pub fn reg_bytes(key: &str, name: &str) -> Vec<u8> {
    let mut b = vec![0u8; 256];
    let mut n = b.len() as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, &hs(key), &hs(name), RRF_RT_REG_BINARY, None, Some(b.as_mut_ptr() as _), Some(&mut n)) };
    b.truncate(if r.is_ok() { n as usize } else { 0 });
    b
}
pub fn reg_set(key: &str, name: &str, v: u32) {
    unsafe {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, &hs(key), &hs(name), REG_DWORD.0, Some(&v as *const _ as _), 4);
    }
}
fn reg_subkeys(key: &str) -> Vec<String> {
    let mut out = vec![];
    unsafe {
        let mut h = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &hs(key), None, KEY_READ, &mut h).is_err() {
            return out;
        }
        for i in 0.. {
            let mut b = [0u16; 256];
            let mut n = 256;
            if RegEnumKeyExW(h, i, Some(PWSTR(b.as_mut_ptr())), &mut n, None, None, None, None).is_err() {
                break;
            }
            out.push(from_buf(&b));
        }
        let _ = RegCloseKey(h);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::SystemServices::{MK_CONTROL, MK_LBUTTON, MK_SHIFT};
    use std::time::Instant;

    /// Test files stay inside the project, next to the build output.
    fn scratch(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("test-{name}-{}", std::process::id()))
    }
    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }
    #[test]
    fn order_matches_explorer() {
        // StrCmpLogicalW is the comparison Explorer itself uses.
        for dir in ["C:\\Windows\\System32", "C:\\Windows", "C:\\Windows\\WinSxS"] {
            let l = list_dir(dir, true).unwrap();
            let order = sort(&l, Col::Name, false, &|_| String::new());
            let mut wrong = vec![];
            for p in order.windows(2) {
                let (a, b) = (p[0] as usize, p[1] as usize);
                if l.items[a].is_dir() != l.items[b].is_dir() {
                    assert!(l.items[a].is_dir(), "folders must come first");
                    continue;
                }
                let (x, y) = (hs(&l.name_str(a)), hs(&l.name_str(b)));
                if unsafe { StrCmpLogicalW(&x, &y) } > 0 {
                    wrong.push(format!("{x} > {y}"));
                }
            }
            assert!(wrong.is_empty(), "{dir}: {} of {} out of order, e.g. {:?}", wrong.len(), order.len(), &wrong[..wrong.len().min(8)]);
        }
    }
    #[test]
    fn listing_matches_std() {
        let l = list_dir("C:\\Windows\\System32", true).unwrap();
        let mut a: Vec<String> = (0..l.items.len()).map(|i| l.name_str(i)).collect();
        let mut b: Vec<String> = std::fs::read_dir("C:\\Windows\\System32")
            .unwrap()
            .flatten()
            .filter(|e| {
                use std::os::windows::fs::MetadataExt;
                e.metadata().is_ok_and(|m| m.file_attributes() & 6 != 6)
            })
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }
    #[test]
    fn localized_names() {
        unsafe { OleInitialize(None).unwrap() };
        let mut l = list_dir("C:\\Windows\\Web\\Wallpaper", false).unwrap();
        let before: Vec<String> = (0..l.items.len()).map(|i| l.path(i)).collect();
        l.localize();
        // Names may change, the paths behind them must not.
        assert_eq!(before, (0..l.items.len()).map(|i| l.path(i)).collect::<Vec<_>>());
        assert!(!l.real.is_empty());
    }
    /// Everything around cut, copy, paste and drop except the real clipboard and mouse.
    #[test]
    fn clipboard_and_drop() {
        let root = scratch("drop");
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        for f in ["cut.txt", "copy.txt", "drop copy.txt", "drop move.txt"] {
            std::fs::write(a.join(f), f).unwrap();
        }
        let s = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
        let (a2, b2) = (a.clone(), b.clone());
        std::thread::spawn(move || unsafe {
            OleInitialize(None).unwrap();
            let (tx, _rx) = std::sync::mpsc::channel();
            let tx = Tx { tx, hwnd: 0, awake: Default::default() };
            for (n, cut) in [("cut.txt", true), ("copy.txt", false)] {
                let d = clip_object(&[s(a2.join(n))], cut).unwrap();
                assert_eq!(is_cut(&d), cut, "{n}");
                assert_eq!(files(&d), [s(a2.join(n))]);
                let f: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).unwrap();
                assert!(paste(&tx, &f, &d, is_cut(&d), &s(b2.clone())).unwrap());
            }
            for (n, keys, want) in [("drop copy.txt", MK_CONTROL, DROPEFFECT_COPY), ("drop move.txt", MK_SHIFT, DROPEFFECT_MOVE)] {
                let d = data_object(&[s(a2.join(n))]).unwrap();
                let t = drop_target(&s(b2.clone())).unwrap();
                let (all, at) = (DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK, POINTL::default());
                let mut e = all;
                t.DragEnter(&d, MK_LBUTTON | keys, at, &mut e).unwrap();
                assert_eq!(e, want, "{n}");
                e = all;
                t.DragOver(MK_LBUTTON | keys, at, &mut e).unwrap();
                assert_eq!(e, want, "{n}");
                e = all;
                t.Drop(&d, keys, at, &mut e).unwrap();
                // The shell may finish the drop on another thread that needs our messages.
                let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while !b2.join(n).exists() && std::time::Instant::now() < until {
                    let mut m = MSG::default();
                    while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        })
        .join()
        .unwrap();
        let names = |p: &std::path::Path| {
            let mut v: Vec<_> = std::fs::read_dir(p).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            v.sort();
            v
        };
        let got = (names(&a), names(&b));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(got.0, ["copy.txt", "drop copy.txt"]);
        assert_eq!(got.1, ["copy.txt", "cut.txt", "drop copy.txt", "drop move.txt"]);
    }
    #[test]
    fn search_skips_links() {
        let root = scratch("search");
        std::fs::create_dir_all(root.join("a\\b")).unwrap();
        for f in ["needle.txt", "a\\Needle 2.txt", "a\\b\\needle.md", "a\\b\\other.txt"] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        // A junction back to the top would loop forever if it were followed.
        let ok = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(root.join("a\\b\\loop")).arg(&root).output().unwrap().status.success();
        assert!(ok);
        let run = |q: &str| {
            let (tx, rx) = std::sync::mpsc::channel();
            let tx = Tx { tx, hwnd: 0, awake: Default::default() };
            search(tx, 1, 7, root.to_string_lossy().into(), q.into(), false, Arc::new(AtomicU32::new(7)));
            let mut n = 0;
            while let Ok(m) = rx.recv_timeout(std::time::Duration::from_secs(10)) {
                let Msg::Found { part, done, .. } = m else { continue };
                n += part.items.len();
                if done {
                    return n;
                }
            }
            panic!("search did not finish");
        };
        let n = (run("needle"), run("*.txt"), run("nothing"));
        std::fs::remove_dir(root.join("a\\b\\loop")).unwrap(); // Only the link itself.
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(n, (3, 3, 0));
    }
    #[test]
    fn file_operations() {
        unsafe { OleInitialize(None).unwrap() };
        let root = scratch("ops");
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("one.txt"), "hello").unwrap();
        let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
        let (t, _rx) = std::sync::mpsc::channel();
        let tx = Tx { tx: t, hwnd: 0, awake: Arc::new(AtomicBool::new(true)) };
        let one = data_object(&[s(&a.join("one.txt"))]).unwrap();
        let go = |d: &IDataObject, mv, to: &std::path::Path| unsafe {
            let f: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).unwrap();
            paste(&tx, &f, d, mv, &s(to)).unwrap()
        };
        assert!(go(&one, false, &b));
        assert_eq!(std::fs::read_to_string(b.join("one.txt")).unwrap(), "hello");
        assert!(a.join("one.txt").exists());
        assert!(go(&one, false, &a));
        assert!(a.join("one - Copy.txt").exists());
        assert!(!go(&one, true, &a), "moving onto itself does nothing");
        unsafe {
            run_op(&tx, Op::Rename { path: s(&b.join("one.txt")), to: "two.txt".into() }).unwrap();
            run_op(&tx, Op::NewFolder { dir: s(&b) }).unwrap();
            run_op(&tx, Op::NewFolder { dir: s(&b) }).unwrap();
            run_op(&tx, Op::NewFile { dir: s(&b), ext: "txt".into() }).unwrap();
        }
        let copy = data_object(&[s(&a.join("one - Copy.txt"))]).unwrap();
        assert!(go(&copy, true, &b));
        assert!(!a.join("one - Copy.txt").exists());
        let l = list_dir(&s(&b), false).unwrap();
        let names: Vec<String> = sort(&l, Col::Name, false, &|_| String::new()).iter().map(|&i| l.name_str(i as usize)).collect();
        assert_eq!(names, ["New folder", "New folder (2)", "New Text Document.txt", "one - Copy.txt", "two.txt"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn thumbnails_keep_aspect() {
        unsafe { OleInitialize(None).unwrap() };
        // A 64x32 24-bit bitmap written by hand.
        let mut b = b"BM".to_vec();
        for v in [54 + 64 * 32 * 3, 0, 54, 40, 64, 32, 1 | 24 << 16, 0, 64 * 32 * 3, 0, 0, 0, 0u32] {
            b.extend(v.to_le_bytes());
        }
        b.extend([40, 120, 220].repeat(64 * 32));
        let dir = scratch("thumb");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.bmp");
        std::fs::write(&p, b).unwrap();
        let (w, h, _) = thumb(&p.to_string_lossy(), 48).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((w, h), (48, 24));
    }
    #[test]
    fn wildcards() {
        assert!(matches(&w("Report.PDF"), &w("port"), false));
        assert!(matches(&w("Report.PDF"), &w("*.pdf"), true));
        assert!(matches(&w("a1b"), &w("a?b"), true));
        assert!(!matches(&w("notes.txt"), &w("*.pdf"), true));
        assert!(!matches(&w("ab"), &w("abc"), false));
    }
    #[test]
    fn date_groups() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2026, 12, 30), 20817);
        let d = Days::on(2026, 12, 30); // a Wednesday
        for (y, m, day, want) in [(2026, 12, 30, "Today"), (2026, 12, 29, "Yesterday"), (2026, 12, 27, "Earlier this week"), (2026, 12, 26, "Last week"), (2026, 12, 19, "Earlier this month"), (2026, 11, 30, "Last month"), (2026, 3, 1, "Earlier this year"), (2025, 12, 30, "A long time ago"), (2027, 1, 1, "In the future")] {
            assert_eq!(d.name(y, m, day).1, want, "{y}-{m}-{day}");
        }
    }
    #[test]
    fn home_paths() {
        let h = std::env::var("USERPROFILE").unwrap();
        assert_eq!(friendly_parent(&format!("{h}\\Desktop\\x\\f.txt")), "Desktop\\x");
        assert_eq!(join("C:\\", "a"), "C:\\a");
        assert_eq!(join("C:\\b", "a"), "C:\\b\\a");
    }
    #[test]
    fn speed() {
        for dir in ["C:\\Windows\\System32", "C:\\Windows\\WinSxS"] {
            let _ = list_dir(dir, true);
            let t = Instant::now();
            let l = list_dir(dir, true).unwrap();
            let a = t.elapsed();
            let o = sort(&l, Col::Name, false, &|_| String::new());
            println!("{dir}: {} items, list {a:?}, sort {:?}", o.len(), t.elapsed() - a);
        }
    }
}
