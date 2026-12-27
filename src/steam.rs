//! Sign Steam in with the account a game belongs to. No passwords: Steam keeps its own saved
//! logins, and this only tells it which of them to use. Nothing is read until a game is started.
use crate::icons::{narrow, wide};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    core::{w, Interface, PCWSTR, PWSTR},
    Win32::{
        Foundation::CloseHandle,
        Storage::FileSystem::WIN32_FIND_DATAW,
        System::{Com::*, Registry::*, Threading::*, WindowsProgramming::GetPrivateProfileStringW},
        UI::{Shell::*, WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId}},
    },
};

const KEY: PCWSTR = w!("Software\\Valve\\Steam");
const ACTIVE: PCWSTR = w!("Software\\Valve\\Steam\\ActiveProcess");
/// Steam ID of account number 0
const BASE: u64 = 76561197960265728;

pub struct Account {
    pub id: u64,
    /// Sign-in name
    pub login: String,
    /// Name shown to friends
    pub name: String,
}

fn number(key: PCWSTR, name: PCWSTR) -> u32 {
    let (mut v, mut n) = (0u32, 4u32);
    unsafe { let _ = RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as _), Some(&mut n)); }
    v
}

fn string(name: PCWSTR) -> String {
    let mut b = [0u16; 1024];
    let mut n = size_of_val(&b) as u32;
    unsafe { let _ = RegGetValueW(HKEY_CURRENT_USER, KEY, name, RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)); }
    narrow(&b)
}

pub fn root() -> Option<PathBuf> {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    if let Some(r) = ROOT.get() {
        return Some(r.clone());
    }
    let p = PathBuf::from(string(w!("SteamPath")).replace('/', "\\"));
    p.join("steam.exe").exists().then(|| ROOT.get_or_init(|| p).clone())
}

/// Walk Valve's text format. Calls `f` with the enclosing names, the key, the value and where the
/// value sits between its quotes; and, for each `{`, with an empty key and the position after it.
fn walk<'a>(t: &'a str, mut f: impl FnMut(&[&'a str], &'a str, &'a str, usize)) {
    let b = t.as_bytes();
    let (mut path, mut key, mut i): (Vec<&str>, Option<&str>, usize) = (vec![], None, 0);
    while i < b.len() {
        match b[i] {
            b'"' => {
                let s = i + 1;
                i = s;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                let Some(v) = t.get(s..i.min(b.len())) else { return };
                match key.take() {
                    None => key = Some(v),
                    Some(k) => f(&path, k, v, s),
                }
            }
            b'{' => {
                path.push(key.take().unwrap_or(""));
                f(&path, "", "", i + 1);
            }
            b'}' => {
                path.pop();
                key = None;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => while i < b.len() && b[i] != b'\n' { i += 1 },
            _ => {}
        }
        i += 1;
    }
}

fn plain(s: &str) -> String {
    s.replace("\\\\", "\\").replace("\\\"", "\"")
}

pub fn accounts() -> Vec<Account> {
    let Some(t) = root().and_then(|r| fs::read_to_string(r.join(r"config\loginusers.vdf")).ok()) else { return vec![] };
    let mut v: Vec<Account> = vec![];
    walk(&t, |p, k, val, _| {
        let [_, id] = p else { return };
        let Ok(id) = id.parse() else { return };
        if v.last().is_none_or(|a| a.id != id) {
            v.push(Account { id, login: String::new(), name: String::new() });
        }
        let a = v.last_mut().unwrap();
        if k.eq_ignore_ascii_case("AccountName") {
            a.login = plain(val);
        } else if k.eq_ignore_ascii_case("PersonaName") {
            a.name = plain(val);
        }
    });
    v.retain(|a| !a.login.is_empty());
    v
}

/// The Steam game number in a shortcut, if it is a Steam game.
/// Remembered, as opening a shortcut takes a moment, until the file changes.
pub fn app_id(path: &Path) -> Option<u32> {
    static KNOWN: Mutex<Option<HashMap<PathBuf, (SystemTime, u64, Option<u32>)>>> = Mutex::new(None);
    let m = fs::metadata(path).ok()?;
    let (date, size) = (m.modified().ok()?, m.len());
    if let Some((d, s, id)) = KNOWN.lock().ok().and_then(|k| k.as_ref()?.get(path).copied()) {
        if (d, s) == (date, size) {
            return id;
        }
    }
    let id = read_app_id(path);
    if let Ok(mut k) = KNOWN.lock() {
        k.get_or_insert_default().insert(path.into(), (date, size, id));
    }
    id
}

/// Windows has to open the shortcut: in the file itself nothing marks where the number ends, and
/// the length of the next text (the icon's place) can look like one more digit.
fn read_app_id(path: &Path) -> Option<u32> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    let mut b = vec![0u16; 2048];
    let text = match ext.as_str() {
        "url" => {
            unsafe {
                GetPrivateProfileStringW(w!("InternetShortcut"), w!("URL"), PCWSTR::null(), Some(&mut b), PCWSTR(wide(path).as_ptr()));
            }
            narrow(&b)
        }
        "lnk" => unsafe {
            crate::com();
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            l.cast::<IPersistFile>().ok()?.Load(PCWSTR(wide(path).as_ptr()), STGM_READ).ok()?;
            let _ = l.GetArguments(&mut b);
            let args = narrow(&b);
            b.fill(0);
            let _ = l.GetPath(&mut b, std::ptr::null_mut::<WIN32_FIND_DATAW>(), SLGP_RAWPATH.0 as u32);
            format!("{} {args}", narrow(&b))
        },
        _ => return None,
    }.to_lowercase();
    ["steam://rungameid/", "steam://run/", "steam://launch/", "-applaunch "].iter().find_map(|m| {
        let rest = text[text.find(m)? + m.len()..].trim_start();
        // Non-Steam games added to Steam have longer numbers and belong to no account.
        rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse().ok().filter(|n| *n != 0)
    })
}

/// Steam's note next to an installed game
fn manifest(app: u32) -> Option<String> {
    let r = root()?;
    let mut libs = vec![r.clone()];
    if let Ok(t) = fs::read_to_string(r.join(r"steamapps\libraryfolders.vdf")) {
        walk(&t, |_, k, v, _| if k.eq_ignore_ascii_case("path") { libs.push(plain(v).into()) });
    }
    libs.dedup();
    libs.iter().find_map(|l| fs::read_to_string(l.join(format!(r"steamapps\appmanifest_{app}.acf"))).ok())
}

fn last_owner(manifest: &str) -> Option<u64> {
    let mut id = None;
    walk(manifest, |_, k, v, _| if k.eq_ignore_ascii_case("LastOwner") { id = v.parse().ok() });
    id.filter(|i| *i != 0)
}

/// The account an installed game was last used from, as noted by Steam next to the game.
pub fn installed_by(app: u32) -> Option<u64> {
    last_owner(&manifest(app)?)
}

/// Minutes played and time last played, of all games on all accounts of this PC
type Times = HashMap<u32, (u32, u64)>;

/// Reading these files takes a moment, so the numbers are kept, and read again only if Steam has
/// changed a file, at most every two minutes.
fn times_of(app: u32) -> Option<(u32, u64)> {
    static KEPT: Mutex<Option<(Instant, Vec<Option<SystemTime>>, Times)>> = Mutex::new(None);
    let mut kept = KEPT.lock().ok()?;
    if kept.as_ref().is_none_or(|k| k.0.elapsed() > Duration::from_secs(120)) {
        let users = root()?.join("userdata");
        let files: Vec<PathBuf> = fs::read_dir(users).ok()?.flatten().map(|e| e.path().join(r"config\localconfig.vdf")).collect();
        let dates: Vec<_> = files.iter().map(|f| fs::metadata(f).and_then(|m| m.modified()).ok()).collect();
        let old = kept.take().filter(|k| k.1 == dates).map(|k| k.2);
        let times = old.unwrap_or_else(|| {
            let mut all = Times::new();
            for t in files.iter().filter_map(|f| fs::read(f).ok()) {
                let t = String::from_utf8_lossy(&t);
                walk(&t, |p, k, v, _| {
                    let [.., group, id] = p else { return };
                    if !group.eq_ignore_ascii_case("apps") {
                        return;
                    }
                    let (last, total) = (k.eq_ignore_ascii_case("LastPlayed"), k.eq_ignore_ascii_case("Playtime"));
                    if let (true, Ok(id), Ok(v)) = (last || total, id.parse(), v.parse::<u64>()) {
                        let e = all.entry(id).or_default();
                        if last { e.1 = e.1.max(v) } else { e.0 += v as u32 }
                    }
                });
            }
            all
        });
        *kept = Some((Instant::now(), dates, times));
    }
    kept.as_ref()?.2.get(&app).copied()
}

/// One line about a game: time played, last played, account. Kept for five minutes.
pub fn about(app: u32, picked: u64) -> String {
    static KEPT: Mutex<Option<(Instant, HashMap<(u32, u64), String>)>> = Mutex::new(None);
    let old = |k: &(Instant, HashMap<_, _>)| k.0.elapsed() > Duration::from_secs(300);
    if let Ok(mut k) = KEPT.lock() {
        if k.as_ref().is_none_or(old) {
            *k = Some((Instant::now(), HashMap::new()));
        }
        if let Some(t) = k.as_ref().and_then(|k| k.1.get(&(app, picked))) {
            return t.clone();
        }
    }
    let t = find_out(app, picked);
    if let Ok(Some(k)) = KEPT.lock().as_deref_mut() {
        k.1.insert((app, picked), t.clone());
    }
    t
}

fn find_out(app: u32, picked: u64) -> String {
    let mut parts = vec![];
    let count = |n: u64, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    if let Some((minutes, last)) = times_of(app) {
        match minutes as u64 {
            0 => {}
            m @ 1..60 => parts.push(format!("{} played", count(m, "minute"))),
            m => parts.push(format!("{} played", count(m / 60, "hour"))),
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        if last > 86400 && now > last {
            let ago = match (now - last) / 3600 {
                0 => "just now".into(),
                h @ 1..24 => format!("{} ago", count(h, "hour")),
                24..48 => "yesterday".into(),
                h if h < 24 * 60 => format!("{} ago", count(h / 24, "day")),
                h if h < 24 * 730 => format!("{} ago", count(h / 24 / 30, "month")),
                h => format!("{} ago", count(h / 24 / 365, "year")),
            };
            parts.push(format!("Last played {ago}"));
        }
    }
    let m = manifest(app);
    let accounts = accounts();
    if accounts.len() > 1 {
        let id = if picked != 0 { Some(picked) } else { m.as_deref().and_then(last_owner) };
        parts.extend(id.and_then(|i| accounts.into_iter().find(|a| a.id == i)).map(|a| a.name));
    }
    if m.is_none() && root().is_some() {
        parts.push("Not installed".into());
    }
    parts.join("   \u{b7}   ")
}

/// Otherwise, the account that played it most recently on this PC.
fn played_by(app: u32, of: &[Account]) -> Option<u64> {
    let (r, app) = (root()?, app.to_string());
    of.iter().filter_map(|a| {
        let f = r.join("userdata").join(a.id.checked_sub(BASE)?.to_string()).join(r"config\localconfig.vdf");
        let t = String::from_utf8_lossy(&fs::read(f).ok()?).into_owned();
        let mut last = None;
        walk(&t, |p, k, v, _| {
            if let [.., group, id] = p {
                if *id == app && group.eq_ignore_ascii_case("apps") && k.eq_ignore_ascii_case("LastPlayed") {
                    last = v.parse::<u64>().ok();
                }
            }
        });
        last.filter(|l| *l > 0).map(|l| (l, a.id))
    }).max().map(|x| x.1)
}

/// The running steam.exe, if any.
fn process() -> Option<u32> {
    let pid = number(ACTIVE, w!("pid"));
    (pid != 0 && alive(pid)).then_some(pid)
}

fn alive(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let (mut code, mut b, mut n) = (0, [0u16; 1024], 1024);
        let ok = GetExitCodeProcess(h, &mut code).is_ok() && code == 259 // still active
            && QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n).is_ok()
            && narrow(&b).to_lowercase().ends_with("steam.exe");
        let _ = CloseHandle(h);
        ok
    }
}

/// Set values inside one block of a file, leaving everything else as it is.
/// `edits`: block (names from the top, compared without case), key, value, add if missing.
fn edit(t: &str, edits: &[(&dyn Fn(&[&str]) -> bool, &str, &str, bool)]) -> String {
    let mut changes: Vec<(usize, usize, String)> = vec![];
    for (block, key, value, add) in edits {
        let mut open: Vec<(usize, bool)> = vec![];
        walk(t, |p, k, v, at| {
            if block(p) {
                if k.is_empty() {
                    open.push((at, false));
                } else if k.eq_ignore_ascii_case(key) {
                    if let Some(o) = open.last_mut() {
                        o.1 = true;
                    }
                    if v != *value {
                        changes.push((at, v.len(), value.to_string()));
                    }
                }
            }
        });
        for (at, _) in open.into_iter().filter(|o| *add && !o.1) {
            changes.push((at, 0, format!("\n\t\t\"{key}\"\t\t\"{value}\"")));
        }
    }
    changes.sort_by_key(|c| c.0);
    let mut out = t.to_string();
    for (at, len, new) in changes.into_iter().rev() {
        out.replace_range(at..at + len, &new);
    }
    out
}

fn replace_file(p: &Path, old: &str, new: &str) -> std::io::Result<()> {
    if old == new {
        return Ok(());
    }
    // Keep the last version, then swap the new one in whole.
    fs::write(p.with_extension("vdf.gameshelf-backup"), old)?;
    let tmp = p.with_extension("vdf.gameshelf-new");
    fs::write(&tmp, new)?;
    fs::rename(tmp, p)
}

/// Make `a` the account Steam signs in with when it next starts. Steam must be closed.
fn select(root: &Path, a: &Account) -> std::io::Result<()> {
    let f = root.join(r"config\loginusers.vdf");
    let t = fs::read_to_string(&f)?;
    let id = a.id.to_string();
    let this = |p: &[&str]| p.len() == 2 && p[1] == id;
    let other = |p: &[&str]| p.len() == 2 && p[1] != id;
    replace_file(&f, &t, &edit(&t, &[
        (&this, "MostRecent", "1", true), (&this, "AutoLogin", "1", true), (&this, "RememberPassword", "1", true),
        (&other, "MostRecent", "0", false), (&other, "AutoLogin", "0", false),
    ]))?;
    // Otherwise Steam stops at "Who's playing?" and waits for a click.
    let c = root.join(r"config\config.vdf");
    if let Ok(t) = fs::read_to_string(&c) {
        replace_file(&c, &t, &edit(&t, &[(&|_: &[&str]| true, "AlwaysShowUserChooser", "0", false)]))?;
    }
    let (login, yes) = (wide(&a.login), 1u32);
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, KEY, w!("AutoLoginUser"), REG_SZ.0, Some(login.as_ptr() as _), login.len() as u32 * 2).ok()?;
        RegSetKeyValueW(HKEY_CURRENT_USER, KEY, w!("RememberPassword"), REG_DWORD.0, Some(&yes as *const _ as _), 4).ok()?;
    }
    Ok(())
}

/// Start a program as if Explorer had. As a child of this one, Steam (and all it uses) would be
/// listed as part of GameShelf in Task Manager.
unsafe fn run_under_explorer(exe: &Path, args: &str) -> windows::core::Result<()> {
    let mut pid = 0;
    GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid));
    let explorer = OpenProcess(PROCESS_CREATE_PROCESS, false, pid)?;
    let mut size = 0;
    let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
    let mut room = vec![0usize; size.div_ceil(size_of::<usize>())];
    let list = LPPROC_THREAD_ATTRIBUTE_LIST(room.as_mut_ptr() as _);
    let mut run = || {
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)?;
        UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_PARENT_PROCESS as usize, Some(&explorer as *const _ as _),
            size_of_val(&explorer), None, None)?;
        let mut si = STARTUPINFOEXW { lpAttributeList: list, ..Default::default() };
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        let mut pi = PROCESS_INFORMATION::default();
        let mut line = wide(format!("\"{}\" {args}", exe.display()));
        CreateProcessW(PCWSTR(wide(exe).as_ptr()), Some(PWSTR(line.as_mut_ptr())), None, None, false, EXTENDED_STARTUPINFO_PRESENT,
            None, PCWSTR(wide(exe.parent().unwrap_or(exe)).as_ptr()), &si.StartupInfo, &mut pi)?;
        let _ = CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess)
    };
    let result = run();
    DeleteProcThreadAttributeList(list);
    let _ = CloseHandle(explorer);
    result
}

/// Start Steam in the tray, without its store window, and wait until it is signed in. Then the
/// game's own shortcut is opened, which a running Steam handles without showing itself.
fn start_hidden(root: &Path, want: Option<u64>) {
    let exe = root.join("steam.exe");
    if unsafe { run_under_explorer(&exe, "-silent") }.is_err() && std::process::Command::new(&exe).arg("-silent").spawn().is_err() {
        return; // the shortcut will start Steam its own way
    }
    // Long enough for a small Steam update, or for typing a password if the saved login expired.
    let mut seen = false;
    for i in 0..180_000 / 200 {
        std::thread::sleep(Duration::from_millis(200));
        let up = process().is_some();
        seen |= up;
        let user = number(ACTIVE, w!("ActiveUser")) as u64;
        if up && user != 0 && want.is_none_or(|w| user + BASE == w) {
            // Signed in; give it a moment to load the library.
            std::thread::sleep(Duration::from_millis(1000));
            return;
        }
        // Closed again by the user, or never came up
        if !up && (seen && i % 50 == 49 || i > 300) {
            return;
        }
    }
}

/// Before starting a game: sign Steam in with the right account if needed.
/// `chosen`: the account picked for this game, or 0 to find out.
/// Err = don't start the game. Ok(Some) = start it, but tell the user this.
pub fn prepare(shortcut: &Path, chosen: u64) -> Result<Option<String>, String> {
    let (Some(root), Some(app)) = (root(), app_id(shortcut)) else { return Ok(None) };
    let all = accounts();
    if all.len() < 2 {
        if process().is_none() {
            start_hidden(&root, None);
        }
        return Ok(None);
    }
    let known = |id: &u64| all.iter().any(|a| a.id == *id);
    let want = Some(chosen).filter(known).or_else(|| installed_by(app).filter(known)).or_else(|| played_by(app, &all));
    let Some(a) = want.and_then(|w| all.iter().find(|a| a.id == w)) else {
        if process().is_none() {
            start_hidden(&root, None);
        }
        return Ok(Some("Not sure which Steam account has this game. Right-click it to choose one.".into()));
    };
    let ready = string(w!("AutoLoginUser")).eq_ignore_ascii_case(&a.login);
    if let Some(pid) = process() {
        let user = number(ACTIVE, w!("ActiveUser")) as u64;
        // user 0: Steam is still signing in
        if user + BASE == a.id || (user == 0 && ready) {
            return Ok(None);
        }
        if number(KEY, w!("RunningAppID")) != 0 {
            return Err("Close the game that is running first, so Steam can change account".into());
        }
        std::process::Command::new(root.join("steam.exe")).arg("-shutdown").spawn()
            .map_err(|e| format!("Couldn't close Steam: {e}"))?;
        let mut left = 45_000 / 200;
        while alive(pid) {
            if left == 0 {
                return Err("Steam didn't close, so the account wasn't changed".into());
            }
            left -= 1;
            std::thread::sleep(Duration::from_millis(200));
        }
        // It may still be saving its files.
        std::thread::sleep(Duration::from_millis(700));
    }
    select(&root, a).map_err(|e| format!("Couldn't change the Steam account: {e}"))?;
    start_hidden(&root, Some(a.id));
    Ok(None)
}
