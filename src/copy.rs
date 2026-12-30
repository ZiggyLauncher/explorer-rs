//! Copy and move engine. Works on many files at once, renames instead of copying when source and
//! target share a drive, and keeps every question ("already exists") until the rest is done.
use crate::shell::{Msg, Tx, join, long};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::*;

const DIR: u32 = FILE_ATTRIBUTE_DIRECTORY.0;
const LINK: u32 = 1 << 31; // Our own bit in `Task::attr`: junction or symbolic link.

/// What to do with a file whose name is already taken.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Clash {
    Ask,
    Replace,
    Skip,
    Both,
}
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Phase {
    #[default]
    Run,
    Ask,
    Done,
}
/// A source folder and the folder it is copied to.
struct Pair {
    src: Vec<u16>,
    dst: Vec<u16>,
}
struct Task {
    at: Arc<Pair>,
    name: Box<[u16]>,
    /// Name in the target folder, when it differs.
    to: Option<Box<[u16]>>,
    size: u64,
    attr: u32,
    how: Clash,
    /// One of the items the user picked, not something inside a folder.
    top: bool,
}
impl Task {
    fn paths(&self) -> (Vec<u16>, Vec<u16>) {
        (sub(&self.at.src, &self.name), sub(&self.at.dst, self.to.as_ref().unwrap_or(&self.name)))
    }
}
#[derive(Default)]
struct State {
    dirs: Vec<Task>,
    files: VecDeque<Task>,
    /// Tasks waiting or running.
    left: usize,
    scanning: usize,
    phase: Phase,
    answer: Option<Clash>,
    clash: Vec<Task>,
    failed: Vec<(Task, String)>,
    /// Source folders to remove after a move, parents first.
    gone: Vec<Vec<u16>>,
    /// Items that did not exist before, for undo: (from, to).
    made: Vec<(String, String)>,
    now: String,
    secs: f64,
}
pub struct Job {
    pub mv: bool,
    /// Target folder.
    pub to: String,
    pub items: usize,
    pub bytes: AtomicU64,
    pub total: AtomicU64,
    pub files: AtomicU64,
    pub count: AtomicU64,
    stop: AtomicBool,
    pause: AtomicBool,
    /// Moves start as renames; set once the system says the drives differ.
    cross: AtomicBool,
    st: Mutex<State>,
    wake: Condvar,
    pub began: Instant,
}
/// What the progress panel shows.
pub struct Status {
    pub phase: Phase,
    pub clashes: usize,
    pub first_clash: String,
    pub failed: usize,
    pub first_failed: String,
    pub now: String,
    pub secs: f64,
}

// ---------- paths ----------

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}
fn s(p: &[u16]) -> String {
    let p = String::from_utf16_lossy(p);
    match p.strip_prefix("\\\\?\\") {
        Some(q) => q.strip_prefix("UNC\\").map_or(q.to_string(), |u| format!("\\\\{u}")),
        None => p,
    }
}
fn sub(dir: &[u16], name: &[u16]) -> Vec<u16> {
    let mut v = Vec::with_capacity(dir.len() + name.len() + 2);
    v.extend_from_slice(dir);
    if v.last() != Some(&(b'\\' as u16)) {
        v.push(b'\\' as u16);
    }
    v.extend_from_slice(name);
    v
}
/// Runs `f` with a zero-terminated copy of the path.
fn z<T>(p: &[u16], f: impl FnOnce(PCWSTR) -> T) -> T {
    let mut v = Vec::with_capacity(p.len() + 1);
    v.extend_from_slice(p);
    v.push(0);
    f(PCWSTR(v.as_ptr()))
}
fn is(e: &Error, codes: &[WIN32_ERROR]) -> bool {
    codes.iter().any(|c| e.code() == c.to_hresult())
}
const TAKEN: [WIN32_ERROR; 2] = [ERROR_FILE_EXISTS, ERROR_ALREADY_EXISTS];

fn attrs(p: &[u16]) -> Option<u32> {
    let a = z(p, |p| unsafe { GetFileAttributesW(p) });
    (a != INVALID_FILE_ATTRIBUTES).then_some(a)
}
/// Two paths can lead to one file: junctions, mapped and substituted drives, shares on this PC.
fn same_file(a: &[u16], b: &[u16]) -> bool {
    let id = |p: &[u16]| unsafe {
        let h = z(p, |p| CreateFileW(p, 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None)).ok()?;
        let mut i = BY_HANDLE_FILE_INFORMATION::default();
        let ok = GetFileInformationByHandle(h, &mut i).is_ok();
        let _ = CloseHandle(h);
        ok.then_some((i.dwVolumeSerialNumber, i.nFileIndexHigh, i.nFileIndexLow))
    };
    id(a).is_some_and(|x| id(b) == Some(x))
}
/// Calls `f` for every entry the pattern matches.
fn find(pat: &[u16], mut f: impl FnMut(&[u16], u32, u64)) -> Result<()> {
    let mut fd = WIN32_FIND_DATAW::default();
    unsafe {
        let h = z(pat, |p| FindFirstFileExW(p, FindExInfoBasic, &mut fd as *mut _ as _, FindExSearchNameMatch, None, FIND_FIRST_EX_LARGE_FETCH))?;
        loop {
            let n = fd.cFileName.iter().position(|&c| c == 0).unwrap_or(260);
            let name = &fd.cFileName[..n];
            let dot = b'.' as u16;
            if name != [dot] && name != [dot, dot] {
                let link = fd.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 && matches!(fd.dwReserved0, 0xa000_0003 | 0xa000_000c);
                f(name, fd.dwFileAttributes & !LINK | if link { LINK } else { 0 }, (fd.nFileSizeHigh as u64) << 32 | fd.nFileSizeLow as u64);
            }
            if FindNextFileW(h, &mut fd).is_err() {
                break;
            }
        }
        let e = GetLastError();
        let _ = FindClose(h);
        // A listing cut short must not look complete: a move would go on to delete the source.
        if e == ERROR_NO_MORE_FILES { Ok(()) } else { Err(e.to_hresult().into()) }
    }
}
/// "name (2).ext", the first one that is free, or with " - Copy" like Explorer does in the same folder.
fn free_name(dir: &[u16], name: &[u16], folder: bool, copy: bool) -> Box<[u16]> {
    let n = String::from_utf16_lossy(name);
    let (base, ext) = match n.rfind('.').filter(|&i| i > 0 && !folder) {
        Some(i) => n.split_at(i),
        None => (n.as_str(), ""),
    };
    let first = if copy { 1 } else { 2 };
    (first..)
        .map(|i| w(&match (copy, i) {
            (true, 1) => format!("{base} - Copy{ext}"),
            (true, _) => format!("{base} - Copy ({i}){ext}"),
            _ => format!("{base} ({i}){ext}"),
        }))
        .find(|c| attrs(&sub(dir, c)).is_none())
        .unwrap()
        .into()
}

// ---------- drives ----------

/// How many files to work on at once: many on SSDs and networks, few where a disk head has to move.
fn width(path: &str) -> usize {
    unsafe {
        let mut root = [0u16; 512];
        if z(&w(path), |p| GetVolumePathNameW(p, &mut root)).is_err() {
            return 4;
        }
        match GetDriveTypeW(PCWSTR(root.as_ptr())) {
            4 => return 8, // DRIVE_REMOTE: mostly waiting for the other side.
            2 | 5 => return 2, // Memory sticks and discs get slower when asked for many things at once.
            _ => {}
        }
        let mut vol = [0u16; 64];
        if GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut vol).is_err() {
            return 4;
        }
        let n = vol.iter().position(|&c| c == 0).unwrap_or(1);
        vol[n - 1] = 0; // The device itself has no trailing backslash.
        let Ok(h) = CreateFileW(PCWSTR(vol.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) else { return 4 };
        // IOCTL_STORAGE_QUERY_PROPERTY, StorageDeviceSeekPenaltyProperty -> { version, size, bool }
        let (q, mut out) = ([7u32, 0, 0], [0u32; 3]);
        let ok = DeviceIoControl(h, 0x2d1400, Some(q.as_ptr() as _), 12, Some(out.as_mut_ptr() as _), 12, None, None).is_ok();
        let _ = CloseHandle(h);
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        if !ok { 4 } else if out[2] & 0xff != 0 { 1 } else { cores.clamp(4, 12) }
    }
}
/// Can we create files here without asking for administrator rights?
pub fn writable(dir: &str) -> bool {
    z(&w(&long(dir)), |p| unsafe {
        // FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY
        let h = CreateFileW(p, 6, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None);
        h.map(|h| CloseHandle(h)).is_ok()
    })
}

// ---------- copying one file ----------

struct Ctx<'a> {
    job: &'a Job,
    seen: u64,
    size: u64,
}
unsafe extern "system" fn progress(m: *const COPYFILE2_MESSAGE, c: *const core::ffi::c_void) -> COPYFILE2_MESSAGE_ACTION {
    unsafe {
        let c = &mut *(c as *mut Ctx);
        if (*m).Type == COPYFILE2_CALLBACK_CHUNK_FINISHED {
            // Alternate streams are copied too but are not part of the file size.
            let t = (*m).Info.ChunkFinished.uliTotalBytesTransferred.min(c.size);
            c.job.bytes.fetch_add(t.saturating_sub(c.seen), SeqCst);
            c.seen = c.seen.max(t);
        }
        c.job.hold();
        if c.job.stop.load(SeqCst) { COPYFILE2_PROGRESS_CANCEL } else { COPYFILE2_PROGRESS_CONTINUE }
    }
}

impl Job {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Waits while paused.
    fn hold(&self) {
        if self.pause.load(SeqCst) {
            let mut g = self.lock();
            while self.pause.load(SeqCst) && !self.stop.load(SeqCst) {
                g = self.wake.wait(g).unwrap_or_else(|e| e.into_inner());
            }
        }
    }
    /// Copies the contents with all streams, dates and attributes. The target must not exist.
    fn copy_file(&self, src: &[u16], dst: &[u16], t: &Task) -> Result<()> {
        let mut c = Ctx { job: self, seen: 0, size: t.size };
        let mut flags = COPY_FILE_FAIL_IF_EXISTS;
        if t.attr & LINK != 0 {
            flags |= COPY_FILE_COPY_SYMLINK;
        }
        let p = COPYFILE2_EXTENDED_PARAMETERS { dwSize: size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32, dwCopyFlags: flags, pfCancel: std::ptr::null_mut(), pProgressRoutine: Some(progress), pvCallbackContext: &mut c as *mut _ as _ };
        let res = z(src, |a| z(dst, |b| unsafe { CopyFile2(a, b, Some(&p)) }));
        match &res {
            Ok(()) => self.bytes.fetch_add(t.size.saturating_sub(c.seen), SeqCst),
            Err(_) => self.bytes.fetch_sub(c.seen, SeqCst),
        };
        res
    }
    /// The old file stays untouched until its replacement is complete.
    fn replace(&self, src: &[u16], dst: &[u16], t: &Task, rename: bool) -> Result<()> {
        let old = attrs(dst);
        if old.is_some_and(|a| a & DIR != 0) {
            return Err(Error::new(ERROR_ALREADY_EXISTS.to_hresult(), "A folder with this name already exists."));
        }
        let swap = |from: &[u16]| {
            if old.is_some_and(|a| a & FILE_ATTRIBUTE_READONLY.0 != 0) {
                let _ = z(dst, |p| unsafe { SetFileAttributesW(p, FILE_ATTRIBUTE_NORMAL) });
            }
            z(from, |a| z(dst, |b| unsafe { MoveFileExW(a, b, MOVEFILE_REPLACE_EXISTING) }))
        };
        if rename {
            return swap(src);
        }
        let mut tmp = dst.to_vec();
        tmp.extend(w(&format!(".{:x}.tmp", std::process::id())));
        self.copy_file(src, &tmp, t)?;
        swap(&tmp).inspect_err(|_| {
            let _ = z(&tmp, |p| unsafe { DeleteFileW(p) });
        })
    }

    // ---------- tasks ----------

    fn fail(&self, t: Task, e: Error) {
        if self.stop.load(SeqCst) {
            return;
        }
        if is(&e, &[ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL]) {
            self.stop.store(true, SeqCst); // Everything after this would fail the same way.
        }
        let m = e.message();
        self.lock().failed.push((t, if m.is_empty() { format!("Error {:#010x}", e.code().0) } else { m }));
    }
    fn made(&self, t: &Task, src: &[u16], dst: &[u16]) {
        if t.top {
            self.lock().made.push((s(src), s(dst)));
        }
    }
    fn work(&self, mut t: Task) {
        if t.how == Clash::Skip {
            self.files.fetch_add(1, SeqCst);
            self.bytes.fetch_add(t.size, SeqCst);
            return;
        }
        if t.how == Clash::Both {
            t.to = Some(free_name(&t.at.dst, &t.name, t.attr & DIR != 0, false));
        }
        let (src, dst) = t.paths();
        if t.how == Clash::Replace && same_file(&src, &dst) {
            // Replacing a file with itself; a move would then delete the only copy.
            return self.work(Task { how: Clash::Skip, ..t });
        }
        if self.mv && !self.cross.load(SeqCst) {
            let res = if t.how == Clash::Replace { self.replace(&src, &dst, &t, true) } else { z(&src, |a| z(&dst, |b| unsafe { MoveFileExW(a, b, MOVE_FILE_FLAGS(0)) })) };
            match res {
                Ok(()) => {
                    self.files.fetch_add(1, SeqCst);
                    self.bytes.fetch_add(t.size, SeqCst);
                    if t.how != Clash::Replace {
                        self.made(&t, &src, &dst);
                    }
                    return;
                }
                Err(e) if is(&e, &[ERROR_NOT_SAME_DEVICE]) => self.cross.store(true, SeqCst),
                // A folder that is already there: merge the contents below.
                Err(e) if is(&e, &TAKEN) && t.attr & DIR != 0 && t.attr & LINK == 0 => {}
                Err(e) if is(&e, &TAKEN) && t.how == Clash::Ask => return self.lock().clash.push(t),
                // OneDrive files that are not on this PC cannot be renamed out of OneDrive.
                Err(e) if (358..=404).contains(&(e.code().0 as u32 & 0xffff)) => {}
                Err(e) => return self.fail(t, e),
            }
        }
        if t.attr & DIR != 0 { self.folder(t, src, dst) } else { self.file(t, src, dst) }
    }
    fn file(&self, t: Task, src: Vec<u16>, dst: Vec<u16>) {
        let res = if t.how == Clash::Replace { self.replace(&src, &dst, &t, false) } else { self.copy_file(&src, &dst, &t) };
        match res {
            Ok(()) => {
                self.files.fetch_add(1, SeqCst);
                if t.how != Clash::Replace {
                    self.made(&t, &src, &dst);
                }
                if self.mv {
                    let del = || z(&src, |p| unsafe { DeleteFileW(p) });
                    let gone = del().or_else(|_| {
                        let _ = z(&src, |p| unsafe { SetFileAttributesW(p, FILE_ATTRIBUTE_NORMAL) });
                        del()
                    });
                    if let Err(e) = gone {
                        self.fail(t, Error::new(e.code(), format!("Copied, but the original could not be removed. {}", e.message())));
                    }
                }
            }
            Err(e) if is(&e, &TAKEN) && t.how != Clash::Replace => self.lock().clash.push(t),
            Err(e) => self.fail(t, e),
        }
    }
    fn folder(&self, t: Task, src: Vec<u16>, dst: Vec<u16>) {
        unsafe {
            if t.attr & LINK != 0 {
                // Copy the link, not what it points to: following it could loop or copy a whole drive.
                match z(&src, |a| z(&dst, |b| CreateDirectoryExW(a, b, None))) {
                    Ok(()) => {
                        self.files.fetch_add(1, SeqCst);
                        self.made(&t, &src, &dst);
                        if self.mv {
                            let _ = z(&src, |p| RemoveDirectoryW(p)); // Removes only the link.
                        }
                    }
                    Err(e) => self.fail(t, e),
                }
                return;
            }
            match z(&dst, |p| CreateDirectoryW(p, None)) {
                Ok(()) => {
                    self.made(&t, &src, &dst);
                    // Hidden, system and read-only (which marks folders with their own icon).
                    if t.attr & 7 != 0 {
                        let _ = z(&dst, |p| SetFileAttributesW(p, FILE_FLAGS_AND_ATTRIBUTES(t.attr & 7)));
                    }
                }
                Err(e) if is(&e, &TAKEN) && attrs(&dst).is_some_and(|a| a & DIR != 0) => {}
                Err(e) => return self.fail(t, e),
            }
        }
        let at = Arc::new(Pair { src, dst });
        let (mut dirs, mut files, mut bytes) = (vec![], vec![], 0);
        let res = find(&sub(&at.src, &[b'*' as u16]), |name, attr, size| {
            let k = Task { at: at.clone(), name: name.into(), to: None, size: if attr & DIR != 0 { 0 } else { size }, attr, how: Clash::Ask, top: false };
            bytes += k.size;
            if attr & DIR != 0 { dirs.push(k) } else { files.push(k) }
        });
        if let Err(e) = res {
            return self.fail(t, e);
        }
        self.total.fetch_add(bytes, SeqCst);
        self.count.fetch_add((files.len() + dirs.iter().filter(|d| d.attr & LINK != 0).count()) as u64, SeqCst);
        let mut g = self.lock();
        g.left += dirs.len() + files.len();
        g.dirs.extend(dirs);
        g.files.extend(files);
        if self.mv {
            g.gone.push(at.src.clone());
        }
        drop(g);
        self.wake.notify_all();
    }
    /// Runs until no task is waiting or running.
    fn drain(&self, threads: usize) {
        std::thread::scope(|sc| {
            for _ in 0..threads {
                sc.spawn(|| {
                    loop {
                        let mut g = self.lock();
                        let t = loop {
                            if self.stop.load(SeqCst) {
                                let n = g.dirs.len() + g.files.len();
                                g.left -= n;
                                g.dirs.clear();
                                g.files.clear();
                            }
                            if g.left == 0 {
                                self.wake.notify_all();
                                return;
                            }
                            if !self.pause.load(SeqCst) {
                                // Look ahead with half of the threads, so the totals are known early.
                                if g.scanning < threads.div_ceil(2) || g.files.is_empty() {
                                    if let Some(t) = g.dirs.pop() {
                                        g.scanning += 1;
                                        break t;
                                    }
                                }
                                if let Some(t) = g.files.pop_front() {
                                    g.now.clear();
                                    g.now.extend(char::decode_utf16(t.name.iter().copied()).map(|c| c.unwrap_or('?')));
                                    break t;
                                }
                            }
                            g = self.wake.wait(g).unwrap_or_else(|e| e.into_inner());
                        };
                        drop(g);
                        let dir = t.attr & DIR != 0;
                        self.work(t);
                        let mut g = self.lock();
                        g.left -= 1;
                        g.scanning -= dir as usize;
                        if g.left == 0 || dir {
                            self.wake.notify_all();
                        }
                    }
                });
            }
        });
    }
    fn run(&self, tx: &Tx, threads: usize) {
        loop {
            self.drain(threads);
            let mut g = self.lock();
            if g.clash.is_empty() || self.stop.load(SeqCst) {
                break;
            }
            g.phase = Phase::Ask;
            drop(g);
            tx.send(Msg::Job);
            let mut g = self.lock();
            let how = loop {
                if self.stop.load(SeqCst) {
                    break Clash::Skip;
                }
                if let Some(a) = g.answer.take() {
                    break a;
                }
                g = self.wake.wait(g).unwrap_or_else(|e| e.into_inner());
            };
            g.phase = Phase::Run;
            let v = std::mem::take(&mut g.clash);
            g.left = v.len();
            for t in v {
                let t = Task { how, ..t };
                if t.attr & DIR != 0 { g.dirs.push(t) } else { g.files.push_back(t) }
            }
        }
        // Only empty folders can be removed, so anything skipped or failed stays where it was.
        let gone = std::mem::take(&mut self.lock().gone);
        for d in gone.iter().rev() {
            z(d, |p| unsafe {
                if RemoveDirectoryW(p).is_err() {
                    let _ = SetFileAttributesW(p, FILE_ATTRIBUTE_NORMAL);
                    let _ = RemoveDirectoryW(p);
                }
            });
        }
        let mut g = self.lock();
        g.secs = self.began.elapsed().as_secs_f64();
        g.phase = Phase::Done;
        drop(g);
        tx.send(Msg::Job);
    }

    // ---------- for the progress panel ----------

    pub fn status(&self) -> Status {
        let g = self.lock();
        Status {
            phase: g.phase,
            clashes: g.clash.len(),
            first_clash: g.clash.first().map_or(String::new(), |t| String::from_utf16_lossy(&t.name)),
            failed: g.failed.len(),
            first_failed: g.failed.first().map_or(String::new(), |(t, e)| format!("{}: {e}", String::from_utf16_lossy(&t.name))),
            now: g.now.clone(),
            secs: g.secs,
        }
    }
    pub fn answer(&self, a: Clash) {
        self.lock().answer = Some(a);
        self.wake.notify_all();
    }
    pub fn cancel(&self) {
        self.stop.store(true, SeqCst);
        drop(self.lock());
        self.wake.notify_all();
    }
    pub fn cancelled(&self) -> bool {
        self.stop.load(SeqCst)
    }
    pub fn set_pause(&self, on: bool) {
        self.pause.store(on, SeqCst);
        drop(self.lock());
        self.wake.notify_all();
    }
    pub fn paused(&self) -> bool {
        self.pause.load(SeqCst)
    }
    /// New items for undo: (from, to).
    pub fn undo(&self) -> Vec<(String, String)> {
        self.lock().made.clone()
    }
    /// Items that failed, with the folder they should have gone to.
    pub fn failures(&self) -> Vec<(String, String)> {
        self.lock().failed.iter().map(|(t, _)| (s(&t.paths().0), s(&t.at.dst))).collect()
    }
}

/// Can this engine do the job? If not (devices, whole drives, protected folders), Windows does it.
pub fn can(paths: &[String], to: &str) -> bool {
    let fs = |p: &str| p.len() > 3 && (p.as_bytes()[1] == b':' || p.starts_with("\\\\")) && !p.starts_with("::");
    !paths.is_empty() && paths.iter().all(|p| fs(p)) && !to.starts_with("::") && std::path::Path::new(to).is_dir() && writable(to)
}
/// Copy or move items into a folder.
pub fn start(tx: Tx, paths: Vec<String>, to: &str, mv: bool) -> Arc<Job> {
    let v = paths.into_iter().map(|p| (p, String::new())).collect();
    launch(tx, v, to, mv, 0)
}
/// Move items back to where they were.
pub fn undo_move(tx: Tx, made: Vec<(String, String)>) -> Arc<Job> {
    let to = made.first().and_then(|m| m.0.rsplit_once('\\')).map_or(String::new(), |p| p.0.into());
    launch(tx, made.into_iter().map(|(a, b)| (b, a)).collect(), &to, true, 0)
}
/// `items`: (source, full target path or empty for the same name in `to`).
fn launch(tx: Tx, items: Vec<(String, String)>, to: &str, mv: bool, threads: usize) -> Arc<Job> {
    let job = Arc::new(Job {
        mv,
        to: to.into(),
        items: items.len(),
        bytes: Default::default(),
        total: Default::default(),
        files: Default::default(),
        count: Default::default(),
        stop: Default::default(),
        pause: Default::default(),
        cross: Default::default(),
        st: Default::default(),
        wake: Default::default(),
        began: Instant::now(),
    });
    let j = job.clone();
    std::thread::spawn(move || {
        let n = if threads > 0 { threads } else { items.first().map_or(4, |p| width(&p.0)).min(width(&j.to)) };
        for (src, dst) in items {
            let Some((dir, name)) = src.trim_end_matches('\\').rsplit_once('\\') else { continue };
            let dst = if dst.is_empty() { join(&j.to, name) } else { dst };
            let (tdir, tname) = dst.rsplit_once('\\').unwrap_or((&j.to, name));
            let folder = |d: &str| w(&long(&if d.ends_with(':') { format!("{d}\\") } else { d.to_string() }));
            let mut t = Task { at: Arc::new(Pair { src: folder(dir), dst: folder(tdir) }), name: w(name).into(), to: (tname != name).then(|| w(tname).into()), size: 0, attr: 0, how: Clash::Ask, top: true };
            let mut found = false;
            let res = find(&t.paths().0, |_, a, sz| {
                found = true;
                (t.attr, t.size) = (a, if a & DIR != 0 { 0 } else { sz });
            });
            if let Err(e) = res {
                j.fail(t, e);
                continue;
            }
            if !found {
                continue;
            }
            let (a, b) = (src.to_lowercase(), dst.to_lowercase());
            if a == b {
                if mv {
                    continue;
                }
                t.to = Some(free_name(&t.at.dst, &t.name, t.attr & DIR != 0, true));
            } else if t.attr & DIR != 0 && t.attr & LINK == 0 && b.starts_with(&(a + "\\")) {
                j.fail(t, Error::new(E_INVALIDARG, "The destination folder is inside the source folder."));
                continue;
            }
            j.total.fetch_add(t.size, SeqCst);
            if t.attr & DIR == 0 || t.attr & LINK != 0 {
                j.count.fetch_add(1, SeqCst);
            }
            let mut g = j.lock();
            g.left += 1;
            if t.attr & DIR != 0 { g.dirs.push(t) } else { g.files.push_back(t) }
        }
        j.run(&tx, n);
    });
    job
}

// ---------- folder sizes ----------

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Size {
    pub bytes: u64,
    pub files: u64,
    pub dirs: u64,
    pub done: bool,
}
/// Adds up a folder with several threads, reporting as it goes. Stops when `live` moves past `key`.
pub fn measure(tx: Tx, path: String, key: u32, live: Arc<AtomicU32>) {
    std::thread::spawn(move || {
        let queue = (Mutex::new((vec![w(&long(&path))], 1usize)), Condvar::new());
        let (bytes, files, dirs) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
        let get = |done| Size { bytes: bytes.load(SeqCst), files: files.load(SeqCst), dirs: dirs.load(SeqCst), done };
        let old = || live.load(SeqCst) != key;
        std::thread::scope(|sc| {
            for _ in 0..width(&path).min(6) {
                sc.spawn(|| {
                    loop {
                        let mut g = queue.0.lock().unwrap();
                        let dir = loop {
                            if g.1 == 0 || old() {
                                queue.1.notify_all();
                                return;
                            }
                            if let Some(d) = g.0.pop() {
                                break d;
                            }
                            g = queue.1.wait(g).unwrap();
                        };
                        drop(g);
                        let (mut subs, mut b, mut n) = (vec![], 0, 0);
                        let _ = find(&sub(&dir, &[b'*' as u16]), |name, attr, size| {
                            if attr & DIR == 0 {
                                b += size;
                                n += 1;
                            } else if attr & LINK == 0 {
                                subs.push(sub(&dir, name));
                            }
                        });
                        bytes.fetch_add(b, SeqCst);
                        files.fetch_add(n, SeqCst);
                        dirs.fetch_add(subs.len() as u64, SeqCst);
                        let mut g = queue.0.lock().unwrap();
                        g.1 = g.1 + subs.len() - 1;
                        g.0.append(&mut subs);
                        drop(g);
                        queue.1.notify_all();
                    }
                });
            }
            let mut g = queue.0.lock().unwrap();
            let mut last = Instant::now();
            while g.1 > 0 && !old() {
                g = queue.1.wait_timeout(g, std::time::Duration::from_millis(100)).unwrap().0;
                if last.elapsed().as_millis() > 100 {
                    last = Instant::now();
                    tx.send(Msg::Size { path: path.clone(), size: get(false) });
                }
            }
        });
        if !old() {
            tx.send(Msg::Size { path: path.clone(), size: get(true) });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn scratch(name: &str) -> PathBuf {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    fn tx() -> Tx {
        let (tx, rx) = std::sync::mpsc::channel();
        std::mem::forget(rx);
        Tx { tx, hwnd: 0, awake: Default::default() }
    }
    fn p(a: &Path) -> String {
        a.to_string_lossy().into()
    }
    fn wait(j: &Job, want: Phase) -> Status {
        let t = Instant::now();
        loop {
            let s = j.status();
            if s.phase == want {
                return s;
            }
            assert!(t.elapsed().as_secs() < 60 && s.phase != Phase::Done, "stuck in {:?}, wanted {want:?}: {}", s.phase, s.first_failed);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    /// Relative path -> contents (None for folders).
    fn tree(root: &Path) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
        let mut out = std::collections::BTreeMap::new();
        let mut todo = vec![root.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let e = e.unwrap();
                let k = p(e.path().strip_prefix(root).unwrap());
                if e.file_type().unwrap().is_dir() {
                    out.insert(k, None);
                    todo.push(e.path());
                } else {
                    out.insert(k, Some(std::fs::read(e.path()).unwrap_or_default()));
                }
            }
        }
        out
    }
    fn sample(dir: &Path) {
        for i in 0..6 {
            let d = dir.join(format!("f{}\\g{i}", i % 3));
            std::fs::create_dir_all(&d).unwrap();
            for k in 0..6 {
                std::fs::write(d.join(format!("{k}.bin")), vec![(i * k) as u8; k * 30001]).unwrap();
            }
        }
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        std::fs::write(dir.join("ünï 📁.txt"), "x").unwrap();
    }

    #[test]
    fn copies_exactly() {
        let r = scratch("copy");
        let a = r.join("a");
        sample(&a);
        // Alternate streams, attributes and dates must survive.
        std::fs::write(a.join("s.txt"), "main").unwrap();
        std::fs::write(p(&a.join("s.txt")) + ":Zone.Identifier", "zone").unwrap();
        Command::new("attrib").args(["+h", "+r"]).arg(a.join("s.txt")).status().unwrap();
        std::fs::create_dir(r.join("to")).unwrap();
        let j = start(tx(), vec![p(&a)], &p(&r.join("to")), false);
        let st = wait(&j, Phase::Done);
        assert_eq!((st.failed, tree(&a) == tree(&r.join("to\\a"))), (0, true));
        assert_eq!(j.bytes.load(SeqCst), j.total.load(SeqCst));
        assert_eq!((j.files.load(SeqCst), j.count.load(SeqCst)), (38, 38));
        let (x, y) = (a.join("s.txt"), r.join("to\\a\\s.txt"));
        assert_eq!(std::fs::read(p(&y) + ":Zone.Identifier").unwrap(), b"zone");
        assert_eq!(attrs(&w(&p(&x))), attrs(&w(&p(&y))));
        assert_eq!(x.metadata().unwrap().modified().unwrap(), y.metadata().unwrap().modified().unwrap());
        assert_eq!(j.undo(), [(p(&a), p(&r.join("to\\a")))]);
        // Same folder: "a - Copy", then "a - Copy (2)".
        for n in ["a - Copy", "a - Copy (2)"] {
            wait(&start(tx(), vec![p(&a)], &p(&r), false), Phase::Done);
            assert_eq!(tree(&a), tree(&r.join(n)));
        }
        // Into itself is refused and nothing is created.
        let j = start(tx(), vec![p(&a)], &p(&a.join("f0")), false);
        assert_eq!((wait(&j, Phase::Done).failed, a.join("f0\\a").exists()), (1, false));
        for f in ["a", "to\\a", "a - Copy", "a - Copy (2)"] {
            Command::new("attrib").arg("-r").arg(r.join(f).join("s.txt")).status().unwrap();
        }
        std::fs::remove_dir_all(&r).unwrap();
    }
    #[test]
    fn asks_at_the_end() {
        let r = scratch("clash");
        for (how, want) in [(Clash::Replace, ["new", "", "2"]), (Clash::Skip, ["old", "", "2"]), (Clash::Both, ["old", "new", "2"])] {
            for mv in [false, true] {
                let (a, b) = (r.join("a"), r.join("b"));
                std::fs::create_dir_all(a.join("d")).unwrap();
                std::fs::create_dir_all(b.join("d")).unwrap();
                std::fs::write(a.join("d\\1.txt"), "new").unwrap();
                std::fs::write(a.join("d\\2.txt"), "2").unwrap();
                std::fs::write(b.join("d\\1.txt"), "old").unwrap();
                std::fs::write(b.join("d\\keep.txt"), "k").unwrap();
                Command::new("attrib").arg("+r").arg(b.join("d\\1.txt")).status().unwrap();
                let j = start(tx(), vec![p(&a.join("d"))], &p(&b), mv);
                let st = wait(&j, Phase::Ask);
                assert_eq!((st.clashes, st.first_clash.as_str()), (1, "1.txt"));
                assert!(b.join("d\\2.txt").exists(), "everything else is done before asking");
                j.answer(how);
                assert_eq!(wait(&j, Phase::Done).failed, 0);
                let read = |n: &str| std::fs::read_to_string(b.join("d").join(n)).unwrap_or_default();
                assert_eq!([read("1.txt"), read("1 (2).txt"), read("2.txt")], want, "{how:?} move={mv}");
                assert_eq!(read("keep.txt"), "k");
                assert!(j.undo().is_empty(), "a merged folder must not be undone as a whole");
                // A move leaves only what was skipped.
                assert_eq!(a.join("d\\1.txt").exists(), !mv || how == Clash::Skip);
                assert_eq!(a.join("d\\2.txt").exists(), !mv);
                assert_eq!(a.join("d").exists(), !mv || how == Clash::Skip);
                assert!(tree(&r).keys().all(|k| !k.ends_with(".tmp")));
                let _ = Command::new("attrib").arg("-r").arg(b.join("d\\1.txt")).status();
                std::fs::remove_dir_all(&a).unwrap();
                std::fs::remove_dir_all(&b).unwrap();
            }
        }
        std::fs::remove_dir_all(&r).unwrap();
    }
    #[test]
    fn moves_and_undoes() {
        let r = scratch("move");
        for cross in [false, true] {
            let (a, b) = (r.join("a"), r.join("b"));
            sample(&a);
            std::fs::create_dir_all(&b).unwrap();
            let before = tree(&a);
            // `cross` forces the copy-then-delete path that moves between drives take.
            let j = launch_as(&a, &b, cross);
            assert_eq!(wait(&j, Phase::Done).failed, 0);
            assert!(!a.exists());
            assert_eq!(tree(&b.join("a")), before);
            assert_eq!(wait(&undo_move(tx(), j.undo()), Phase::Done).failed, 0);
            assert_eq!((tree(&a), b.join("a").exists()), (before, false));
        }
        std::fs::remove_dir_all(&r).unwrap();
    }
    fn launch_as(a: &Path, b: &Path, cross: bool) -> Arc<Job> {
        if !cross {
            return start(tx(), vec![p(a)], &p(b), true);
        }
        let j = Arc::new(Job { mv: true, to: p(b), items: 1, bytes: 0.into(), total: 0.into(), files: 0.into(), count: 0.into(), stop: false.into(), pause: false.into(), cross: true.into(), st: Default::default(), wake: Default::default(), began: Instant::now() });
        let at = Arc::new(Pair { src: w(&p(a.parent().unwrap())), dst: w(&p(b)) });
        let mut g = j.lock();
        g.left = 1;
        g.dirs.push(Task { at, name: w("a").into(), to: None, size: 0, attr: DIR, how: Clash::Ask, top: true });
        drop(g);
        j.run(&tx(), 6);
        j
    }
    #[test]
    fn failures_keep_the_source() {
        let r = scratch("fail");
        let (a, b) = (r.join("a"), r.join("b"));
        sample(&a);
        std::fs::create_dir_all(&b).unwrap();
        // A file someone else has open without sharing can be neither copied nor moved.
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(a.join("f0\\g0\\3.bin")).unwrap();
        let j = launch_as(&a, &b, true);
        let st = wait(&j, Phase::Done);
        assert_eq!(st.failed, 1);
        assert!(st.first_failed.starts_with("3.bin: "), "{}", st.first_failed);
        assert_eq!(j.failures(), [(p(&a.join("f0\\g0\\3.bin")), p(&b.join("a\\f0\\g0")))]);
        drop(held);
        assert_eq!(tree(&a).into_iter().filter(|f| f.1.is_some()).map(|f| f.0).collect::<Vec<_>>(), ["f0\\g0\\3.bin"]);
        assert_eq!(tree(&b).into_iter().filter(|f| f.1.is_some()).count(), 36);
        std::fs::remove_dir_all(&r).unwrap();
    }
    #[test]
    fn links_are_not_followed() {
        let r = scratch("links");
        let (a, out) = (r.join("a"), r.join("outside"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("precious.txt"), "p").unwrap();
        for (l, to) in [("loop", &a), ("away", &out)] {
            assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(a.join(l)).arg(to).output().unwrap().status.success());
        }
        std::fs::create_dir_all(r.join("b")).unwrap();
        std::fs::create_dir_all(r.join("c")).unwrap();
        assert_eq!(wait(&start(tx(), vec![p(&a)], &p(&r.join("b")), false), Phase::Done).failed, 0);
        assert_eq!(std::fs::read_link(r.join("b\\a\\away")).unwrap(), out);
        assert_eq!(launch_as(&a, &r.join("c"), true).status().failed, 0);
        assert!(!a.exists() && out.join("precious.txt").exists());
        for l in ["b\\a\\loop", "b\\a\\away", "c\\a\\loop", "c\\a\\away"] {
            std::fs::remove_dir(r.join(l)).unwrap();
        }
        std::fs::remove_dir_all(&r).unwrap();
    }
    #[test]
    fn never_replaces_a_file_with_itself() {
        let r = scratch("same");
        std::fs::create_dir_all(r.join("a\\d")).unwrap();
        std::fs::write(r.join("a\\d\\only.txt"), "only copy").unwrap();
        assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(r.join("j")).arg(r.join("a")).output().unwrap().status.success());
        for cross in [true, false] {
            let j = Arc::new(Job { mv: true, to: p(&r.join("j")), items: 1, bytes: 0.into(), total: 0.into(), files: 0.into(), count: 0.into(), stop: false.into(), pause: false.into(), cross: cross.into(), st: Default::default(), wake: Default::default(), began: Instant::now() });
            let at = Arc::new(Pair { src: w(&p(&r.join("a"))), dst: w(&p(&r.join("j"))) });
            let mut g = j.lock();
            g.left = 1;
            g.dirs.push(Task { at, name: w("d").into(), to: None, size: 0, attr: DIR, how: Clash::Ask, top: true });
            g.answer = Some(Clash::Replace);
            drop(g);
            j.run(&tx(), 4);
            assert_eq!(std::fs::read(r.join("a\\d\\only.txt")).unwrap(), b"only copy", "cross={cross}");
        }
        std::fs::remove_dir(r.join("j")).unwrap();
        std::fs::remove_dir_all(&r).unwrap();
    }
    #[test]
    fn pause_and_cancel() {
        let r = scratch("pause");
        std::fs::create_dir_all(r.join("b")).unwrap();
        std::fs::write(r.join("big.bin"), vec![7u8; 300 << 20]).unwrap();
        let j = start(tx(), vec![p(&r.join("big.bin"))], &p(&r.join("b")), true);
        assert!(wait(&j, Phase::Done).failed == 0 && r.join("b\\big.bin").exists(), "same drive: a rename");
        let j = start(tx(), vec![p(&r.join("b\\big.bin"))], &p(&r), false);
        j.set_pause(true);
        std::thread::sleep(std::time::Duration::from_millis(150));
        let n = j.bytes.load(SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert_eq!(n, j.bytes.load(SeqCst));
        assert!(j.status().phase == Phase::Run && n < 300 << 20);
        j.cancel();
        assert_eq!(wait(&j, Phase::Done).failed, 0);
        assert!(!r.join("big.bin").exists(), "no half-written file stays behind");
        std::fs::remove_dir_all(&r).unwrap();
    }
    #[test]
    fn measures_folders() {
        let r = scratch("size");
        sample(&r.join("a"));
        assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(r.join("a\\loop")).arg(&r).output().unwrap().status.success());
        let (tx, rx) = std::sync::mpsc::channel();
        measure(Tx { tx, hwnd: 0, awake: Default::default() }, p(&r), 3, Arc::new(3.into()));
        let last = rx.iter().filter_map(|m| if let Msg::Size { size, .. } = m { Some(size) } else { None }).last().unwrap();
        std::fs::remove_dir(r.join("a\\loop")).unwrap();
        assert_eq!(last, Size { bytes: 6 * 15 * 30001 + 1, files: 37, dirs: 11, done: true });
        std::fs::remove_dir_all(&r).unwrap();
    }
    /// Not a test: compares this engine with the one Explorer uses. Run with
    /// `cargo test --release bench -- --ignored --nocapture`, optionally BENCH=small|big, BENCH_N=files or MB.
    #[test]
    #[ignore]
    fn bench() {
        use windows::Win32::System::Com::*;
        use windows::Win32::UI::Shell::*;
        let r = scratch("bench");
        let big = std::env::var("BENCH").is_ok_and(|v| v == "big");
        let n: usize = std::env::var("BENCH_N").ok().and_then(|v| v.parse().ok()).unwrap_or(if big { 1024 } else { 1000 });
        let src = r.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let mut x = 0x9e3779b97f4a7c15u64;
        let mut noise = |n: usize| -> Vec<u8> {
            (0..n.div_ceil(8)).flat_map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x.to_le_bytes() }).take(n).collect()
        };
        let t = Instant::now();
        if big {
            use std::io::Write;
            let mut f = std::fs::File::create(src.join("big.bin")).unwrap();
            let block = noise(8 << 20);
            (0..n / 8).for_each(|_| f.write_all(&block).unwrap());
        } else {
            for i in 0..n {
                let d = src.join(format!("d{}", i / 50));
                std::fs::create_dir_all(&d).unwrap();
                std::fs::write(d.join(format!("{i}.dat")), noise(2000 + i * 7919 % 60000)).unwrap();
            }
        }
        println!("made the source in {:.2} s", t.elapsed().as_secs_f64());
        let windows = |to: &Path| {
            let (a, b) = (p(&src), p(to));
            std::thread::spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let f: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).unwrap();
                f.SetOperationFlags(FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).unwrap();
                let it = |p: &str| SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(p), None).unwrap();
                f.CopyItem(&it(&a), &it(&b), None, None).unwrap();
                f.PerformOperations().unwrap();
            })
            .join()
            .unwrap();
        };
        let names = ["Explorer's engine", "robocopy /MT:16", "ours, 1 thread", "ours, 4 threads", "ours, 8 threads", "ours, 12 threads", "ours, 16 threads", "ours, 24 threads"];
        let mut best = vec![vec![]; names.len()];
        for round in 0..3 {
            for k in 0..names.len() {
                if big && k > 3 {
                    continue;
                }
                let to = r.join(format!("to{round}-{k}"));
                std::fs::create_dir_all(&to).unwrap();
                let t = Instant::now();
                match k {
                    0 => windows(&to),
                    1 => drop(Command::new("robocopy").arg(&src).arg(to.join("src")).args(["/E", "/MT:16", "/NFL", "/NDL", "/NJH", "/NJS", "/NP"]).output().unwrap()),
                    _ => {
                        let j = launch(tx(), vec![(p(&src), String::new())], &p(&to), false, [1, 4, 8, 12, 16, 24][k - 2]);
                        while j.status().phase != Phase::Done {
                            std::thread::sleep(std::time::Duration::from_micros(300));
                        }
                    }
                }
                best[k].push(t.elapsed().as_secs_f64());
                std::fs::remove_dir_all(&to).unwrap();
            }
        }
        for (n, v) in names.iter().zip(&mut best).filter(|b| !b.1.is_empty()) {
            v.sort_by(f64::total_cmp);
            println!("{n:20} median {:6.2} s   ({:.2} - {:.2})", v[v.len() / 2], v[0], v[v.len() - 1]);
        }
        std::fs::remove_dir_all(&r).unwrap();
    }
    #[test]
    fn drive_types() {
        assert!(width("C:\\Windows") >= 1);
        assert!(!writable("C:\\Windows\\System32") || !can(&["C:\\a.txt".into()], "::{x}"));
        assert!(!can(&["D:\\".into()], "C:\\") && !can(&[], "C:\\"));
    }
}
