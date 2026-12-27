//! Get a shortcut's icon without the slow parts of Explorer: the target is never
//! resolved, and the icon file is read directly.
use crate::{cache::ICON, pixels};
use std::{io::Read, os::windows::ffi::OsStrExt, path::Path};
use windows::{
    core::{Interface, PCWSTR},
    Win32::{
        Foundation::SIZE, Graphics::Gdi::*, Storage::FileSystem::WIN32_FIND_DATAW,
        System::{Com::*, Environment::ExpandEnvironmentStringsW, WindowsProgramming::GetPrivateProfileStringW},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

pub fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
pub fn narrow(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())])
}

/// Premultiplied BGRA, ICON x ICON. The caller must have initialised COM.
pub fn extract(path: &Path) -> Option<Vec<u8>> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let source = match ext.as_str() {
        "url" => url_icon(path),
        "lnk" => lnk_icon(path),
        "exe" | "ico" => Some((path.to_string_lossy().into_owned(), 0)),
        _ => None,
    };
    source.and_then(|(file, index)| from_file(&file, index)).or_else(|| from_shell(path))
}

fn expand(s: &str) -> String {
    let mut buf = vec![0u16; 2048];
    let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(wide(s.trim().trim_matches('"')).as_ptr()), Some(&mut buf)) };
    if n == 0 || n as usize > buf.len() { s.to_string() } else { narrow(&buf) }
}

fn url_icon(path: &Path) -> Option<(String, i32)> {
    let p = wide(path);
    let get = |key: &str| {
        let mut buf = vec![0u16; 2048];
        unsafe {
            GetPrivateProfileStringW(PCWSTR(wide("InternetShortcut").as_ptr()), PCWSTR(wide(key).as_ptr()),
                PCWSTR::null(), Some(&mut buf), PCWSTR(p.as_ptr()));
        }
        narrow(&buf)
    };
    let file = get("IconFile");
    (!file.is_empty()).then(|| (expand(&file), get("IconIndex").trim().parse().unwrap_or(0)))
}

fn lnk_icon(path: &Path) -> Option<(String, i32)> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(PCWSTR(wide(path).as_ptr()), STGM_READ).ok()?;
        let (mut buf, mut index) = (vec![0u16; 2048], 0);
        if link.GetIconLocation(&mut buf, &mut index).is_ok() && buf[0] != 0 {
            return Some((expand(&narrow(&buf)), index));
        }
        buf.fill(0);
        link.GetPath(&mut buf, std::ptr::null_mut::<WIN32_FIND_DATAW>(), SLGP_RAWPATH.0 as u32).ok()?;
        let target = expand(&narrow(&buf));
        target.to_lowercase().ends_with(".exe").then_some((target, 0))
    }
}

/// Largest size stored in an .ico, so Windows hands it over unscaled.
fn largest_in_ico(file: &str) -> Option<i32> {
    let mut b = Vec::new();
    std::fs::File::open(file).ok()?.take(6 + 16 * 64).read_to_end(&mut b).ok()?;
    if b.get(..4)? != [0, 0, 1, 0] {
        return None;
    }
    let n = u16::from_le_bytes([*b.get(4)?, *b.get(5)?]) as usize;
    b[6..].chunks_exact(16).take(n).map(|e| if e[0] == 0 { 256 } else { e[0] as i32 }).max()
}

fn from_file(file: &str, index: i32) -> Option<Vec<u8>> {
    let size = largest_in_ico(file).unwrap_or(256);
    let mut name = [0u16; 260];
    let w = wide(file);
    if w.len() > name.len() {
        return None;
    }
    name[..w.len()].copy_from_slice(&w);
    let mut icon = [HICON::default()];
    unsafe {
        let n = PrivateExtractIconsW(&name, index, size, size, Some(&mut icon), None, 0);
        if n == 0 || n == u32::MAX || icon[0].is_invalid() {
            return None;
        }
        let r = icon_pixels(icon[0]);
        let _ = DestroyIcon(icon[0]);
        r.map(|(p, s)| pixels::normalize(p, s, ICON))
    }
}

unsafe fn icon_pixels(icon: HICON) -> Option<(Vec<u8>, usize)> {
    let mut info = ICONINFO::default();
    GetIconInfo(icon, &mut info).ok()?;
    let color = bitmap_pixels(info.hbmColor);
    let mask = bitmap_pixels(info.hbmMask);
    let _ = DeleteObject(info.hbmColor.into());
    let _ = DeleteObject(info.hbmMask.into());
    let (mut p, w, h) = color?;
    if p.chunks_exact(4).all(|c| c[3] == 0) {
        // Old icon without alpha: transparency is in the mask.
        let mask = mask.filter(|m| m.0.len() == p.len());
        for (i, c) in p.chunks_exact_mut(4).enumerate() {
            c[3] = if mask.as_ref().is_some_and(|m| m.0[i * 4] != 0) { 0 } else { 255 };
        }
    }
    for c in p.chunks_exact_mut(4) {
        let a = c[3] as u32;
        for v in &mut c[..3] {
            *v = ((*v as u32 * a + 127) / 255) as u8;
        }
    }
    Some(pixels::square(p, w, h))
}

unsafe fn bitmap_pixels(bmp: HBITMAP) -> Option<(Vec<u8>, usize, usize)> {
    if bmp.is_invalid() {
        return None;
    }
    let mut b = BITMAP::default();
    if GetObjectW(bmp.into(), size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as _)) == 0 {
        return None;
    }
    let (w, h) = (b.bmWidth, b.bmHeight.abs());
    if w <= 0 || h <= 0 || w > 2048 || h > 2048 {
        return None;
    }
    let mut bi = BITMAPINFO::default();
    bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h,
        biPlanes: 1, biBitCount: 32, ..Default::default() };
    let mut out = vec![0u8; (w * h * 4) as usize];
    let dc = CreateCompatibleDC(None);
    let n = GetDIBits(dc, bmp, 0, h as u32, Some(out.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
    let _ = DeleteDC(dc);
    (n != 0).then_some((out, w as usize, h as usize))
}

/// Anything unusual (folders, documents, missing icon file): ask the shell.
fn from_shell(path: &Path) -> Option<Vec<u8>> {
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(wide(path).as_ptr()), None).ok()?;
        let n = ICON as i32;
        let bmp = f.GetImage(SIZE { cx: n, cy: n }, SIIGBF_ICONONLY).ok()?;
        let r = bitmap_pixels(bmp);
        let _ = DeleteObject(bmp.into());
        let (mut p, w, h) = r?;
        if p.iter().all(|b| *b == 0) {
            return None; // blank: show a letter tile instead
        }
        if p.chunks_exact(4).all(|c| c[3] == 0) {
            p.chunks_exact_mut(4).for_each(|c| c[3] = 255);
        }
        let (p, s) = pixels::square(p, w, h);
        Some(pixels::normalize(p, s, ICON))
    }
}
