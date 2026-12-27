//! Frosted glass: a small blurred copy of the desktop wallpaper, stretched behind the window.
//! Kept at about 256 pixels wide (~150 KB); it would be 8 MB at full size.
use crate::{cache, icons::wide};
use std::{fs, path::PathBuf};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{GENERIC_READ, RECT},
        Graphics::{Gdi::*, Imaging::*},
        System::{Com::*, Registry::*},
    },
};

pub type Key = (PathBuf, u64);
const SIZE: u32 = 256;

pub struct Image {
    pub w: usize,
    pub h: usize,
    /// BGRX
    pub px: Vec<u8>,
}

pub struct Glass {
    pub key: Key,
    src: Image,
    soft: Vec<u8>,
}

/// The current wallpaper and when it was changed. Cheap: no picture is opened.
pub fn current() -> Key {
    use std::os::windows::fs::MetadataExt;
    let mut b = [0u16; 1024];
    let mut n = size_of_val(&b) as u32;
    unsafe { let _ = RegGetValueW(HKEY_CURRENT_USER, w!("Control Panel\\Desktop"), w!("Wallpaper"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)); }
    let set = PathBuf::from(String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)]));
    if set.as_os_str().is_empty() {
        return (set, unsafe { GetSysColor(COLOR_BACKGROUND) } as u64);
    }
    // Windows keeps a copy of the picture on screen, useful if the original was moved.
    let copy = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Themes\TranscodedWallpaper"));
    for p in [Some(set.clone()), copy].into_iter().flatten() {
        if let Ok(m) = fs::metadata(&p) {
            return (p, m.last_write_time());
        }
    }
    (set, 0)
}

fn stamp(k: &Key) -> Vec<u8> {
    let mut v = b"GSGLASS1".to_vec();
    v.extend(k.1.to_le_bytes());
    v.extend(k.0.to_string_lossy().as_bytes());
    v.push(0);
    v
}

/// The small copy saved last time, if it is of this wallpaper.
pub fn saved(k: &Key) -> Option<Image> {
    if k.0.as_os_str().is_empty() {
        let c = (k.1 as u32).to_le_bytes(); // plain colour, stored as RGB
        return Some(Image { w: 1, h: 1, px: vec![c[2], c[1], c[0], 0] });
    }
    let b = fs::read(cache::data_dir().join("glass.bin")).ok()?;
    let b = b.strip_prefix(stamp(k).as_slice())?;
    let (w, h) = (*b.first()? as usize + 1, *b.get(1)? as usize + 1);
    (b.len() == 2 + w * h * 4).then(|| Image { w, h, px: b[2..].to_vec() })
}

/// Read the wallpaper and shrink it. Slow for a large picture, so call it on a thread with COM ready.
pub fn decode(k: &Key) -> Option<Image> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let d = f.CreateDecoderFromFilename(PCWSTR(wide(&k.0).as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = d.GetFrame(0).ok()?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h).ok()?;
        let big = w.max(h).max(1);
        let (nw, nh) = ((w * SIZE / big).clamp(1, SIZE), (h * SIZE / big).clamp(1, SIZE));
        let s = f.CreateBitmapScaler().ok()?;
        s.Initialize(&frame, nw, nh, WICBitmapInterpolationModeFant).ok()?;
        let c = f.CreateFormatConverter().ok()?;
        c.Initialize(&s, &GUID_WICPixelFormat32bppBGR, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let mut px = vec![0u8; (nw * nh * 4) as usize];
        c.CopyPixels(std::ptr::null(), nw * 4, &mut px).ok()?;
        let mut out = stamp(k);
        out.extend([(nw - 1) as u8, (nh - 1) as u8]);
        out.extend(&px);
        let _ = fs::write(cache::data_dir().join("glass.bin"), out);
        Some(Image { w: nw as usize, h: nh as usize, px })
    }
}

/// One box-blur pass along lines of `n` pixels, `step` bytes apart.
fn pass(p: &mut [u8], starts: impl Iterator<Item = usize>, n: usize, step: usize, r: usize, tmp: &mut Vec<[u32; 3]>) {
    for s in starts {
        tmp.clear();
        tmp.extend((0..n).map(|i| std::array::from_fn(|c| p[s + i * step + c] as u32)));
        let at = |i: isize| tmp[i.clamp(0, n as isize - 1) as usize];
        let d = (2 * r + 1) as u32;
        let mut sum = [0u32; 3];
        (-(r as isize)..=r as isize).for_each(|i| (0..3).for_each(|c| sum[c] += at(i)[c]));
        for i in 0..n {
            let (add, sub) = (at((i + r + 1) as isize), at(i as isize - r as isize));
            for c in 0..3 {
                p[s + i * step + c] = ((sum[c] + d / 2) / d) as u8;
                sum[c] = sum[c] + add[c] - sub[c];
            }
        }
    }
}

impl Glass {
    pub fn new(key: Key, src: Image, blur: i32) -> Self {
        let mut g = Glass { key, src, soft: vec![] };
        g.blur(blur);
        g
    }

    pub fn blur(&mut self, percent: i32) {
        let (w, h, r) = (self.src.w, self.src.h, (percent as usize * 14).div_ceil(100));
        self.soft = self.src.px.clone();
        let mut t = vec![];
        for _ in 0..if r > 0 { 3 } else { 0 } {
            pass(&mut self.soft, (0..h).map(|y| y * w * 4), w, 4, r, &mut t);
            pass(&mut self.soft, (0..w).map(|x| x * 4), h, w * 4, r, &mut t);
        }
    }

    /// Paint `clip` of a window whose client area starts at `origin` on `monitor`,
    /// mixing in `tint` (percent) and a little grain.
    pub fn paint(&self, buf: &mut [u32], stride: i32, clip: RECT, origin: (i32, i32), monitor: RECT, tint: u32, percent: i32) {
        let (w, h) = (self.src.w, self.src.h);
        let (mw, mh) = ((monitor.right - monitor.left).max(1) as f32, (monitor.bottom - monitor.top).max(1) as f32);
        // Wallpaper pixels per screen pixel when it fills the screen ("Fill")
        let k = (w as f32 / mw).min(h as f32 / mh);
        let (ox, oy) = ((w as f32 - mw * k) / 2.0, (h as f32 - mh * k) / 2.0);
        // Position in 1/256 of a wallpaper pixel: left/top neighbour and weight
        let pos = |v: i32, o: f32, n: usize| {
            let f = (((v as f32 + 0.5) * k + o - 0.5) * 256.0).clamp(0.0, (n - 1) as f32 * 256.0) as usize;
            (f >> 8, (f & 255) as u32)
        };
        let cols: Vec<(usize, u32)> = (clip.left..clip.right).map(|x| pos(x + origin.0 - monitor.left, ox, w)).collect();
        let (keep, t) = ((100 - percent) as u32 * 256 / 100, percent as u32 * 256 / 100);
        let add: [u32; 3] = std::array::from_fn(|c| (tint >> (c * 8) & 255) * t * 256);
        let mut row = vec![[0u32; 3]; w + 1];
        for y in clip.top..clip.bottom {
            let (y0, fy) = pos(y + origin.1 - monitor.top, oy, h);
            let y1 = (y0 + 1).min(h - 1);
            for (x, r) in row.iter_mut().enumerate() {
                let x = x.min(w - 1) * 4;
                // Tint is applied here, once per wallpaper pixel; the result has 16 fraction bits.
                *r = std::array::from_fn(|c| {
                    let v = self.soft[y0 * w * 4 + x + c] as u32 * (256 - fy) + self.soft[y1 * w * 4 + x + c] as u32 * fy;
                    v * keep + add[c]
                });
            }
            let line = &mut buf[(y * stride + clip.left) as usize..][..cols.len()];
            for (i, (d, (x, fx))) in line.iter_mut().zip(&cols).enumerate() {
                let (a, b) = (&row[*x], &row[*x + 1]);
                // Grain hides banding and gives the frosted look. Fixed to the window, so it never shimmers.
                let n = ((i as u32 + clip.left as u32).wrapping_mul(0x9e3779b1) ^ (y as u32).wrapping_mul(0x85ebca6b)).wrapping_mul(0xc2b2ae35);
                let g = (n >> 14) as i32 - 0x20000;
                let v = |c: usize| ((((a[c] >> 8) * (256 - fx) + (b[c] >> 8) * fx) as i32 + g + 0x8000) >> 16).clamp(0, 255) as u32;
                *d = v(0) | v(1) << 8 | v(2) << 16;
            }
        }
    }
}
