#![windows_subsystem = "windows"]
//! GameShelf: shows a folder of game shortcuts instantly.
//! Paints from a cache first, then checks the folder in the background.
mod art;
mod cache;
mod glass;
mod icons;
mod panel;
mod pixels;
mod settings;
mod shortcut;
mod simd;
mod steam;

use cache::{Entry, ICON};
use icons::wide;
use panel::{Action, Panel};
use settings::*;
use std::{
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*}, mpsc::{channel, Receiver, Sender}, Arc, Mutex},
    time::Instant,
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{Com::*, LibraryLoader::GetModuleHandleW, Memory::*, SystemInformation::GetSystemTimeAsFileTime, Threading::*},
        UI::{Controls::{Dialogs::*, WM_MOUSELEAVE}, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const WM_WORK: u32 = WM_APP + 1;
/// Clears the message shown at the bottom.
const NOTICE_TIMER: usize = 2;
/// Ends a fade that didn't report back, whatever the reason.
const FADE_TIMER: usize = 3;
/// The pointer has rested on a game long enough to show its picture.
const REST_TIMER: usize = 4;
const FADE_MS: f32 = 420.0;
const CHANGE_MS: u32 = 850;
/// The new picture has faded in completely.
const WM_FADED: u32 = WM_APP + 2;
/// Fade that is running. A newer number stops the older one.
static FADE: AtomicU32 = AtomicU32::new(0);

enum Work {
    List(Vec<Entry>),
    Icon(String, Arc<Vec<u8>>),
    Done(usize, u128, Vec<String>), // icons read, time, files without an icon
    Failed(String),
    Notice(String),
    Launched,
    /// For this shortcut
    Art(String, Box<art::Scene>, u32),
    /// Pictures downloaded: a game's number, or None at the end
    Fetched(Option<u32>),
    Glass(glass::Key, Option<glass::Image>),
}

/// The full-size icon is not kept: only the version at the current size is.
struct Item {
    file: String,
    modified: u64,
    size: u64,
    has_icon: bool,
    name: String,
    lower: String,
    small: Option<Vec<u8>>,
    text_h: i32,
    /// The name as it is drawn, see `ink`
    label: Option<Box<[u8]>>,
}

impl Item {
    fn new(e: &Entry) -> Self {
        let p = Path::new(&e.file);
        let ext = p.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
        let name = match ext.as_str() {
            "url" | "lnk" | "exe" => p.file_stem().unwrap().to_string_lossy().into_owned(),
            _ => e.file.clone(),
        };
        Item { file: e.file.clone(), modified: e.modified, size: e.size, has_icon: e.icon.is_some(),
            lower: name.to_lowercase(), name, small: None, text_h: 0, label: None }
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// The picture behind everything. A new one is drawn once, into the back buffer, which a child
/// window then shows over the old one. Windows and the graphics card fade that child in: while
/// they do, nothing is drawn here. At the end the main window shows the same, and the child hides.
#[derive(Default)]
struct Art {
    now: Option<Box<art::Scene>>,
    /// What `now` was made for
    look: art::Look,
    /// Shortcut that is shown or on its way
    want: Option<String>,
    child: HWND,
    /// Moves the fades along. Sleeps in between.
    worker: Option<Sender<Job>>,
    fading: bool,
    /// Number of the newest load that was started, and of the newest shown
    ticket: u32,
    /// When the last change to another game began
    changed: Option<Instant>,
    came: u32,
    /// The picture has to be made again, even for the same game
    stale: bool,
    /// To be loaded once the fade that is running has ended
    queued: Option<String>,
    /// Better pictures came for the game that was fading in
    better: bool,
    /// The picture was let go when the window was minimised
    dropped: bool,
    /// Game whose pictures are still to be downloaded
    waiting: Option<u32>,
    fetching: bool,
    /// Already looked for missing pictures; again only when the folder changes
    fetched: bool,
    /// Item the pointer rests on
    next: Option<String>,
}

/// What the look of the names depends on; they are drawn again when it changes.
#[derive(PartialEq, Default)]
struct LabelKey(String, [i32; 6], bool);

struct App {
    hwnd: HWND,
    set: Settings,
    panel: Option<Panel>,
    items: Vec<Item>,
    view: Vec<usize>,
    filter: String,
    sel: Option<usize>,
    hover: Option<usize>,
    status: String,
    notice: String,
    pressed: Option<usize>,
    fullscreen: Option<WINDOWPLACEMENT>,
    /// Opacity of each icon pixel when corners are rounded
    /// Only this part of the window is being redrawn
    clip: RECT,
    ui_font: HFONT,
    title_font: HFONT,
    info_font: HFONT,
    glass: Option<glass::Glass>,
    art: Art,
    /// Wallpaper being read on a thread
    glass_wait: Option<glass::Key>,
    dpi: i32,
    w: i32,
    h: i32,
    cols: usize,
    cell: i32,
    margin: i32,
    rows: Vec<(i32, i32)>,
    content: i32,
    scroll: f32,
    target: f32,
    drag: Option<(i32, f32)>,
    labels: LabelKey,
    tracking: bool,
    /// Where the pointer was when the window opened; None once it has moved
    pointer: Option<POINT>,
    dc: HDC,
    bmp: HBITMAP,
    bits: *mut u32,
    font: HFONT,
    line_h: i32,
    tx: Sender<(u32, Work)>,
    rx: Receiver<(u32, Work)>,
    gen: u32,
    busy: bool,
    /// Something changed during a refresh: look once more afterwards
    again: bool,
    first_paint: bool,
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut args = std::env::args_os().skip(1);
        if args.next().is_some_and(|a| a == "--art") {
            if let Some(f) = args.next() {
                art::fetch(Path::new(&f));
            }
            return;
        }
        let arg = std::env::args_os().nth(1).map(PathBuf::from).filter(|p| p.is_dir());
        if arg.is_none() {
            if let Ok(h) = FindWindowW(w!("GameShelfWindow"), None) {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetForegroundWindow(h);
                return;
            }
        }
        com();
        let mut set = Settings::load();
        let window = set.window;
        let folder = arg.or(set.folder.take().filter(|p| p.is_dir())).or_else(|| default_folder());

        let inst = GetModuleHandleW(None).unwrap();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(inst.into()), PCWSTR(1 as _)).unwrap_or_default(),
            lpszClassName: w!("GameShelfWindow"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("GameShelfWindow"), w!("GameShelf"), WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT, CW_USEDEFAULT, 1280, 800, None, None, Some(inst.into()), None) else { return };
        let (tx, rx) = channel();
        let mut pointer = POINT::default();
        let _ = GetCursorPos(&mut pointer);
        let app = Box::into_raw(Box::new(App {
            hwnd, set, panel: None, items: vec![], view: vec![], filter: String::new(), sel: None, hover: None,
            status: String::new(), notice: String::new(), pressed: None, fullscreen: None,
            clip: RECT::default(), ui_font: HFONT::default(), title_font: HFONT::default(), info_font: HFONT::default(), glass: None, art: Art::default(), glass_wait: None, dpi: GetDpiForWindow(hwnd).max(96) as i32, w: 1, h: 1, cols: 1, cell: 1,
            margin: 0, rows: vec![], content: 0, scroll: 0.0, target: 0.0, drag: None, labels: LabelKey::default(), tracking: false, pointer: Some(pointer),
            dc: CreateCompatibleDC(None), bmp: HBITMAP::default(), bits: std::ptr::null_mut(), font: HFONT::default(),
            line_h: 16, tx, rx, gen: 0, busy: false, again: false, first_paint: true,
        }));
        (*app).set_icons();
        (*app).make_font();
        (*app).open(folder);
        (*app).apply();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize);
        let mut show = SW_SHOWMAXIMIZED;
        if let Some((r, max)) = window {
            if !max {
                show = SW_SHOWNORMAL;
            }
            if !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_invalid() {
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        let _ = ShowWindow(hwnd, show);
        let _ = UpdateWindow(hwnd);

        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        while SWITCHING.load(SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

/// Ask, and then put a shortcut into the recycle bin.
unsafe fn delete(app: *mut App, v: usize) {
    let (hwnd, file, name) = {
        let a = &*app;
        let (Some(folder), Some(i)) = (&a.set.folder, a.view.get(v).map(|i| &a.items[*i])) else { return };
        (a.hwnd, folder.join(&i.file), i.name.clone())
    };
    let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let what = if ext == "lnk" || ext == "url" { "Only the shortcut goes to the Recycle Bin. The game itself stays installed." }
        else { "This is not a shortcut but the file itself. It goes to the Recycle Bin." };
    let ask = wide(format!("Remove \"{name}\" from your games?\n\n{what}"));
    if MessageBoxW(Some(hwnd), PCWSTR(ask.as_ptr()), w!("GameShelf"), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) != IDYES {
        return;
    }
    // The list may have changed while the question was open; the file is what counts.
    let next = {
        let a = &*app;
        let at = a.view.iter().position(|i| a.set.folder.as_ref().is_some_and(|f| f.join(&a.items[*i].file) == file));
        at.and_then(|v| a.view.get(v + 1).or_else(|| a.view.get(v.checked_sub(1)?))).map(|i| a.items[*i].file.clone())
    };
    let mut from: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(file.as_os_str()).collect();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW { hwnd, wFunc: FO_DELETE, pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT).0 as u16, ..Default::default() };
    let done = SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() && !file.exists();
    let a = &mut *app;
    if done {
        if let Some(v) = next.and_then(|n| a.view.iter().position(|i| a.items[*i].file == n)) {
            a.select(v);
        }
        a.start_refresh(false);
    } else if file.exists() && !op.fAnyOperationsAborted.as_bool() {
        a.notify("Windows couldn't delete that shortcut".into());
        a.invalidate();
    }
    trim();
}

/// Desktop\Games, if there is one.
unsafe fn default_folder() -> Option<PathBuf> {
    let p = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as _));
    s.map(|s| PathBuf::from(s).join("Games")).filter(|p| p.is_dir())
}

fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    unsafe { StrCmpLogicalW(PCWSTR(wide(a).as_ptr()), PCWSTR(wide(b).as_ptr())) }.cmp(&0)
}

/// Background: list the folder, extract what the cache lacks, save the cache.
fn refresh(folder: PathBuf, known: Vec<(String, u64, u64)>, force: bool, gen: u32, tx: Sender<(u32, Work)>, hwnd: isize) {
    let post = move |tx: &Sender<(u32, Work)>, w: Work| {
        let _ = tx.send((gen, w));
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WORK, WPARAM(0), LPARAM(0));
        }
    };
    let t = Instant::now();
    let mut list = match cache::list(&folder) {
        Ok(l) => l,
        Err(e) => return post(&tx, Work::Failed(format!("Can't read the folder: {e}"))),
    };
    list.sort_by(|a, b| compare(&a.file, &b.file));
    // Nothing changed: the usual case, done without touching the cache file.
    if !force && list.len() == known.len() {
        let mut k: Vec<_> = known.iter().map(|k| (k.0.as_str(), k.1, k.2)).collect();
        let mut l: Vec<_> = list.iter().map(|e| (e.file.as_str(), e.modified, e.size)).collect();
        k.sort();
        l.sort();
        if k == l {
            return post(&tx, Work::Done(0, 0, vec![]));
        }
    }
    // Which icons are still good? Only names and dates are kept from this pass.
    let mut good = std::collections::HashSet::new();
    if !force {
        let now: std::collections::HashMap<&str, (u64, u64)> = list.iter().map(|e| (e.file.as_str(), (e.modified, e.size))).collect();
        let ok = cache::each(&folder, |e| {
            if e.icon.is_some() && now.get(e.file.as_str()) == Some(&(e.modified, e.size)) {
                good.insert(e.file);
            }
        });
        if !ok {
            good.clear();
        }
    }
    let todo: Vec<Entry> = list.iter().filter(|e| !good.contains(&e.file)).cloned().collect();
    let count = list.len();
    post(&tx, Work::List(list));

    // Icons go to the new cache file and the window as they come, so they never pile up in memory.
    let mut out = cache::Writer::new(&folder, count);
    if !good.is_empty() {
        cache::each(&folder, |e| {
            if good.remove(&e.file) {
                write(&mut out, &e);
            }
        });
    }
    let (out, failed, next) = (Mutex::new(out), Mutex::new(vec![]), AtomicUsize::new(0));
    std::thread::scope(|s| {
        for _ in 0..todo.len().min(4) {
            let (tx, todo, next, folder, post, out, failed) = (tx.clone(), &todo, &next, &folder, &post, &out, &failed);
            s.spawn(move || {
                com();
                while let Some(t) = todo.get(next.fetch_add(1, Relaxed)) {
                    let e = Entry { icon: icons::extract(&folder.join(&t.file)).map(Arc::new), ..t.clone() };
                    write(&mut out.lock().unwrap(), &e);
                    match e.icon {
                        Some(p) => post(&tx, Work::Icon(e.file, p)),
                        None => failed.lock().unwrap().push(e.file),
                    }
                }
                com_end();
            });
        }
    });
    if let Err(e) = out.into_inner().unwrap().and_then(|w| w.finish()) {
        post(&tx, Work::Notice(format!("Couldn't save the icon cache: {e}")));
    }
    let failed = failed.into_inner().unwrap();
    post(&tx, Work::Done(todo.len() - failed.len(), t.elapsed().as_millis(), failed));
}

/// After a failed write the error is kept and nothing more is written.
fn write(out: &mut std::io::Result<cache::Writer>, e: &Entry) {
    if let Some(err) = out.as_mut().ok().and_then(|w| w.put(e).err()) {
        *out = Err(err);
    }
}

/// A Steam account is being changed. Nothing else is started meanwhile, and the program
/// doesn't exit halfway, with Steam closed and the game not started.
static SWITCHING: AtomicBool = AtomicBool::new(false);

/// Launch on its own thread so the window never freezes.
/// `account`: Some(0) = find the game's Steam account, Some(id) = use this one, None = leave Steam alone.
fn launch(file: PathBuf, args: Option<String>, account: Option<u64>, gen: u32, tx: Sender<(u32, Work)>, hwnd: isize) {
    if account.is_some() && SWITCHING.swap(true, SeqCst) {
        return;
    }
    std::thread::spawn(move || unsafe {
        com();
        let say = |s: String| {
            let _ = tx.send((gen, Work::Notice(s)));
            let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WORK, WPARAM(0), LPARAM(0));
        };
        let ok = match account.map(|a| steam::prepare(&file, a)) {
            Some(Err(e)) => { say(e); false }
            Some(Ok(Some(s))) => { say(s); true }
            _ => true,
        };
        if ok {
            open(&file, args, gen, &tx, hwnd);
            trim();
        }
        if account.is_some() {
            SWITCHING.store(false, SeqCst);
        }
        com_end();
    });
}

unsafe fn open(file: &Path, args: Option<String>, gen: u32, tx: &Sender<(u32, Work)>, hwnd: isize) {
        let game = args.is_none();
        let (f, a) = (wide(file), args.map(wide));
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            lpFile: PCWSTR(f.as_ptr()),
            lpParameters: a.as_ref().map_or(PCWSTR::null(), |a| PCWSTR(a.as_ptr())),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let done = match ShellExecuteExW(&mut info) {
            Err(e) => Work::Notice(format!("Couldn't open it: {}", e.message())),
            Ok(_) if game => Work::Launched,
            Ok(_) => return,
        };
        let _ = tx.send((gen, done));
        let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WORK, WPARAM(0), LPARAM(0));
}

thread_local!(static COM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// Windows' component system, needed by some of its functions; set up only on threads that do.
pub fn com() {
    if !COM.replace(true) {
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE); }
    }
}

/// At the end of every thread that may have used it
fn com_end() {
    if COM.replace(false) {
        unsafe { CoUninitialize() }
    }
}

/// Give memory left over from a one-off job (dialog, reading icons) back to Windows.
fn trim() {
    unsafe {
        if let Ok(h) = GetProcessHeap() {
            HeapCompact(h, HEAP_FLAGS(0));
        }
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

unsafe fn process_age_ms() -> u64 {
    let (mut c, mut e, mut k, mut u) = Default::default();
    if GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u).is_err() {
        return 0;
    }
    let n = GetSystemTimeAsFileTime();
    let v = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    v(n).saturating_sub(v(c)) / 10_000
}

/// Paint colour c over d with opacity a (0-255). The top byte of c is its transparency.
fn blend(d: u32, c: u32, a: u32) -> u32 {
    let a = a * (255 - (c >> 24)) / 255;
    [0, 8, 16].iter().fold(0, |o, s| o | (((c >> s & 255) * a + (d >> s & 255) * (255 - a) + 127) / 255) << s)
}

fn cref(c: u32) -> COLORREF {
    COLORREF((c & 0xff) << 16 | c & 0xff00 | c >> 16)
}

impl App {
    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }
    fn icon(&self) -> i32 {
        self.px(self.set.v[ICON_SIZE])
    }
    /// Everything above the games: the bar with search and numbers, and the banner
    fn bar(&self) -> i32 {
        self.top() + self.banner()
    }

    fn banner(&self) -> i32 {
        if self.set.on(ART) { self.h * self.set.v[BANNER] / 100 } else { 0 }
    }

    fn top(&self) -> i32 {
        let any = [SEARCH_BAR, SHOW_COUNT, SHOW_TIME].iter().any(|k| self.set.on(*k));
        if any { self.px(48) } else { 0 }
    }

    /// Change one option and show the result at once.
    fn change(&mut self, k: usize, v: i32) {
        if self.set.set(k, v) {
            if k == ICON_SIZE || k == RADIUS {
                self.rescale();
            }
            if k == SORT {
                self.sort();
            }
            if let (GLASS_BLUR, Some(g)) = (k, &mut self.glass) {
                g.blur(v);
            }
            self.apply();
        }
    }

    /// Get the wallpaper if glass is on and it isn't the one already held.
    fn update_glass(&mut self) {
        if !self.set.on(GLASS) {
            self.glass = None;
            return;
        }
        let key = glass::current();
        if self.glass.as_ref().is_some_and(|g| g.key == key) || self.glass_wait.as_ref() == Some(&key) {
            return;
        }
        if let Some(i) = glass::saved(&key) {
            self.glass = Some(glass::Glass::new(key, i, self.set.v[GLASS_BLUR]));
            self.invalidate();
            return;
        }
        self.glass_wait = Some(key.clone());
        let (tx, hwnd) = (self.tx.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || unsafe {
            com();
            let i = glass::decode(&key);
            com_end();
            let _ = tx.send((0, Work::Glass(key, i)));
            let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WORK, WPARAM(0), LPARAM(0));
        });
    }

    /// The pointer or selection is on this item: show its picture if it stays there.
    fn art_for(&mut self, v: Option<usize>) {
        let Some(k) = v.and_then(|v| self.view.get(v)) else { return };
        if self.set.on(ART) {
            self.art.next = Some(self.items[*k].file.clone());
            unsafe { SetTimer(Some(self.hwnd), REST_TIMER, self.art_pause(190), None); }
        }
    }

    /// How long to wait before the next game is shown: a moment, but when skimming over many games
    /// there are at least `CHANGE_MS` from one change to the next. That limits the work per second.
    fn art_pause(&self, least: u32) -> u32 {
        let since = self.art.changed.map_or(CHANGE_MS, |c| c.elapsed().as_millis() as u32);
        CHANGE_MS.saturating_sub(since).max(least)
    }

    fn art_look(&self) -> art::Look {
        let head = self.bar();
        art::Look { w: self.w, head, bg: self.set.v[BACKGROUND] as u32, whole: self.set.on(STYLE),
            blur: self.set.glass(0), ambient: self.set.glass(1), bright: self.set.glass(2), tint: self.set.glass(3),
            tint_color: self.set.glass(4) as u32, shade: self.set.glass(5),
            h: if self.set.on(STYLE) || self.set.v[BLUR] < 100 { self.h } else { 0 },
            logo: (self.px(430).min(self.w / 2), (self.banner() - self.px(110)).clamp(self.px(40), self.px(190))) }
    }

    fn load_art(&mut self, file: String) {
        if self.art.fading {
            // One after the other: a fade is never cut short for the next.
            if self.art.want.as_ref() == Some(&file) { self.art.better = true } else { self.art.queued = Some(file) }
            return;
        }
        let Some(folder) = &self.set.folder else { return };
        let Some(i) = self.items.iter().find(|i| i.file == file) else { return };
        // Main colour of the icon, for games without a picture
        let hint = i.small.as_ref().map_or(0x606060, |p| {
            let c = p.chunks_exact(4).step_by(7).filter(|p| p[3] > 128).max_by_key(|p| {
                let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
                (hi - lo) as u32 * 2 + hi as u32
            });
            c.map_or(0x606060, |c| c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16)
        });
        let (path, title, look) = (folder.join(&file), i.name.clone(), self.art_look());
        let picked = if self.set.accounts.is_empty() { None } else { steam::app_id(&path).and_then(|a| self.set.accounts.get(&a)) };
        let picked = picked.copied().unwrap_or(0);
        let (gen, tx, hwnd) = (self.gen, self.tx.clone(), self.hwnd.0 as isize);
        self.art.look = look.clone();
        if self.art.want.as_ref() != Some(&file) {
            self.art.changed = Some(Instant::now());
        }
        self.art.want = Some(file.clone());
        self.art.waiting = None;
        self.art.ticket += 1;
        let ticket = self.art.ticket;
        std::thread::spawn(move || unsafe {
            let s = art::load(&path, title, picked, &look, hint);
            com_end();
            let _ = tx.send((gen, Work::Art(file, Box::new(s), ticket)));
            let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WORK, WPARAM(0), LPARAM(0));
        });
    }

    fn show_art(&mut self, new: Box<art::Scene>) {
        self.settle();
        // The same game again, with better pictures or another size: no need to fade.
        let same = !std::mem::take(&mut self.art.dropped) && self.art.now.as_ref().is_some_and(|n| n.title == new.title);
        self.art.now = Some(new);
        unsafe {
            if same || self.bits.is_null() || !IsWindowVisible(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() || !self.fade_in() {
                self.invalidate();
            }
        }
    }

    /// Let the window as it should look now fade in over what it shows. False = not possible.
    unsafe fn fade_in(&mut self) -> bool {
        if self.art.child.is_invalid() {
            let inst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(banner_proc), hInstance: inst, lpszClassName: w!("GameShelfBanner"), ..Default::default() });
            self.art.child = CreateWindowExW(WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE, w!("GameShelfBanner"), None, WS_CHILD,
                0, 0, 1, 1, Some(self.hwnd), None, Some(inst), None).unwrap_or_default();
            if self.art.child.is_invalid() {
                return false;
            }
            SetWindowLongPtrW(self.art.child, GWLP_USERDATA, self.dc.0 as isize);
        }
        let child = self.art.child;
        if SetLayeredWindowAttributes(child, COLORREF(0), 0, LWA_ALPHA).is_err() {
            return false;
        }
        // Anything still to be painted belongs to the old picture and is part of the new one.
        self.draw(RECT { left: 0, top: 0, right: self.w, bottom: self.h });
        let _ = GdiFlush();
        let _ = ValidateRect(Some(self.hwnd), None);
        let id = FADE.fetch_add(1, SeqCst) + 1;
        self.art.fading = true;
        SetTimer(Some(self.hwnd), FADE_TIMER, FADE_MS as u32 + 500, None);
        let (c, main) = (child.0 as isize, self.hwnd.0 as isize);
        let _ = SetWindowPos(child, Some(HWND_TOP), 0, 0, self.w, self.h, SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOCOPYBITS);
        let _ = InvalidateRect(Some(child), None, false);
        let _ = UpdateWindow(child);
        // The other thread keeps in step with the screen, whatever else is going on here.
        self.fade_job(Box::new(move || {
            let start = Instant::now();
            let mut last = Instant::now();
            let mut was = 0;
            loop {
                // In step with the screen, but not above some 75 steps a second: more can't be seen.
                while last.elapsed().as_millis() < 13 {
                    let before = Instant::now();
                    if DwmFlush().is_err() || before.elapsed().as_millis() < 2 {
                        std::thread::sleep(std::time::Duration::from_millis(12));
                    }
                }
                last = Instant::now();
                let t = (start.elapsed().as_secs_f32() * 1000.0 / FADE_MS).min(1.0);
                let a = (t * t * (3.0 - 2.0 * t) * 255.0).round() as u8;
                if FADE.load(SeqCst) != id {
                    return;
                }
                if a != was {
                    let _ = SetLayeredWindowAttributes(HWND(c as _), COLORREF(0), a, LWA_ALPHA);
                    was = a;
                }
                if t >= 1.0 {
                    break;
                }
            }
            let _ = PostMessageW(Some(HWND(main as _)), WM_FADED, WPARAM(id as usize), LPARAM(0));
        }));
        true
    }

    fn fade_job(&mut self, job: Job) {
        let queue = self.art.worker.get_or_insert_with(|| {
            let (tx, rx) = channel::<Job>();
            let _ = std::thread::Builder::new().stack_size(256 << 10).spawn(move || rx.into_iter().for_each(|job| job()));
            tx
        });
        let _ = queue.send(job);
    }

    /// End a fade: the main window gets the finished picture, and the child is hidden.
    fn settle(&mut self) {
        if !std::mem::take(&mut self.art.fading) {
            return;
        }
        FADE.fetch_add(1, SeqCst);
        unsafe {
            let _ = KillTimer(Some(self.hwnd), FADE_TIMER);
            let dc = GetDC(Some(self.hwnd));
            let _ = BitBlt(dc, 0, 0, self.w, self.h, Some(self.dc), 0, 0, SRCCOPY);
            let _ = GdiFlush();
            ReleaseDC(Some(self.hwnd), dc);
            // Let that reach the screen before uncovering it.
            let _ = DwmFlush();
            let _ = ShowWindow(self.art.child, SW_HIDE);
            // What is underneath is right already and needn't be painted again.
            let _ = ValidateRect(Some(self.hwnd), None);
            if std::mem::take(&mut self.art.better) && self.art.queued.is_none() {
                self.art.queued = self.art.want.take();
            }
            if let Some(f) = self.art.queued.take() {
                self.art.next.get_or_insert(f);
                SetTimer(Some(self.hwnd), REST_TIMER, self.art_pause(10), None);
            }
        }
    }

    /// Make the banner again for the present size and colours, shortly.
    fn reload_art(&mut self) {
        if self.set.on(ART) {
            let first = || self.view.first().map(|i| self.items[*i].file.clone());
            // The game that is shown, as long as it exists; to begin with, the first of the folder
            let shown = self.art.want.clone().filter(|w| self.items.iter().any(|i| i.file == *w));
            self.art.next = shown.or_else(first);
            // While a slider is dragged this comes again and again, and has to get its turn.
            if !std::mem::replace(&mut self.art.stale, true) {
                unsafe { SetTimer(Some(self.hwnd), REST_TIMER, 60, None); }
            }
        }
    }

    /// Run the helper that downloads all missing pictures.
    fn fetch_art(&mut self) {
        let (Some(folder), Ok(exe)) = (self.set.folder.clone(), std::env::current_exe()) else { return };
        if self.art.fetching || self.art.fetched || !self.set.on(ART) {
            return;
        }
        let Ok(mut c) = std::process::Command::new(exe).arg("--art").arg(folder).stdout(std::process::Stdio::piped()).spawn() else { return };
        (self.art.fetching, self.art.fetched) = (true, true);
        let (gen, tx, hwnd) = (self.gen, self.tx.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            use std::io::BufRead;
            let lines = c.stdout.take().into_iter().flat_map(|o| std::io::BufReader::new(o).lines()).map_while(Result::ok);
            for w in lines.filter_map(|l| l.trim().parse().ok()).map(Some).chain([None]) {
                let _ = tx.send((gen, Work::Fetched(w)));
                unsafe { let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WORK, WPARAM(0), LPARAM(0)); }
            }
            let _ = c.wait();
        });
    }

    fn background(&self, buf: &mut [u32], r: RECT) {
        let c = self.clip;
        let r = RECT { left: r.left.max(c.left), top: r.top.max(c.top), right: r.right.min(c.right), bottom: r.bottom.min(c.bottom) };
        if r.left >= r.right || r.top >= r.bottom {
            return;
        }
        let color = self.set.v[BACKGROUND] as u32;
        if !self.set.on(ART) {
            return self.plain_background(buf, r, color);
        }
        let plain;
        let now = match &self.art.now {
            Some(n) => n.as_ref(),
            None => { plain = art::Scene::plain(color); &plain }
        };
        let rows = art::Rows::new(now, (self.w, self.h), r.left, (r.right - r.left) as usize);
        for y in r.top..r.bottom {
            rows.draw(y, &mut buf[(y * self.w + r.left) as usize..][..(r.right - r.left) as usize]);
        }
    }

    /// Without a game picture: glass or a colour
    fn plain_background(&self, buf: &mut [u32], r: RECT, color: u32) {
        let Some(g) = &self.glass else { return self.fill(buf, r, color) };
        let mut o = POINT::default();
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut o);
            let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut m);
        }
        g.paint(buf, self.w, r, (o.x, o.y), m.rcMonitor, color, self.set.v[GLASS_TINT]);
    }

    /// Bring fonts, sizes, colours and the window in line with the settings.
    fn apply(&mut self) {
        self.update_glass();
        if !self.set.on(ART) {
            self.settle();
            (self.art.now, self.art.want, self.art.next, self.art.queued) = (None, None, None, None);
        } else if self.art.want.is_none() || self.art.look != self.art_look() {
            self.reload_art();
        }
        unsafe {
            self.make_font();
            let dark = self.set.is_dark() as i32;
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
            let (o, ex) = (self.set.v[OPACITY], GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE));
            let layered = WS_EX_LAYERED.0 as isize;
            let want = if o < 100 { ex | layered } else { ex & !layered };
            if want != ex {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, want);
            }
            if o < 100 {
                let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), (o * 255 / 100) as u8, LWA_ALPHA);
            }
        }
        self.measure();
        self.layout();
        self.invalidate();
    }

    /// Reload all icons from the cache at the current size, one at a time.
    fn rescale(&mut self) {
        let Some(folder) = self.set.folder.clone() else { return };
        let at: std::collections::HashMap<String, usize> = self.items.iter().enumerate().map(|(i, t)| (t.file.clone(), i)).collect();
        self.items.iter_mut().for_each(|i| i.small = None);
        cache::each(&folder, |e| {
            if let (Some(i), Some(p)) = (at.get(&e.file), &e.icon) {
                self.items[*i].small = Some(self.fit(p));
            }
        });
    }

    fn sort(&mut self) {
        if self.set.on(SORT) {
            self.items.sort_by(|a, b| b.modified.cmp(&a.modified));
        } else {
            self.items.sort_by(|a, b| compare(&a.file, &b.file));
        }
        self.refilter();
    }

    fn notify(&mut self, s: String) {
        self.notice = s;
        unsafe { SetTimer(Some(self.hwnd), NOTICE_TIMER, 5000, None); }
    }

    fn open(&mut self, folder: Option<PathBuf>) {
        self.gen += 1;
        self.settle();
        let a = &mut self.art;
        (a.now, a.want, a.next, a.queued, a.waiting, a.fetched) = (None, None, None, None, None, false);
        self.busy = false;
        self.set.folder = folder;
        self.filter.clear();
        self.sel = None;
        self.scroll = 0.0;
        self.target = 0.0;
        let mut items = vec![];
        let ok = self.set.folder.as_deref().is_some_and(|f| cache::each(f, |e| {
            let mut i = Item::new(&e);
            i.small = e.icon.map(|p| self.fit(&p));
            items.push(i);
        }));
        self.items = if ok { items } else { vec![] };
        self.measure();
        self.sort();
        let title = self.set.folder.as_ref().and_then(|f| f.file_name()).map(|n| format!("{} - GameShelf", n.to_string_lossy()));
        unsafe { let _ = SetWindowTextW(self.hwnd, PCWSTR(wide(title.as_deref().unwrap_or("GameShelf")).as_ptr())); }
        self.start_refresh(false);
        self.reload_art();
    }

    fn start_refresh(&mut self, force: bool) {
        let Some(folder) = self.set.folder.clone() else { return };
        if self.busy {
            self.again = true;
            return;
        }
        self.busy = true;
        if force {
            self.notify("Reloading icons...".into());
        } else if self.items.is_empty() {
            self.notify("First run: reading icons...".into());
        }
        let known = self.items.iter().map(|i| (i.file.clone(), i.modified, i.size)).collect();
        let (gen, tx, hwnd) = (self.gen, self.tx.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || refresh(folder, known, force, gen, tx, hwnd));
    }

    fn on_work(&mut self) {
        let mut redraw = false;
        while let Ok((gen, w)) = self.rx.try_recv() {
            if let Work::Glass(key, i) = w {
                redraw = true;
                if self.glass_wait.take_if(|k| *k == key).is_some() && self.set.on(GLASS) {
                    match i {
                        Some(i) => self.glass = Some(glass::Glass::new(key, i, self.set.v[GLASS_BLUR])),
                        None => self.notify("Couldn't read the desktop wallpaper".into()),
                    }
                }
                continue;
            }
            if let Work::Fetched(None) = w {
                self.art.fetching = false;
                if let (true, Some(f)) = (self.art.waiting.is_some(), self.art.want.clone()) {
                    self.load_art(f);
                }
                if !self.art.fetched {
                    self.fetch_art(); // games were added meanwhile
                }
            }
            if gen != self.gen {
                continue;
            }
            match w {
                Work::List(list) => {
                    // Games were added or changed: get their pictures right away.
                    self.art.fetched = false;
                    art::forget();
                    self.fetch_art();
                    let sel = self.sel.map(|s| self.items[self.view[s]].file.clone());
                    // Keep showing old icons until the new ones arrive.
                    let mut old: std::collections::HashMap<String, Item> = self.items.drain(..).map(|i| (i.file.clone(), i)).collect();
                    self.items = list.iter().map(|e| {
                        let mut i = Item::new(e);
                        if let Some(o) = old.remove(&e.file) {
                            (i.small, i.has_icon) = (o.small, o.has_icon);
                        }
                        i
                    }).collect();
                    self.measure();
                    self.sort();
                    if let Some(f) = sel {
                        self.sel = self.view.iter().position(|i| self.items[*i].file == f);
                    }
                    if !self.art.want.as_ref().is_some_and(|w| self.items.iter().any(|i| i.file == *w)) {
                        self.reload_art();
                    }
                }
                Work::Icon(file, p) => {
                    let p = self.fit(&p);
                    if let Some(i) = self.items.iter_mut().find(|i| i.file == file) {
                        i.small = Some(p);
                        i.has_icon = true;
                    }
                }
                Work::Done(n, ms, failed) => {
                    self.busy = false;
                    let same = n == 0 && failed.is_empty() && !self.items.is_empty();
                    for i in self.items.iter_mut().filter(|i| failed.contains(&i.file)) {
                        i.has_icon = false;
                        i.small = None;
                    }
                    // The size was changed while icons were still being read.
                    if self.items.iter().any(|i| i.has_icon && i.small.is_none()) {
                        self.rescale();
                    }
                    if std::mem::take(&mut self.again) {
                        self.start_refresh(false);
                    }
                    if same {
                        continue; // nothing new to draw
                    }
                    if n > 0 {
                        trim();
                        self.status = format!("{n} icons read in {ms} ms");
                        self.notice.clear();
                    }
                }
                Work::Failed(s) => {
                    self.busy = false;
                    self.notify(s);
                }
                Work::Notice(s) => self.notify(s),
                Work::Glass(..) => {}
                Work::Art(file, found, ticket) => {
                    if self.art.want.as_ref() == Some(&file) && self.set.on(ART) && ticket > self.art.came {
                        self.art.came = ticket;
                        self.art.waiting = found.missing;
                        if found.missing.is_some() {
                            self.fetch_art();
                        }
                        self.show_art(found);
                    }
                    continue; // only the fade needs drawing
                }
                Work::Fetched(app) => {
                    art::forget();
                    if app.is_some() && app == self.art.waiting {
                        if let Some(f) = self.art.want.clone() {
                            self.load_art(f);
                        }
                    }
                    continue;
                }
                Work::Launched => unsafe {
                    match self.set.v[AFTER_LAUNCH] {
                        1 => { let _ = ShowWindow(self.hwnd, SW_MINIMIZE); }
                        2 => { let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)); }
                        _ => {}
                    }
                },
            }
            redraw = true;
        }
        if redraw {
            self.invalidate();
        }
    }

    /// Redraw everything. A fade under way ends first.
    fn invalidate(&mut self) {
        self.settle();
        unsafe { let _ = InvalidateRect(Some(self.hwnd), None, false); }
    }

    /// Give Windows icons in the exact sizes it draws: 24 px (at 100%) on the taskbar and 16 px in
    /// the title bar. With the usual 32 px one the taskbar would shrink it, and blur it.
    unsafe fn set_icons(&self) {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        for (kind, size) in [(ICON_BIG, self.px(24)), (ICON_SMALL, self.px(16))] {
            if let Ok(h) = LoadImageW(Some(inst.into()), PCWSTR(1 as _), IMAGE_ICON, size, size, LR_SHARED) {
                SendMessageW(self.hwnd, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(h.0 as isize)));
            }
        }
    }

    /// Same font Explorer uses for icon titles.
    unsafe fn make_font(&mut self) {
        let mut lf = LOGFONTW::default();
        let _ = SystemParametersInfoForDpi(SPI_GETICONTITLELOGFONT.0, size_of::<LOGFONTW>() as u32,
            Some(&mut lf as *mut _ as _), 0, self.dpi as u32);
        let v = &self.set.v;
        lf.lfWidth = 0;
        lf.lfHeight = -(v[FONT_SIZE] * self.dpi / 72);
        lf.lfWeight = if v[BOLD] != 0 { 700 } else { 400 };
        lf.lfItalic = v[ITALIC] as u8;
        if !self.set.font.is_empty() {
            lf.lfFaceName = [0; 32];
            lf.lfCharSet = DEFAULT_CHARSET;
            for (d, c) in lf.lfFaceName[..31].iter_mut().zip(self.set.font.encode_utf16()) {
                *d = c;
            }
        }
        let old = self.font;
        self.font = CreateFontIndirectW(&lf);
        SelectObject(self.dc, self.font.into());
        if !old.is_invalid() {
            let _ = DeleteObject(old.into());
        }
        // The panel keeps its own font, so it stays readable whatever is chosen.
        let mut ui = LOGFONTW { lfHeight: -(9 * self.dpi / 72), lfWeight: 400, lfCharSet: DEFAULT_CHARSET, ..Default::default() };
        for (d, c) in ui.lfFaceName.iter_mut().zip("Segoe UI".encode_utf16()) {
            *d = c;
        }
        let fonts = [(&mut self.ui_font, 9, 400), (&mut self.title_font, 34, 700), (&mut self.info_font, 11, 600)];
        for (font, size, weight) in fonts {
            (ui.lfHeight, ui.lfWeight) = (-(size * self.dpi / 72), weight);
            let old = std::mem::replace(font, CreateFontIndirectW(&ui));
            if !old.is_invalid() {
                let _ = DeleteObject(old.into());
            }
        }
        SetBkMode(self.dc, TRANSPARENT);
        let mut tm = TEXTMETRICW::default();
        let _ = GetTextMetricsW(self.dc, &mut tm);
        self.line_h = tm.tmHeight.max(8);
    }

    fn text_width(&self) -> i32 {
        self.icon().max(self.line_h * 5) + self.px(12)
    }

    /// Height of every label (up to 3 lines); needed when names, zoom or dpi change.
    fn measure(&mut self) {
        let (w, max, dc) = (self.text_width(), self.line_h * self.set.v[LINES], self.dc);
        for i in &mut self.items {
            let mut r = RECT { right: w, ..Default::default() };
            let mut t: Vec<u16> = i.name.encode_utf16().collect();
            unsafe { DrawTextW(dc, &mut t, &mut r, DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX | DT_CALCRECT); }
            i.text_h = r.bottom.min(max);
        }
    }

    fn refilter(&mut self) {
        let f = self.filter.to_lowercase();
        self.view = (0..self.items.len()).filter(|i| self.items[*i].lower.contains(&f)).collect();
        self.sel = (!f.is_empty() && !self.view.is_empty()).then_some(0);
        self.hover = None;
        self.layout();
    }

    fn layout(&mut self) {
        let (icon, pad) = (self.icon(), self.px(10));
        let gap = self.px(self.set.v[SPACING]);
        let min = self.text_width() + gap;
        let avail = (self.w - pad * 3).max(min);
        self.cols = (avail / min) as usize;
        self.cell = avail / self.cols as i32;
        self.margin = pad + (avail - self.cell * self.cols as i32) / 2;
        let mut y = pad;
        self.rows = self.view.chunks(self.cols).map(|r| {
            let h = self.px(8) + gap + icon + r.iter().map(|i| self.items[*i].text_h).max().unwrap_or(0);
            y += h;
            (y - h, h)
        }).collect();
        self.content = y + pad;
        self.scroll_to(self.target, true);
    }

    fn max_scroll(&self) -> f32 {
        (self.content - (self.h - self.bar())).max(0) as f32
    }

    fn scroll_to(&mut self, y: f32, now: bool) {
        self.target = y.clamp(0.0, self.max_scroll());
        if now {
            self.scroll = self.target;
        } else {
            unsafe { SetTimer(Some(self.hwnd), 1, 10, None); }
        }
        self.invalidate();
    }

    fn cell_rect(&self, v: usize) -> RECT {
        let (y, h) = self.rows[v / self.cols];
        let left = self.margin + (v % self.cols) as i32 * self.cell;
        let top = y + self.bar() - self.scroll as i32;
        RECT { left, top, right: left + self.cell, bottom: top + h }
    }

    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        if y < self.bar() || x < self.margin || x >= self.margin + self.cell * self.cols as i32 {
            return None;
        }
        let cy = y - self.bar() + self.scroll as i32;
        let row = self.rows.iter().position(|(t, h)| cy >= *t && cy < t + h)?;
        let v = row * self.cols + ((x - self.margin) / self.cell) as usize;
        (v < self.view.len()).then_some(v)
    }

    fn select(&mut self, v: usize) {
        let old = self.sel.replace(v);
        self.redraw_cells([old, self.sel]);
        self.art_for(Some(v));
        let (y, h) = self.rows[v / self.cols];
        let page = (self.h - self.bar()) as f32;
        if (y as f32) < self.target {
            self.scroll_to(y as f32 - self.px(10) as f32, false);
        } else if (y + h) as f32 > self.target + page {
            self.scroll_to((y + h + self.px(10)) as f32 - page, false);
        }
    }

    unsafe fn resize(&mut self, w: i32, h: i32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h,
            biPlanes: 1, biBitCount: 32, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(self.dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else { return };
        SelectObject(self.dc, bmp.into());
        if !self.bmp.is_invalid() {
            let _ = DeleteObject(self.bmp.into());
        }
        (self.bmp, self.bits, self.w, self.h) = (bmp, bits as _, w, h);
        self.layout();
    }

    fn fill(&self, buf: &mut [u32], r: RECT, c: u32) {
        let (l, rr) = (r.left.max(self.clip.left), r.right.min(self.clip.right));
        for y in r.top.max(self.clip.top)..r.bottom.min(self.clip.bottom) {
            if l < rr {
                let line = &mut buf[(y * self.w) as usize..][l as usize..rr as usize];
                if c >> 24 == 0 { line.fill(c) } else { line.iter_mut().for_each(|d| *d = blend(*d, c, 255)) }
            }
        }
    }

    /// Filled rectangle with smooth round corners.
    fn round(&self, buf: &mut [u32], r: RECT, radius: i32, c: u32) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w <= 0 || h <= 0 {
            return;
        }
        let k = radius.min(w / 2).min(h / 2);
        self.fill(buf, RECT { top: r.top + k, bottom: r.bottom - k, ..r }, c);
        for y in (0..k).chain(h - k..h) {
            self.fill(buf, RECT { left: r.left + k, right: r.right - k, top: r.top + y, bottom: r.top + y + 1 }, c);
            for x in (0..k).chain(w - k..w) {
                let (px, py) = (r.left + x, r.top + y);
                if px >= self.clip.left && px < self.clip.right && py >= self.clip.top && py < self.clip.bottom {
                    let a = (pixels::coverage(x, y, w, h, k as f32) * 255.0) as u32;
                    let d = &mut buf[(py * self.w + px) as usize];
                    *d = blend(*d, c, a);
                }
            }
        }
    }

    /// Alpha-blend a premultiplied square icon.
    fn blit(&self, buf: &mut [u32], src: &[u8], n: i32, x0: i32, y0: i32) {
        let c = self.clip;
        let (from, to) = ((c.left - x0).max(0), (c.right - x0).min(n));
        if from >= to {
            return;
        }
        for y in (c.top - y0).max(0)..(c.bottom - y0).min(n) {
            let out = &mut buf[((y0 + y) * self.w + x0 + from) as usize..][..(to - from) as usize];
            simd::over(out, &src[((y * n + from) * 4) as usize..][..((to - from) * 4) as usize]);
        }
    }

    /// An icon at the present size, with the corners cut
    fn fit(&self, full: &[u8]) -> Vec<u8> {
        let n = self.icon();
        let mut px = pixels::resample(full, ICON, n as usize);
        let r = n as f32 * self.set.v[RADIUS] as f32 / 100.0;
        if r > 0.0 {
            for (i, p) in px.chunks_exact_mut(4).enumerate() {
                let k = pixels::coverage(i as i32 % n, i as i32 / n, n, n, r);
                if k < 1.0 {
                    p.iter_mut().for_each(|v| *v = (*v as f32 * k) as u8);
                }
            }
        }
        px
    }

    unsafe fn text(&self, s: &str, mut r: RECT, c: u32, f: DRAW_TEXT_FORMAT) {
        let mut t: Vec<u16> = s.encode_utf16().collect();
        if !t.is_empty() {
            SetTextColor(self.dc, cref(c));
            DrawTextW(self.dc, &mut t, &mut r, f | DT_NOPREFIX);
        }
    }

    fn thumb(&self) -> Option<RECT> {
        let max = self.max_scroll();
        if max <= 0.0 || !self.set.on(SCROLLBAR) {
            return None;
        }
        let page = (self.h - self.bar()) as f32;
        let len = (page * page / self.content as f32).max(self.px(32) as f32);
        let top = self.bar() + (self.scroll / max * (page - len)) as i32;
        Some(RECT { left: self.w - self.px(9), top, right: self.w - self.px(3), bottom: top + len as i32 })
    }

    /// Redraw one part of the window (`area`) into the back buffer.
    unsafe fn draw(&mut self, area: RECT) {
        if self.bits.is_null() {
            return;
        }
        let _ = GdiFlush();
        let buf = std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize);
        self.make_labels();
        let area = RECT { left: area.left.max(0), top: area.top.max(0), right: area.right.min(self.w), bottom: area.bottom.min(self.h) };
        SelectClipRgn(self.dc, None);
        IntersectClipRect(self.dc, area.left, area.top, area.right, area.bottom);
        self.clip = area;
        let s = &self.set;
        let (fg, dim, boxed) = (s.v[TEXT] as u32, s.mix(TEXT, 60), s.over(TEXT, 8));
        let (hover, select) = (s.over(TEXT, 11), s.over(ACCENT, 45));
        self.background(buf, area);
        let (icon, bar, p6, lines) = (self.icon(), self.bar(), self.px(6), s.v[LINES]);
        let picture = self.art.now.as_ref().map_or(0, |n| n.picture());
        // Grid, kept below the top bar
        SaveDC(self.dc);
        IntersectClipRect(self.dc, 0, bar, self.w, self.h);
        self.clip.top = area.top.max(bar);
        let visible: Vec<usize> = (0..self.view.len())
            .filter(|v| {
                let (r, c) = (self.cell_rect(*v), self.clip);
                r.bottom > c.top && r.top < c.bottom && r.right > c.left && r.left < c.right
            })
            .collect();
        for &v in &visible {
            let r = self.cell_rect(v);
            let c = if self.sel == Some(v) { Some(select) } else if self.hover == Some(v) { Some(hover) } else { None };
            if let Some(c) = c {
                self.round(buf, RECT { top: r.top + 1, left: r.left + 1, right: r.right - 1, bottom: r.bottom - 1 }, self.px(6), c);
            }
            let (x, y) = (r.left + (self.cell - icon) / 2, r.top + p6);
            match &self.items[self.view[v]].small {
                Some(s) => self.blit(buf, s, icon, x, y),
                None => self.round(buf, RECT { left: x, top: y, right: x + icon, bottom: y + icon }, icon * s.v[RADIUS] / 100, boxed),
            }
        }
        for &v in &visible {
            let (r, i) = (self.cell_rect(v), &self.items[self.view[v]]);
            if i.small.is_none() {
                let (x, y) = (r.left + (self.cell - self.text_width()) / 2, r.top + p6);
                self.text(&i.name.chars().take(1).collect::<String>(), RECT { left: x, top: y, right: x + self.text_width(), bottom: y + icon },
                    dim, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
        }
        let _ = GdiFlush();
        for &v in visible.iter().filter(|_| lines > 0) {
            let r = self.cell_rect(v);
            let (x, y) = (r.left + (self.cell - self.text_width()) / 2, r.top + p6 + icon + self.px(3));
            let Some(l) = &self.items[self.view[v]].label else { continue };
            if y < picture {
                // A shadow keeps names readable on any picture.
                self.ink(buf, l, x + 1, y + 1, s.v[BACKGROUND] as u32);
            }
            self.ink(buf, l, x, y, fg);
        }
        let _ = RestoreDC(self.dc, -1);
        let _ = GdiFlush();
        if self.set.on(ART) {
            self.soft_edge(buf);
            self.clip = area;
            self.draw_banner(buf);
        }
        self.clip = area;
        let f = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
        let grid_font = SelectObject(self.dc, self.ui_font.into());
        if self.view.is_empty() {
            let msg = if s.folder.is_none() { "Click here to choose your games folder" }
                else if !self.filter.is_empty() { "No game matches. Press Esc to clear the search." }
                else if self.busy { "" } else { "This folder is empty" };
            self.text(msg, RECT { left: 0, top: bar, right: self.w, bottom: self.h }, dim, DT_CENTER | f);
            let _ = GdiFlush();
        }
        if let Some(r) = self.thumb() {
            self.round(buf, r, self.px(3), s.over(TEXT, 28));
        }
        let bar = self.top();
        if bar > 0 {
            self.fill(buf, RECT { left: 0, top: 0, right: self.w, bottom: bar }, s.over(TEXT, 3));
            let (l, t) = (self.px(12), self.px(9));
            if s.on(SEARCH_BAR) {
                let b = RECT { left: l, top: t, right: (l + self.px(340)).min(self.w - l), bottom: bar - t };
                self.round(buf, b, self.px(5), s.over(TEXT, 10));
                let inner = RECT { left: b.left + self.px(10), right: b.right - self.px(10), ..b };
                if self.filter.is_empty() {
                    self.text("Search", inner, dim, f);
                } else {
                    self.text(&format!("{}|", self.filter), inner, fg, f);
                }
            }
            let mut parts = vec![];
            if s.on(SHOW_TIME) && !self.status.is_empty() {
                parts.push(self.status.clone());
            }
            if s.on(SHOW_COUNT) {
                parts.push(if self.view.len() == self.items.len() { format!("{} games", self.items.len()) }
                    else { format!("{} of {} games", self.view.len(), self.items.len()) });
            }
            self.text(&parts.join("   "), RECT { left: l, top: 0, right: self.w - l, bottom: bar }, dim, f | DT_RIGHT);
            let _ = GdiFlush();
        }
        // Without a search bar, typed letters show in a small label; messages use the same spot.
        let typed = !self.filter.is_empty() && !s.on(SEARCH_BAR);
        if typed || !self.notice.is_empty() {
            let t = if self.notice.is_empty() { format!("{}|", self.filter) } else { self.notice.clone() };
            let mut u: Vec<u16> = t.encode_utf16().collect();
            let mut m = RECT::default();
            DrawTextW(self.dc, &mut u, &mut m, DT_SINGLELINE | DT_CALCRECT | DT_NOPREFIX);
            let w = (m.right + self.px(36)).min(self.w);
            let r = RECT { left: (self.w - w) / 2, right: (self.w + w) / 2, top: self.h - self.px(56), bottom: self.h - self.px(20) };
            self.round(buf, r, self.px(18), s.mix(ACCENT, 45));
            self.text(&t, r, fg, DT_CENTER | f);
            let _ = GdiFlush();
        }
        SelectObject(self.dc, grid_font);
        self.draw_panel(buf);
    }

    /// Have Windows draw every name once, and keep how much ink each pixel gets. Putting that on
    /// any background is then many times cheaper than drawing the words again.
    unsafe fn make_labels(&mut self) {
        let v = &self.set.v;
        let dark_ink = (0..3).map(|i| v[TEXT] >> (i * 8) & 255).sum::<i32>() < 384;
        let key = LabelKey(self.set.font.clone(), [v[FONT_SIZE], v[BOLD], v[ITALIC], v[LINES], self.text_width(), self.dpi], dark_ink);
        if key != self.labels {
            self.items.iter_mut().for_each(|i| i.label = None);
            self.labels = key;
        }
        let (w, h) = (self.text_width(), self.line_h * v[LINES]);
        if h <= 0 || self.items.iter().all(|i| i.label.is_some()) {
            return;
        }
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h,
            biPlanes: 1, biBitCount: 32, ..Default::default() };
        let (dc, mut bits) = (CreateCompatibleDC(None), std::ptr::null_mut());
        let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return;
        };
        let old = (SelectObject(dc, bmp.into()), SelectObject(dc, self.font.into()));
        SetBkMode(dc, TRANSPARENT);
        // Windows draws dark words on light ground differently from light ones on dark ground.
        let (paper, turn) = if dark_ink { (0xffffff, 255) } else { (0, 0) };
        SetTextColor(dc, COLORREF(paper ^ 0xffffff));
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
        for i in self.items.iter_mut().filter(|i| i.label.is_none()) {
            px.fill(paper);
            let mut t: Vec<u16> = i.name.encode_utf16().collect();
            let mut r = RECT { left: 0, top: 0, right: w, bottom: h };
            if !t.is_empty() {
                DrawTextW(dc, &mut t, &mut r, DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS | DT_NOPREFIX);
            }
            let _ = GdiFlush();
            // Runs of inked pixels: row, column, how many (highest bit: one byte each, not three), ink
            let mut out: Vec<u8> = vec![];
            for (y, row) in px.chunks_exact(w as usize).enumerate() {
                let inked = |c: u32| c & 0xffffff != paper;
                let mut x = 0;
                while let Some(from) = row[x..].iter().position(|c| inked(*c)).map(|p| x + p) {
                    let to = from + row[from..].iter().position(|c| !inked(*c)).unwrap_or(row.len() - from);
                    let run = row[from..to].iter().map(|c| c.to_le_bytes());
                    let grey = run.clone().all(|c| c[0] == c[1] && c[1] == c[2]);
                    for n in [y as u16, from as u16, (to - from) as u16 | (grey as u16) << 15] {
                        out.extend(n.to_le_bytes());
                    }
                    run.for_each(|c| out.extend(c[..if grey { 1 } else { 3 }].iter().map(|v| v ^ turn)));
                    x = to;
                }
            }
            i.label = Some(out.into());
        }
        SelectObject(dc, old.0);
        SelectObject(dc, old.1);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
    }

    /// Put a name in colour `c` at a place.
    fn ink(&self, buf: &mut [u32], label: &[u8], x0: i32, y0: i32, c: u32) {
        let (clip, c) = (self.clip, c.to_le_bytes());
        let mut at = 0;
        while let Some(head) = label.get(at..at + 6) {
            let n = |i: usize| u16::from_le_bytes([head[i], head[i + 1]]);
            let (y, x, len) = (y0 + n(0) as i32, x0 + n(2) as i32, (n(4) & 0x7fff) as i32);
            let each = if n(4) >> 15 == 1 { 1 } else { 3 };
            let ink = &label[at + 6..][..len as usize * each];
            at += 6 + ink.len();
            let (from, to) = ((clip.left - x).max(0), (clip.right - x).min(len));
            if y < clip.top || y >= clip.bottom || from >= to {
                continue;
            }
            let out = &mut buf[(y * self.w + x + from) as usize..][..(to - from) as usize];
            for (d, k) in out.iter_mut().zip(ink[from as usize * each..].chunks_exact(each)) {
                let was = d.to_le_bytes();
                let v = |i: usize| {
                    let k = k[if each == 1 { 0 } else { i }] as u32;
                    ((was[i] as u32 * (255 - k) + c[i] as u32 * k + 127) / 255) as u8
                };
                *d = u32::from_le_bytes([v(0), v(1), v(2), 0]);
            }
        }
    }

    /// Games scrolling up under the banner disappear softly.
    fn soft_edge(&self, buf: &mut [u32]) {
        let (bar, n, c) = (self.bar(), self.px(26), self.clip);
        if self.scroll < 1.0 || c.left >= c.right {
            return;
        }
        let Some(now) = &self.art.now else { return };
        let mut line = vec![0u32; (c.right - c.left) as usize];
        let rows = art::Rows::new(now, (self.w, self.h), c.left, line.len());
        for y in c.top.max(bar)..c.bottom.min(bar + n) {
            rows.draw(y, &mut line);
            let a = 255 - (255 * (y - bar) / n) as u32;
            for (d, s) in buf[(y * self.w + c.left) as usize..].iter_mut().zip(&line) {
                *d = blend(*d, *s, a);
            }
        }
    }

    /// Logo (or name) and facts of the game
    unsafe fn draw_banner(&self, buf: &mut [u32]) {
        let Some(now) = &self.art.now else { return };
        if self.clip.top >= self.bar() {
            return;
        }
        let s = &self.set;
        let (left, foot) = (self.margin + self.px(12), self.bar() - self.px(26));
        let info = RECT { left, right: self.w - left, top: foot - self.px(22), bottom: foot };
        let base = info.top - self.px(14);
        if let Some(l) = &now.logo {
            let (c, y0) = (self.clip, base - l.h);
            let (from, to) = ((c.left - left).max(0), (c.right - left).min(l.w));
            for y in (c.top - y0).max(0)..(c.bottom - y0).min(l.h).max(0) {
                if from < to {
                    let out = &mut buf[((y0 + y) * self.w + left + from) as usize..][..(to - from) as usize];
                    simd::over(out, &l.px[((y * l.w + from) * 4) as usize..][..((to - from) * 4) as usize]);
                }
            }
        }
        let _ = GdiFlush();
        let shade = s.mix(TEXT, 100);
        let f = DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS;
        let before = SelectObject(self.dc, self.title_font.into());
        if now.logo.is_none() {
            let r = RECT { left: left - self.px(2), right: self.w - left, top: base - self.px(60), bottom: base + self.px(4) };
            self.text(&now.title, r, shade, f | DT_BOTTOM);
        }
        SelectObject(self.dc, self.info_font.into());
        self.text(&now.info, info, s.mix(TEXT, 82), f | DT_VCENTER);
        SelectObject(self.dc, before);
        let _ = GdiFlush();
    }

    /// Redraw only the cells whose highlight changes.
    fn set_hover(&mut self, h: Option<usize>) {
        if h != self.hover {
            let old = std::mem::replace(&mut self.hover, h);
            self.redraw_cells([old, h]);
            if self.set.v[ART] == 1 {
                self.art_for(h);
            }
        }
    }

    /// Redraw only these games, also while a fade is running.
    fn redraw_cells(&mut self, cells: [Option<usize>; 2]) {
        let n = self.view.len();
        for v in cells.into_iter().flatten().filter(|v| *v < n) {
            let r = self.cell_rect(v);
            unsafe {
                if self.art.fading {
                    // Only in the new picture; the old one is on its way out.
                    self.draw(r);
                    let _ = GdiFlush();
                    let _ = InvalidateRect(Some(self.art.child), Some(&r), false);
                } else {
                    let _ = InvalidateRect(Some(self.hwnd), Some(&r), false);
                }
            }
        }
    }

    unsafe fn toggle_fullscreen(&mut self) {
        let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
        let frame = WS_OVERLAPPEDWINDOW.0 as isize;
        if let Some(p) = self.fullscreen.take() {
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, style | frame);
            let _ = SetWindowPlacement(self.hwnd, &p);
            let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
            return;
        }
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetWindowPlacement(self.hwnd, &mut p).is_ok()
            && GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut m).as_bool() {
            self.fullscreen = Some(p);
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, style & !frame);
            let r = m.rcMonitor;
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
        }
    }

    fn move_sel(&mut self, d: isize) {
        if self.view.is_empty() {
            return;
        }
        let last = self.view.len() as isize - 1;
        let n = match self.sel {
            None => if d >= last { last } else { 0 },
            Some(s) => {
                let n = s as isize + d;
                if d.unsigned_abs() == self.cols && n < 0 { s as isize } else { n.clamp(0, last) }
            }
        };
        self.select(n as usize);
    }

    fn play(&mut self, v: usize) {
        let (Some(folder), Some(&k)) = (&self.set.folder, self.view.get(v)) else { return };
        let i = &self.items[k];
        let path = folder.join(&i.file);
        // Only the number of a game with a hand-picked account needs to be known here.
        let picked = if self.set.accounts.is_empty() { None } else { steam::app_id(&path).and_then(|a| self.set.accounts.get(&a)) };
        let account = self.set.on(STEAM).then(|| picked.copied().unwrap_or(0));
        launch(path, None, account, self.gen, self.tx.clone(), self.hwnd.0 as isize);
        self.invalidate();
    }

    fn save_config(&mut self) {
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe { let _ = GetWindowPlacement(self.hwnd, &mut p); }
        let p = self.fullscreen.unwrap_or(p);
        let max = p.showCmd == SW_SHOWMAXIMIZED.0 as u32 || p.flags.contains(WPF_RESTORETOMAXIMIZED);
        self.set.window = Some((p.rcNormalPosition, max));
        self.set.save();
    }
}

unsafe fn pick_folder(hwnd: HWND) -> Option<PathBuf> {
    let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
    d.Show(Some(hwnd)).ok()?;
    let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as _));
    s.map(PathBuf::from)
}

// Dialogs and menus run their own message loop and re-enter wndproc, so no &mut App
// may be alive across them: these take the raw pointer.
unsafe fn choose_folder(app: *mut App) {
    let hwnd = (*app).hwnd;
    if let Some(f) = pick_folder(hwnd) {
        (*app).open(Some(f));
        (*app).save_config();
    }
    trim();
}

unsafe fn new_shortcut(app: *mut App) {
    let (hwnd, s, dpi, font) = ((*app).hwnd, &(*app).set, (*app).dpi, (*app).ui_font);
    let Some(folder) = s.folder.clone() else { return };
    let look = shortcut::Look { bg: s.mix(TEXT, 5), field: s.mix(TEXT, 14), text: s.v[TEXT] as u32, dim: s.mix(TEXT, 60),
        accent: s.v[ACCENT] as u32, dpi, font };
    let dark = s.is_dark();
    shortcut::new_shortcut(hwnd, folder, look, dark);
    trim();
    (*app).start_refresh(false);
}

unsafe fn change_icon(app: *mut App, file: &Path) {
    let Some(icon) = shortcut::pick_icon((*app).hwnd) else { return };
    match shortcut::set_icon(file, &icon) {
        Ok(()) => (*app).start_refresh(false),
        Err(e) => (*app).notify(e),
    }
    trim();
}

unsafe fn change_art(app: *mut App, file: &Path) {
    let picture = shortcut::pick((*app).hwnd, w!("Choose a background"), w!("Pictures"), w!("*.jpg;*.jpeg;*.png;*.bmp;*.webp"));
    if let Some(p) = picture {
        match art::import(Path::new(&p), &art::custom(file)) {
            Ok(()) => if let (Some(n), ()) = (file.file_name(), art::forget()) { (*app).load_art(n.to_string_lossy().into_owned()) },
            Err(_) => (*app).notify("Windows can't open that picture".into()),
        }
    }
    trim();
}

unsafe fn choose_color(app: *mut App, k: usize) {
    static mut CUSTOM: [COLORREF; 16] = [COLORREF(0xffffff); 16];
    let mut c = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: (*app).hwnd,
        rgbResult: cref((*app).set.v[k] as u32),
        lpCustColors: &raw mut CUSTOM as _,
        Flags: CC_FULLOPEN | CC_RGBINIT,
        ..Default::default()
    };
    if ChooseColorW(&mut c).as_bool() {
        (*app).change(k, cref(c.rgbResult.0).0 as i32);
    }
    trim();
}

unsafe fn context_menu(app: *mut App, x: i32, y: i32) {
    let hwnd = (*app).hwnd;
    let file = {
        let app = &mut *app;
        app.sel = app.hit(x, y);
        app.invalidate();
        app.sel.and_then(|v| Some(app.set.folder.as_ref()?.join(&app.items[app.view[v]].file)))
    };
    let game = file.as_deref().and_then(steam::app_id).unwrap_or(0);
    let accounts = if game != 0 { steam::accounts() } else { vec![] };
    let Ok(menu) = CreatePopupMenu() else { return };
    let add = |id: usize, s: PCWSTR| { let _ = AppendMenuW(menu, MF_STRING, id, s); };
    if file.is_some() {
        add(1, w!("Play\tEnter"));
        add(6, w!("Change icon..."));
        if (*app).set.on(ART) {
            add(8, w!("Change background..."));
        }
        add(2, w!("Show in Explorer"));
        add(9, w!("Delete...\tDel"));
        if let Some(sub) = (game != 0 && accounts.len() > 1).then(|| CreatePopupMenu().ok()).flatten() {
            let picked = (*app).set.accounts.get(&game).copied().unwrap_or(0);
            let auto = steam::installed_by(game).and_then(|o| accounts.iter().find(|a| a.id == o));
            let line = |id: usize, on: bool, s: String| {
                // & would underline the next letter
                let _ = AppendMenuW(sub, if on { MF_STRING | MF_CHECKED } else { MF_STRING }, id, PCWSTR(wide(s.replace('&', "&&")).as_ptr()));
            };
            line(1000, picked == 0, auto.map_or("Automatic".into(), |a| format!("Automatic: {}", a.name)));
            for (i, a) in accounts.iter().enumerate() {
                line(1001 + i, picked == a.id, format!("{} ({})", a.name, a.login));
            }
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Steam account"));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    }
    add(7, w!("New shortcut...\tCtrl+N"));
    add(3, w!("Settings...\tF2"));
    add(4, w!("Full screen\tF11"));
    add(5, w!("Reload all icons\tF5"));
    let mut p = POINT { x, y };
    let _ = ClientToScreen(hwnd, &mut p);
    let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None).0;
    let _ = DestroyMenu(menu);
    match (id, file) {
        (1 | 2, Some(f)) => {
            let app = &mut *app;
            let (gen, tx, h) = (app.gen, app.tx.clone(), hwnd.0 as isize);
            if id == 1 {
                if let Some(v) = app.sel { app.play(v) }
            } else {
                launch("explorer.exe".into(), Some(format!("/select,\"{}\"", f.display())), None, gen, tx, h);
            }
        }
        (6, Some(f)) => change_icon(app, &f),
        (7, _) => new_shortcut(app),
        (8, Some(f)) => change_art(app, &f),
        (9, Some(_)) => if let Some(v) = (*app).sel { delete(app, v) },
        (1000.., _) => {
            let s = &mut (*app).set;
            match (id as usize).checked_sub(1001).and_then(|i| accounts.get(i)) {
                Some(a) => { s.accounts.insert(game, a.id); }
                None => { s.accounts.remove(&game); }
            }
            (*app).save_config();
        }
        (3, _) => (*app).toggle_panel(),
        (4, _) => (*app).toggle_fullscreen(),
        (5, _) => (*app).start_refresh(true),
        _ => {}
    }
    (*app).invalidate();
}

extern "system" fn banner_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let from = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                if from != 0 {
                    let mut r = RECT::default();
                    let _ = GetClientRect(hwnd, &mut r);
                    let _ = BitBlt(dc, 0, 0, r.right, r.bottom, Some(HDC(from as _)), 0, 0, SRCCOPY);
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let (x, y) = ((lp.0 & 0xffff) as i16 as i32, (lp.0 >> 16 & 0xffff) as i16 as i32);
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
        match msg {
            WM_SIZE if wp.0 == SIZE_MINIMIZED as usize => {
                // Out of sight, for example while playing: keep no picture.
                let app = &mut *ptr;
                app.settle();
                if let Some(n) = &mut app.art.now {
                    n.drop_picture();
                    app.art.dropped = true;
                }
                trim();
            }
            WM_SIZE => {
                (*ptr).settle();
                (*ptr).resize(x & 0xffff, y & 0xffff);
                if (*ptr).art.now.is_none() || (*ptr).art.dropped || (*ptr).art.look != (*ptr).art_look() {
                    (*ptr).reload_art();
                }
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let app = &mut *ptr;
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let r = ps.rcPaint;
                app.draw(r);
                let _ = BitBlt(dc, r.left, r.top, r.right - r.left, r.bottom - r.top, Some(app.dc), r.left, r.top, SRCCOPY);
                let _ = GdiFlush();
                if app.first_paint {
                    app.first_paint = false;
                    if !app.items.is_empty() {
                        app.status = format!("Opened in {} ms", process_age_ms());
                        app.invalidate_after_paint();
                    }
                }
                let _ = EndPaint(hwnd, &ps);
            }
            WM_WORK if wp.0 == 1 => (*ptr).invalidate(),
            WM_WORK => (*ptr).on_work(),
            WM_FADED => if FADE.load(SeqCst) == wp.0 as u32 { (*ptr).settle() },
            WM_ACTIVATE if wp.0 & 0xffff != 0 => {
                (*ptr).start_refresh(false);
                (*ptr).update_glass();
                // Windows' own handling gives the window the keyboard back, also after minimising.
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_SETTINGCHANGE if wp.0 == SPI_SETDESKWALLPAPER.0 as usize => (*ptr).update_glass(),
            // The picture stays still while the window moves over it.
            WM_MOVE if (*ptr).glass.is_some() => (*ptr).invalidate(),
            WM_TIMER if wp.0 == NOTICE_TIMER => {
                let _ = KillTimer(Some(hwnd), NOTICE_TIMER);
                (*ptr).notice.clear();
                (*ptr).invalidate();
            }
            WM_TIMER if wp.0 == REST_TIMER => {
                let app = &mut *ptr;
                let _ = KillTimer(Some(hwnd), REST_TIMER);
                let stale = std::mem::take(&mut app.art.stale);
                if let Some(f) = app.art.next.take() {
                    if stale || app.art.want.as_ref() != Some(&f) {
                        app.load_art(f);
                    } else {
                        app.art.queued = None; // back on the game that is fading in
                    }
                }
            }
            WM_TIMER if wp.0 == FADE_TIMER => {
                let app = &mut *ptr;
                let _ = KillTimer(Some(hwnd), FADE_TIMER);
                app.settle();
            }
            WM_TIMER => {
                let app = &mut *ptr;
                let d = app.target - app.scroll;
                if d.abs() < 1.0 {
                    app.scroll = app.target;
                    let _ = KillTimer(Some(hwnd), 1);
                } else {
                    app.scroll += d * 0.35;
                }
                app.invalidate();
            }
            WM_MOUSEWHEEL => {
                let app = &mut *ptr;
                let n = (wp.0 >> 16 & 0xffff) as i16 as f32 / 120.0;
                let mut p = POINT { x, y };
                let _ = ScreenToClient(hwnd, &mut p);
                if ctrl {
                    app.change(ICON_SIZE, app.set.v[ICON_SIZE] + if n > 0.0 { 8 } else { -8 });
                } else if app.panel.is_some() && p.x >= app.panel_left() {
                    app.panel_scroll((-n * app.px(90) as f32) as i32);
                } else {
                    app.scroll_to(app.target - n * app.px(120) as f32, false);
                }
            }
            WM_MOUSEMOVE => {
                let app = &mut *ptr;
                if let Some(p) = app.pointer {
                    // Windows sends this for a window that opens under a resting pointer, too.
                    let mut now = POINT::default();
                    if GetCursorPos(&mut now).is_ok() && now == p {
                        return LRESULT(0);
                    }
                    app.pointer = None;
                }
                if app.panel_drag(x) {
                    return LRESULT(0);
                }
                if let Some((y0, s0)) = app.drag {
                    if let Some(t) = app.thumb() {
                        let track = (app.h - app.bar() - (t.bottom - t.top)).max(1) as f32;
                        app.scroll_to(s0 + (y - y0) as f32 / track * app.max_scroll(), true);
                    }
                    return LRESULT(0);
                }
                if !app.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    app.tracking = TrackMouseEvent(&mut t).is_ok();
                }
                let h = if x < app.panel_left() { app.hit(x, y) } else { None };
                app.set_hover(h);
            }
            WM_MOUSELEAVE => {
                (*ptr).tracking = false;
                (*ptr).set_hover(None);
            }
            WM_LBUTTONDOWN => {
                let _ = SetFocus(Some(hwnd));
                if (*ptr).panel.is_some() {
                    if x < (*ptr).panel_left() {
                        (*ptr).toggle_panel();
                        return LRESULT(0);
                    }
                    match (*ptr).panel_click(x, y) {
                        Action::Color(k) => choose_color(ptr, k),
                        Action::Folder => choose_folder(ptr),
                        Action::None => {
                            if (*ptr).panel.as_ref().is_some_and(|p| p.drag.is_some()) {
                                SetCapture(hwnd);
                            }
                        }
                    }
                    return LRESULT(0);
                }
                if (*ptr).set.folder.is_none() {
                    choose_folder(ptr);
                    return LRESULT(0);
                }
                let app = &mut *ptr;
                if x >= app.w - app.px(12) && y >= app.bar() {
                    if let Some(t) = app.thumb() {
                        if y < t.top || y >= t.bottom {
                            let page = (app.h - app.bar()) as f32;
                            app.scroll_to(app.target + if y < t.top { -page } else { page }, false);
                        } else {
                            app.drag = Some((y, app.scroll));
                            SetCapture(hwnd);
                        }
                        return LRESULT(0);
                    }
                }
                let new = app.hit(x, y);
                let old = std::mem::replace(&mut app.sel, new);
                app.pressed = app.sel;
                app.redraw_cells([old, app.sel]);
                app.art_for(app.sel);
            }
            WM_LBUTTONUP => {
                let app = &mut *ptr;
                let pressed = app.pressed.take();
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                } else if let (true, Some(v)) = (app.set.on(SINGLE_CLICK), pressed) {
                    if app.hit(x, y) == Some(v) {
                        app.play(v);
                    }
                }
            }
            WM_CAPTURECHANGED => {
                (*ptr).drag = None;
                if let Some(p) = &mut (*ptr).panel {
                    p.drag = None;
                }
            }
            WM_LBUTTONDBLCLK if (*ptr).panel.is_some() => return wndproc(hwnd, WM_LBUTTONDOWN, wp, lp),
            WM_LBUTTONDBLCLK if !(*ptr).set.on(SINGLE_CLICK) => {
                if let Some(v) = (*ptr).hit(x, y) {
                    (*ptr).play(v);
                }
            }
            WM_RBUTTONUP if x < (*ptr).panel_left() => context_menu(ptr, x, y),
            WM_CHAR => {
                let app = &mut *ptr;
                if wp.0 == 27 && app.panel.is_some() {
                    app.toggle_panel();
                    return LRESULT(0);
                }
                if !app.set.on(TYPE_SEARCH) && !app.set.on(SEARCH_BAR) {
                    return LRESULT(0);
                }
                match char::from_u32(wp.0 as u32) {
                    Some('\u{8}') => { app.filter.pop(); }
                    Some('\u{1b}') => app.filter.clear(),
                    Some(c) if !c.is_control() && !(c == ' ' && app.filter.is_empty()) => app.filter.push(c),
                    _ => return LRESULT(0),
                }
                app.target = 0.0;
                app.refilter();
            }
            WM_KEYDOWN => {
                let app = &mut *ptr;
                let (cols, n) = (app.cols as isize, app.view.len() as isize);
                let page = (app.rows.iter().filter(|r| r.0 + r.1 < app.h - app.bar()).count().max(1) as isize) * cols;
                match VIRTUAL_KEY(wp.0 as u16) {
                    VK_LEFT => app.move_sel(-1),
                    VK_RIGHT => app.move_sel(1),
                    VK_UP => app.move_sel(-cols),
                    VK_DOWN => app.move_sel(cols),
                    VK_PRIOR => app.move_sel(-page),
                    VK_NEXT => app.move_sel(page),
                    VK_HOME => app.move_sel(-n),
                    VK_END => app.move_sel(n),
                    // Ignore auto-repeat, so holding Enter starts the game once.
                    VK_RETURN if lp.0 >> 30 & 1 == 0 => if let Some(v) = app.sel { app.play(v) },
                    VK_F5 => { app.start_refresh(true); app.invalidate() }
                    VK_DELETE if app.panel.is_none() && lp.0 >> 30 & 1 == 0 => if let Some(v) = app.sel { delete(ptr, v) },
                    VK_F2 => app.toggle_panel(),
                    VK_F11 => app.toggle_fullscreen(),
                    VK_N if ctrl => new_shortcut(ptr),
                    VK_O if ctrl => choose_folder(ptr),
                    VK_OEM_PLUS | VK_ADD if ctrl => app.change(ICON_SIZE, app.set.v[ICON_SIZE] + 8),
                    VK_OEM_MINUS | VK_SUBTRACT if ctrl => app.change(ICON_SIZE, app.set.v[ICON_SIZE] - 8),
                    _ => {}
                }
            }
            WM_DPICHANGED => {
                (*ptr).dpi = (wp.0 & 0xffff) as i32;
                (*ptr).set_icons();
                (*ptr).rescale();
                (*ptr).apply();
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            WM_DESTROY => {
                (*ptr).save_config();
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

impl App {
    /// The timing is only known after painting; repaint once to show it.
    fn invalidate_after_paint(&self) {
        if self.set.on(SHOW_TIME) {
            unsafe { let _ = PostMessageW(Some(self.hwnd), WM_WORK, WPARAM(1), LPARAM(0)); }
        }
    }
}
