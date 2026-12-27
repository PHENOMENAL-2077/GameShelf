//! Create a shortcut and change a shortcut's icon.
use crate::{cref, icons::wide};
use std::path::{Path, PathBuf};
use windows::{
    core::{w, Interface, PCWSTR},
    Win32::{
        Foundation::*, Graphics::Gdi::*, Storage::FileSystem::SearchPathW,
        System::{Com::*, LibraryLoader::GetModuleHandleW, WindowsProgramming::WritePrivateProfileStringW},
        UI::{Controls::*, Input::KeyboardAndMouse::*, Shell::{Common::COMDLG_FILTERSPEC, *}, WindowsAndMessaging::*},
    },
};

/// What the address box may hold -> program and arguments.
fn parse(address: &str) -> Result<(String, String), &'static str> {
    let a = address.trim();
    if a.is_empty() {
        return Err("Enter an address.");
    }
    let through_explorer = |url: String| find("explorer.exe").map(|e| (e, url)).ok_or("explorer.exe was not found.");
    if a.bytes().all(|b| b.is_ascii_digit()) {
        return through_explorer(format!("steam://rungameid/{a}"));
    }
    let scheme = a.split("://").next().unwrap_or("");
    if a.contains("://") && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)) {
        return through_explorer(a.into());
    }
    let whole = a.trim_matches('"');
    if Path::new(whole).exists() {
        return Ok((whole.into(), String::new()));
    }
    // "C:\Some Folder\game.exe" -options   or   C:\Windows\explorer.exe steam://...
    let (file, args) = if let Some(rest) = a.strip_prefix('"') {
        rest.split_once('"').unwrap_or((rest, ""))
    } else {
        match a.to_ascii_lowercase().find(".exe ") {
            Some(i) => a.split_at(i + 4),
            None => a.split_once(' ').unwrap_or((a, "")),
        }
    };
    find(file).map(|f| (f, args.trim().into())).ok_or("That program or file was not found.")
}

fn find(file: &str) -> Option<String> {
    if Path::new(file).is_absolute() {
        return Path::new(file).exists().then(|| file.into());
    }
    let mut b = [0u16; 1024];
    let n = unsafe { SearchPathW(None, PCWSTR(wide(file).as_ptr()), w!(".exe"), Some(&mut b), None) } as usize;
    (n > 0 && n < b.len()).then(|| String::from_utf16_lossy(&b[..n]))
}

fn create(folder: &Path, name: &str, address: &str, icon: Option<&str>) -> Result<(), String> {
    let (target, args) = parse(address)?;
    let name = name.trim().trim_end_matches('.');
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    if name.contains(|c: char| "\\/:*?\"<>|".contains(c) || c.is_control()) {
        return Err("A name can't contain \\ / : * ? \" < > |".into());
    }
    let path = folder.join(format!("{name}.lnk"));
    if path.exists() {
        return Err("A shortcut with that name already exists.".into());
    }
    let make = || unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(PCWSTR(wide(&target).as_ptr()))?;
        l.SetArguments(PCWSTR(wide(&args).as_ptr()))?;
        if let Some(d) = Path::new(&target).parent() {
            l.SetWorkingDirectory(PCWSTR(wide(d).as_ptr()))?;
        }
        if let Some(i) = icon {
            l.SetIconLocation(PCWSTR(wide(i).as_ptr()), 0)?;
        }
        l.cast::<IPersistFile>()?.Save(PCWSTR(wide(&path).as_ptr()), true)
    };
    make().map_err(|e: windows::core::Error| format!("Couldn't save it: {}", e.message()))
}

pub fn set_icon(path: &Path, icon: &str) -> Result<(), String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let (p, i) = (wide(path), wide(icon));
    let r = unsafe {
        match ext.as_str() {
            "lnk" => (|| {
                let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                let f = l.cast::<IPersistFile>()?;
                f.Load(PCWSTR(p.as_ptr()), STGM_READWRITE)?;
                l.SetIconLocation(PCWSTR(i.as_ptr()), 0)?;
                f.Save(PCWSTR(p.as_ptr()), true)
            })(),
            "url" => {
                let put = |k: PCWSTR, v: PCWSTR| WritePrivateProfileStringW(w!("InternetShortcut"), k, v, PCWSTR(p.as_ptr()));
                put(w!("IconFile"), PCWSTR(i.as_ptr())).and_then(|_| put(w!("IconIndex"), w!("0")))
            }
            _ => return Err("Only shortcuts can have their icon changed".into()),
        }
    };
    r.map_err(|e| format!("Couldn't change the icon: {}", e.message()))
}

pub unsafe fn pick_icon(owner: HWND) -> Option<String> {
    pick(owner, w!("Choose an icon"), w!("Icons and programs"), w!("*.ico;*.exe"))
}

pub unsafe fn pick(owner: HWND, title: PCWSTR, kind: PCWSTR, files: PCWSTR) -> Option<String> {
    let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: kind, pszSpec: files }]).ok()?;
    d.SetTitle(title).ok()?;
    d.Show(Some(owner)).ok()?;
    let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as _));
    s
}

/// Colours are 0xRRGGBB.
pub struct Look {
    pub bg: u32,
    pub field: u32,
    pub text: u32,
    pub dim: u32,
    pub accent: u32,
    pub dpi: i32,
    pub font: HFONT,
}

struct Dialog {
    look: Look,
    folder: PathBuf,
    icon: Option<String>,
    back: HBRUSH,
    field: HBRUSH,
    edits: [HWND; 2],
    label: HWND,
    error: HWND,
    done: bool,
}

const CHOOSE: usize = 100;
// Layout at 96 dpi
const W: i32 = 460;
const H: i32 = 292;
const FIELDS: [i32; 2] = [36, 124];

/// Ask for address, name and icon; returns when the window closes.
pub unsafe fn new_shortcut(owner: HWND, folder: PathBuf, look: Look, dark: bool) {
    let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
    // Registering again just fails, which is fine.
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: w!("GameShelfDialog"),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() });
    let dpi = look.dpi;
    let px = |v: i32| v * dpi / 96;
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
    let mut r = RECT { right: px(W), bottom: px(H), ..Default::default() };
    let _ = windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut r, style, false, WS_EX_DLGMODALFRAME, dpi as u32);
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let mut o = RECT::default();
    let _ = GetWindowRect(owner, &mut o);
    let Ok(hwnd) = CreateWindowExW(WS_EX_DLGMODALFRAME, w!("GameShelfDialog"), w!("New shortcut"), style,
        (o.left + o.right - w) / 2, (o.top + o.bottom - h) / 2, w, h, Some(owner), None, Some(inst), None) else { return };
    let on = dark as i32;
    let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, windows::Win32::Graphics::Dwm::DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);

    let font = look.font;
    let add = |class: PCWSTR, text: PCWSTR, st: u32, x: i32, y: i32, w: i32, h: i32, id: usize| {
        let c = CreateWindowExW(WINDOW_EX_STYLE(0), class, text, WS_CHILD | WS_VISIBLE | WINDOW_STYLE(st), px(x), px(y), px(w), px(h),
            Some(hwnd), Some(HMENU(id as _)), Some(inst), None).unwrap_or_default();
        SendMessageW(c, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        c
    };
    let (tab, own, cut) = (WS_TABSTOP.0, BS_OWNERDRAW as u32, 0x4000 | 0x80 /* SS_ENDELLIPSIS | SS_NOPREFIX */);
    let edit = |y, id| add(w!("EDIT"), w!(""), tab | ES_AUTOHSCROLL as u32, 28, y + 7, W - 56, 18, id);
    add(w!("STATIC"), w!("Address"), 0, 20, 14, 200, 18, 0);
    let address = edit(FIELDS[0], 10);
    add(w!("STATIC"), w!("Steam game ID, steam:// link, or the same address you use in Explorer"), cut, 20, 72, W - 40, 18, 50);
    add(w!("STATIC"), w!("Name"), 0, 20, 102, 200, 18, 0);
    let name = edit(FIELDS[1], 11);
    add(w!("STATIC"), w!("Icon"), 0, 20, 177, 50, 18, 0);
    let label = add(w!("STATIC"), w!("Default"), cut, 70, 177, W - 210, 18, 50);
    add(w!("BUTTON"), w!("Choose icon..."), tab | own, W - 130, 170, 110, 30, CHOOSE);
    let error = add(w!("STATIC"), w!(""), cut, 20, 214, W - 40, 18, 51);
    add(w!("BUTTON"), w!("Create"), tab | own, W - 236, 244, 104, 32, IDOK.0 as usize);
    add(w!("BUTTON"), w!("Cancel"), tab | own, W - 124, 244, 104, 32, IDCANCEL.0 as usize);

    let mut d = Box::new(Dialog { back: CreateSolidBrush(cref(look.bg)), field: CreateSolidBrush(cref(look.field)), look, folder,
        icon: None, edits: [address, name], label, error, done: false });
    let ptr = &raw mut *d;
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
    let _ = EnableWindow(owner, false);
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetFocus(Some(address));
    let mut m = MSG::default();
    while !(*ptr).done {
        if GetMessageW(&mut m, None, 0, 0).0 <= 0 {
            PostQuitMessage(0);
            break;
        }
        if !IsDialogMessageW(hwnd, &m).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    // Enable the main window first, so that it gets the focus back.
    let _ = EnableWindow(owner, true);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    let _ = DestroyWindow(hwnd);
    let _ = DeleteObject((*ptr).back.into());
    let _ = DeleteObject((*ptr).field.into());
    drop(d);
}

unsafe fn text_of(h: HWND) -> String {
    let mut b = vec![0u16; GetWindowTextLengthW(h) as usize + 1];
    let n = GetWindowTextW(h, &mut b) as usize;
    String::from_utf16_lossy(&b[..n])
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let d = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Dialog;
        if d.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let look = &(*d).look;
        match msg {
            WM_CLOSE => (*d).done = true,
            WM_ERASEBKGND => {
                let dc = HDC(wp.0 as _);
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                FillRect(dc, &r, (*d).back);
                let px = |v: i32| v * look.dpi / 96;
                for y in FIELDS {
                    FillRect(dc, &RECT { left: px(20), top: px(y), right: px(W - 20), bottom: px(y + 32) }, (*d).field);
                }
                return LRESULT(1);
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                let edit = msg == WM_CTLCOLOREDIT;
                let color = match GetDlgCtrlID(HWND(lp.0 as _)) { 50 => look.dim, 51 => 0xe5484d, _ => look.text };
                SetTextColor(HDC(wp.0 as _), cref(color));
                SetBkColor(HDC(wp.0 as _), cref(if edit { look.field } else { look.bg }));
                return LRESULT(if edit { (*d).field.0 } else { (*d).back.0 } as isize);
            }
            WM_DRAWITEM => {
                let i = &*(lp.0 as *const DRAWITEMSTRUCT);
                let main = i.CtlID == IDOK.0 as u32;
                let b = CreateSolidBrush(cref(if main { look.accent } else { look.field }));
                FillRect(i.hDC, &i.rcItem, b);
                let _ = DeleteObject(b.into());
                let mut r = i.rcItem;
                SetBkMode(i.hDC, TRANSPARENT);
                let light = [16, 8, 0].iter().map(|s| look.accent >> s & 255).sum::<u32>() > 480;
                SetTextColor(i.hDC, cref(if !main { look.text } else if light { 0 } else { 0xffffff }));
                let mut t: Vec<u16> = text_of(i.hwndItem).encode_utf16().collect();
                DrawTextW(i.hDC, &mut t, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                if i.itemState.0 & ODS_FOCUS.0 != 0 {
                    let f = CreateSolidBrush(cref(look.text));
                    FrameRect(i.hDC, &i.rcItem, f);
                    let _ = DeleteObject(f.into());
                }
                return LRESULT(1);
            }
            WM_COMMAND => match wp.0 & 0xffff {
                CHOOSE => {
                    if let Some(p) = pick_icon(hwnd) {
                        let n = Path::new(&p).file_name().unwrap_or_default().to_os_string();
                        let _ = SetWindowTextW((*d).label, PCWSTR(wide(n).as_ptr()));
                        (*d).icon = Some(p);
                    }
                }
                1 => {
                    let (a, n, icon) = (text_of((*d).edits[0]), text_of((*d).edits[1]), (*d).icon.clone());
                    match create(&(*d).folder, &n, &a, icon.as_deref()) {
                        Ok(()) => (*d).done = true,
                        Err(e) => { let _ = SetWindowTextW((*d).error, PCWSTR(wide(e).as_ptr())); }
                    }
                }
                2 => (*d).done = true,
                _ => {}
            },
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}
