//! The banner above the games: picture, logo and facts of one game. All downloading and resizing is done by a second, short-lived
//! copy of this program ("--art"), so that none of it stays in the main one's memory.
use crate::{cache, icons::wide, simd, steam};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use windows::{
    core::{w, Interface, GUID, PCWSTR},
    Win32::{
        Foundation::{GENERIC_READ, GENERIC_WRITE},
        Graphics::Imaging::*,
        Networking::WinHttp::*,
        System::{Com::*, Threading::*},
    },
};

#[cfg(not(feature = "testserver"))]
const HOSTS: (&str, &str, u16, bool) = ("api.steampowered.com", "shared.akamai.steamstatic.com", 443, true);
#[cfg(feature = "testserver")]
const HOSTS: (&str, &str, u16, bool) = ("127.0.0.1", "127.0.0.1", 8123, false);

/// Shape of Steam's library banner
const SHAPE: (u32, u32) = (1920, 620);

fn dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = cache::data_dir().join("art2");
        let _ = fs::create_dir_all(&d);
        d
    })
}

/// What was found on the disk for a shortcut
#[derive(Clone)]
struct Found {
    app: Option<u32>,
    picture: Option<PathBuf>,
    asked: bool,
}
static FOUND: Mutex<Option<HashMap<PathBuf, Found>>> = Mutex::new(None);

/// Something on the disk has changed: look again.
pub fn forget() {
    if let Ok(mut f) = FOUND.lock() {
        *f = None;
    }
}

fn find(shortcut: &Path) -> Found {
    if let Some(f) = FOUND.lock().ok().and_then(|f| f.as_ref()?.get(shortcut).cloned()) {
        return f;
    }
    let app = steam::app_id(shortcut);
    let mut all = vec![custom(shortcut)];
    all.extend(app.into_iter().flat_map(|a| [banner(a, true), banner(a, false)]));
    let f = Found { app, picture: all.into_iter().find(|f| f.exists()), asked: app.is_none_or(was_asked) };
    if let Ok(mut all) = FOUND.lock() {
        all.get_or_insert_default().insert(shortcut.into(), f.clone());
    }
    f
}

/// Picture chosen by hand for a shortcut
pub fn custom(shortcut: &Path) -> PathBuf {
    let n = shortcut.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let h = n.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    dir().join(format!("own-{h:016x}.jpg"))
}
/// Banner made from the large (true) or the ordinary (false) original
fn banner(app: u32, large: bool) -> PathBuf {
    dir().join(format!("{app}{}.jpg", if large { "-hd" } else { "" }))
}
fn logo(app: u32) -> PathBuf {
    dir().join(format!("{app}.png"))
}
/// Marks a game about which Steam has been asked everything.
fn asked(app: u32) -> PathBuf {
    dir().join(format!("{app}.asked"))
}
/// Asked again after a month, as games do get new pictures; without a picture, after two days.
fn was_asked(app: u32) -> bool {
    let Ok(m) = fs::metadata(asked(app)) else { return false };
    let age = m.modified().ok().map_or(0, |t| t.elapsed().unwrap_or_default().as_secs());
    if banner(app, true).exists() || banner(app, false).exists() {
        return age < 30 * 86400;
    }
    // Empty marks are from versions that knew fewer places to look.
    m.len() > 0 && age < 2 * 86400
}

/// How a scene is to look: in pixels of the window it is made for.
#[derive(Clone, PartialEq, Default)]
pub struct Look {
    pub w: i32,
    /// Height of the banner area above the games
    pub head: i32,
    pub bg: u32,
    /// How strongly the picture colours everything else, in percent
    pub ambient: i32,
    /// The glass: blur, brightness, strength of the tint and how much darker the bottom is, in percent
    pub blur: i32,
    pub bright: i32,
    pub tint: i32,
    pub tint_color: u32,
    pub shade: i32,
    /// The whole picture behind everything, not its mirrored lower part
    pub whole: bool,
    /// Height of the window, where it matters
    pub h: i32,
    pub logo: (i32, i32),
}

pub struct Logo {
    pub w: i32,
    pub h: i32,
    /// Premultiplied BGRA
    pub px: Vec<u8>,
}

/// All that is shown for one game, ready to be copied to the window. The melting into the
/// background is worked out once, when loading, so that drawing it is a plain copy.
#[derive(Default)]
pub struct Scene {
    w: usize,
    h: usize,
    /// BGRA, the first row at `skip`
    px: Vec<u8>,
    skip: usize,
    /// Colour below the picture: at its lower edge, and at the bottom of the window
    base: [[u8; 3]; 2],
    /// Instead of `base`: the blurred picture for the whole window, `MW` colours wide
    glass: Vec<[f32; 4]>,
    /// The glass can be bright anywhere, so names need their shadow everywhere.
    lit: bool,
    pub logo: Option<Logo>,
    pub title: String,
    pub info: String,
    /// Better pictures of this game may be had
    pub missing: Option<u32>,
}

fn rgb(c: u32) -> [f32; 3] {
    std::array::from_fn(|i| (c >> (i * 8) & 255) as f32)
}

impl Scene {
    pub fn plain(bg: u32) -> Self {
        Scene { base: [rgb(bg).map(|v| v as u8); 2], ..Default::default() }
    }

    /// Let go of the picture, but keep its colours, logo and words.
    pub fn drop_picture(&mut self) {
        (self.px, self.h) = (vec![], 0);
    }

    /// Bottom edge of what may be bright: the picture, or the glass
    pub fn picture(&self) -> i32 {
        if self.lit { i32::MAX } else { self.h as i32 }
    }
}

/// Make the scene for a shortcut. `hint`: the main colour of its icon, used if there is no picture.
pub fn load(shortcut: &Path, title: String, picked: u64, look: &Look, hint: u32) -> Scene {
    let found = find(shortcut);
    let mut s = Scene { title, ..Default::default() };
    if let Some(app) = found.app {
        s.info = steam::about(app, picked);
        s.missing = (!found.asked).then_some(app);
        s.logo = ready_logo(app, look.logo);
    }
    let full = (look.w as u32 * SHAPE.1 / SHAPE.0).max(1);
    let px = found.picture.and_then(|f| read_fast(&f, look.w as u32, full).or_else(|| unsafe { read(&f, look.w as u32, full) }.ok()));
    let bg = rgb(look.bg);
    let (main, dark) = (px.as_deref().map_or(rgb(hint), main_color), bg.iter().sum::<f32>() < 384.0);
    // The picture's colour, brought to the brightness of the background it is mixed into
    let top = main.iter().cloned().fold(1.0, f32::max);
    let tone = |c: [f32; 3]| if dark {
        // Bright spots are held back as a whole, which keeps their colour.
        let k = (92.0 / top).min(150.0 / c.iter().cloned().fold(1.0, f32::max));
        c.map(|v| v * k)
    } else { c.map(|v| (255.0 - (top - v) * 0.6).min(255.0)) };
    let (part, bright, tint) = (look.ambient as f32 / 100.0, look.bright as f32 / 100.0, look.tint as f32 / 100.0);
    let over = rgb(look.tint_color);
    let mix = |t: [f32; 3]| -> [f32; 3] {
        std::array::from_fn(|i| {
            let v = ((bg[i] + (t[i] - bg[i]) * part) * bright).min(255.0);
            v + (over[i] - v) * tint
        })
    };
    let base = mix(tone(main));
    // Light windows get darker only in the upper half of the slider: at its middle they stay even.
    let shade = if dark || look.whole { look.shade as f32 / 100.0 } else { ((look.shade - 50).max(0)) as f32 / 100.0 };
    s.base = [base, base.map(|v| v * (1.0 - shade))].map(|c| c.map(|v| v as u8));
    if let Some(px) = px {
        s.w = look.w as usize;
        s.h = (full as i32).min(look.head * 8 / 5).max(1) as usize;
        // A low banner area shows the part of the picture where faces usually are.
        let skip = (full as usize - s.h) * 3 / 10;
        s.px = px;
        s.skip = skip * s.w * 4;
        let (win, blur) = (look.h.max(1) as usize, look.blur as f32 / 100.0);
        if look.whole {
            s.glass = stretched(&s.px, s.w, full as usize, win, blur, dark);
            s.lit = true;
        } else if look.blur < 100 {
            s.glass = frosted(&s.px[s.skip..][..s.w * s.h * 4], s.w, s.h, win, blur, main);
        }
        if !s.glass.is_empty() {
            let (rows, end) = ((s.glass.len() / MW) as f32, look.h as f32);
            for (i, c) in s.glass.iter_mut().enumerate() {
                let y = ((i / MW) as f32 + 0.5) / rows * end;
                let k = 1.0 - shade * ((y - s.h as f32) / (end - s.h as f32).max(1.0)).clamp(0.0, 1.0);
                let c0 = [c[0], c[1], c[2]];
                let v = mix(if look.whole { c0 } else { tone(c0) });
                *c = [v[0] * k, v[1] * k, v[2] * k, 0.0];
            }
        }
        melt(&mut s.px[s.skip..][..s.w * s.h * 4], s.w, s.h, look.head as f32, base, (!s.glass.is_empty()).then_some((&s.glass[..], look.h)));
    }
    s
}

/// Colours the glass is wide
const MW: usize = 160;

/// The picture for the whole window, shrunk and blurred. Below its lower edge it goes on mirrored,
/// so there is no seam. `t`: 0 = shapes can still be made out, 1 = only the colour `main` is left.
fn frosted(px: &[u8], w: usize, h: usize, win: usize, t: f32, main: [f32; 3]) -> Vec<[f32; 4]> {
    let mut m = shrink(px, w, h, win, |y| {
        let y = y % (2 * h);
        if y < h { y } else { 2 * h - 1 - y }
    });
    blur(&mut m, t);
    // Pictures are often dark at the bottom. As bright on the whole as `main`, whatever the blur,
    // and with some of that colour everywhere, so that no part falls to black.
    let mean = m.iter().map(|c| c[0] + c[1] + c[2]).sum::<f32>() / m.len() as f32;
    let gain = ((main[0] + main[1] + main[2]) / mean.max(1.0)).clamp(0.5, 3.0);
    m.iter_mut().for_each(|c| *c = std::array::from_fn(|i| c[i] * gain * 0.75 + main[i] * 0.25));
    let even = ((t - 0.6) / 0.4).clamp(0.0, 1.0);
    m.into_iter().map(|c| std::array::from_fn(|i| if i < 3 { c[i] + (main[i] - c[i]) * even } else { 0.0 })).collect()
}

/// The whole picture from its top to its bottom edge, stretched over the window and blurred
fn stretched(px: &[u8], w: usize, h: usize, win: usize, t: f32, dark: bool) -> Vec<[f32; 4]> {
    let mut m = shrink(px, w, h, win, |y| (y * h / win).min(h - 1));
    blur(&mut m, t);
    let grey = |c: &[f32; 3]| c[0] * 0.11 + c[1] * 0.59 + c[2] * 0.30;
    let mean = (m.iter().map(grey).sum::<f32>() / m.len() as f32).max(1.0);
    // Bright pictures are held back so that names stay readable, black ones lifted a little.
    let k = if dark { (78.0 / mean).clamp(0.2, 1.0).max((26.0 / mean).min(2.0)) } else { 1.0 };
    m.into_iter().map(|c| {
        let g = grey(&c);
        std::array::from_fn(|i| if i == 3 { 0.0 } else {
            // Blurring dulls colours; this brings them back.
            let v = ((g + (c[i] - g) * 1.3) * k).clamp(0.0, 255.0);
            if dark { v } else { 255.0 - (255.0 - v) * 0.5 }
        })
    }).collect()
}

/// `MW` colours for every row of cells of the window. `line`: the row of the picture (BGRA,
/// w x h) that belongs to a row of the window
fn shrink(px: &[u8], w: usize, h: usize, win: usize, line: impl Fn(usize) -> usize) -> Vec<[f32; 3]> {
    let rows = (win * MW / w.max(1)).clamp(2, 400);
    debug_assert!(px.len() >= w * h * 4);
    (0..MW * rows).map(|i| {
        let (cx, cy) = (i % MW, i / MW);
        let (x0, x1, y0, y1) = (cx * w / MW, ((cx + 1) * w / MW).max(cx * w / MW + 1), cy * win / rows, ((cy + 1) * win / rows).max(cy * win / rows + 1));
        let (mut sum, mut n) = ([0f32; 3], 0f32);
        for y in (y0..y1).step_by(4).map(&line) {
            for x in (x0..x1).step_by(4) {
                let p = &px[(y * w + x) * 4..][..3];
                (0..3).for_each(|c| sum[c] += p[c] as f32);
                n += 1.0;
            }
        }
        sum.map(|v| v / n)
    }).collect()
}

fn blur(m: &mut [[f32; 3]], t: f32) {
    let (rows, r) = (m.len() / MW, 1 + (t * t * 24.0) as usize);
    for _ in 0..3 {
        soften(m, MW, 1, rows, MW, r);
        soften(m, rows, MW, MW, 1, r);
    }
}

/// `lines` lines of `n` colours each, `step` apart; the lines start `next` apart. Every colour
/// becomes the average of those up to `r` away.
fn soften(p: &mut [[f32; 3]], n: usize, step: usize, lines: usize, next: usize, r: usize) {
    let mut line = vec![[0f32; 3]; n];
    let k = 1.0 / (2 * r + 1) as f32;
    for l in 0..lines {
        line.iter_mut().enumerate().for_each(|(i, v)| *v = p[l * next + i * step]);
        let at = |i: isize| line[i.clamp(0, n as isize - 1) as usize];
        let mut sum = [0f32; 3];
        (-(r as isize)..=r as isize).for_each(|i| (0..3).for_each(|c| sum[c] += at(i)[c]));
        for i in 0..n {
            p[l * next + i * step] = sum.map(|v| v * k);
            let (new, old) = (at((i + r + 1) as isize), at(i as isize - r as isize));
            (0..3).for_each(|c| sum[c] += new[c] - old[c]);
        }
    }
}

/// Draws the glass, stretched to the window. Where each stored colour begins and ends is the same
/// in every row, so it is worked out once.
struct Pane<'a> {
    px: &'a [[f32; 4]],
    spans: Vec<simd::Span>,
    h: i32,
    x0: usize,
}

impl<'a> Pane<'a> {
    fn new(px: &'a [[f32; 4]], win: (i32, i32), x0: i32, len: usize) -> Self {
        let step = win.0.max(1) as f32 / MW as f32;
        let (mut x, end) = (x0, x0 + len as i32);
        let mut spans = vec![];
        while x < end {
            let f = ((x as f32 + 0.5) / step - 0.5).clamp(0.0, MW as f32 - 1.0);
            let k = f as usize;
            // Each colour sits at the middle of its cell; before the first and after the last there
            // is nothing to go to.
            let before = (x as f32 + 0.5) / step < 0.5;
            let to = if before { 0.5 } else { k as f32 + 1.5 };
            let next = if k + 1 >= MW { end } else { ((to * step - 0.5).ceil() as i32).clamp(x + 1, end) };
            let slope = if before || k + 1 >= MW { 0.0 } else { 1.0 / step };
            spans.push(simd::Span { len: (next - x) as usize, cell: k, at: f.fract(), slope });
            x = next;
        }
        Pane { px, spans, h: win.1.max(1), x0: x0 as usize }
    }

    fn draw(&self, y: i32, out: &mut [u32]) {
        let rows = self.px.len() / MW;
        let f = ((y as f32 + 0.5) * rows as f32 / self.h as f32 - 0.5).clamp(0.0, rows as f32 - 1.0);
        let row = |y: usize| &self.px[y.min(rows - 1) * MW..][..MW];
        simd::row(out, &self.spans, row(f as usize), row(f as usize + 1), f.fract(), 1.0, [0.0; 3], (y as usize).wrapping_mul(1597) + self.x0);
    }
}

/// Average colour, in which strong colours count most
fn main_color(px: &[u8]) -> [f32; 3] {
    let (mut sum, mut all) = ([0f32; 3], 1e-3f32);
    for p in px.chunks_exact(4).step_by(37) {
        let c: [f32; 3] = [p[0] as f32, p[1] as f32, p[2] as f32];
        let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
        let k = (hi - lo) / 255.0;
        let k = k * k + 0.004;
        (0..3).for_each(|i| sum[i] += c[i] * k);
        all += k;
    }
    sum.map(|v| v / all)
}

/// Blend a picture into `base` (or the glass) at its lower edge and on the left, behind the logo.
fn melt(px: &mut [u8], w: usize, h: usize, head: f32, base: [f32; 3], glass: Option<(&[[f32; 4]], i32)>) {
    let smooth = |v: f32| { let v = v.clamp(0.0, 1.0); v * v * (3.0 - 2.0 * v) };
    let across: Vec<[u16; 4]> = (0..w).map(|x| [((0.22 + 0.78 * smooth(x as f32 / w as f32 / 0.62)) * 256.0) as u16; 4]).collect();
    let pane = glass.map(|(px, win)| Pane::new(px, (w as i32, win), 0, w));
    let mut back = vec![(0..3).fold(0u32, |o, i| o | (base[i] as u32) << (i * 8)); w];
    let start = head * 0.42;
    for (y, row) in px.chunks_exact_mut(w * 4).enumerate() {
        let down = ((1.0 - smooth((y as f32 - start) / (h as f32 - start))) * 256.0) as u16;
        if let Some(p) = &pane {
            p.draw(y as i32, &mut back);
        }
        simd::melt(row, &back, &across, down, y * 797);
    }
}

/// The usual case: the window is as wide as the stored banner. Several times faster than Windows.
fn read_fast(file: &Path, w: u32, h: u32) -> Option<Vec<u8>> {
    use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let data = fs::read(file).ok()?;
    let mut d = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(&data[..]), DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA));
    d.decode_headers().ok()?;
    if d.dimensions()? != (w as usize, h as usize) {
        return None;
    }
    d.decode().ok().filter(|px| px.len() == (w * h * 4) as usize)
}

/// A logo at the size it is shown at. Kept in a plain file, as unpacking takes longer than reading.
fn ready_logo(app: u32, room: (i32, i32)) -> Option<Logo> {
    let date = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    let (from, to) = (logo(app), dir().join(format!("{app}.logo")));
    let made = date(&from)?;
    if let Some(mut b) = date(&to).filter(|d| *d >= made).and_then(|_| fs::read(&to).ok()).filter(|b| b.len() > 16) {
        let n: Vec<i32> = b[..16].chunks_exact(4).map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        if (n[0], n[1]) == room && n[2] > 0 && n[3] > 0 && b.len() == 16 + n[2] as usize * n[3] as usize * 4 {
            b.drain(..16);
            return Some(Logo { w: n[2], h: n[3], px: b });
        }
    }
    let l = unsafe { read_logo(&from, room) }.ok()?;
    let mut b: Vec<u8> = [room.0, room.1, l.w, l.h].iter().flat_map(|v| v.to_le_bytes()).collect();
    b.extend(&l.px);
    let _ = fs::write(to, b);
    Some(l)
}

unsafe fn factory() -> windows::core::Result<IWICImagingFactory> {
    crate::com();
    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
}

unsafe fn open(f: &IWICImagingFactory, file: &Path) -> windows::core::Result<(IWICBitmapSource, u32, u32)> {
    let s = f.CreateDecoderFromFilename(PCWSTR(wide(file).as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
    let (mut w, mut h) = (0, 0);
    s.GetSize(&mut w, &mut h)?;
    Ok((s.cast()?, w, h))
}

unsafe fn convert(f: &IWICImagingFactory, s: &IWICBitmapSource, format: &GUID) -> windows::core::Result<IWICBitmapSource> {
    let c = f.CreateFormatConverter()?;
    c.Initialize(s, format, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
    c.cast()
}

unsafe fn scale(f: &IWICImagingFactory, s: &IWICBitmapSource, w: u32, h: u32) -> windows::core::Result<IWICBitmapSource> {
    let (mut nw, mut nh) = (0, 0);
    s.GetSize(&mut nw, &mut nh)?;
    if (nw, nh) == (w, h) {
        return Ok(s.clone());
    }
    let z = f.CreateBitmapScaler()?;
    z.Initialize(s, w.max(1), h.max(1), WICBitmapInterpolationModeFant)?;
    z.cast()
}

/// A stored banner at exactly the size of the window, so nothing is stretched when drawing
unsafe fn read(file: &Path, w: u32, h: u32) -> windows::core::Result<Vec<u8>> {
    let f = factory()?;
    let s = scale(&f, &open(&f, file)?.0, w, h)?;
    let mut px = vec![0u8; (w * h * 4) as usize];
    convert(&f, &s, &GUID_WICPixelFormat32bppBGRA)?.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
    Ok(px)
}

unsafe fn read_logo(file: &Path, room: (i32, i32)) -> windows::core::Result<Logo> {
    let f = factory()?;
    let (s, w, h) = open(&f, file)?;
    let k = (room.0 as f32 / w as f32).min(room.1 as f32 / h as f32).min(1.6);
    let (w, h) = ((w as f32 * k).max(1.0) as u32, (h as f32 * k).max(1.0) as u32);
    let s = scale(&f, &convert(&f, &s, &GUID_WICPixelFormat32bppPBGRA)?, w, h)?;
    let mut px = vec![0u8; (w * h * 4) as usize];
    s.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
    Ok(Logo { w: w as i32, h: h as i32, px })
}

unsafe fn save(f: &IWICImagingFactory, s: &IWICBitmapSource, w: u32, h: u32, to: &Path, kind: &GUID, format: &GUID) -> windows::core::Result<()> {
    let tmp = to.with_extension("new");
    {
        let out = f.CreateStream()?;
        out.InitializeFromFilename(PCWSTR(wide(&tmp).as_ptr()), GENERIC_WRITE.0)?;
        let e = f.CreateEncoder(kind, std::ptr::null::<GUID>())?;
        e.Initialize(&out, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        e.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.unwrap();
        frame.Initialize(None)?;
        frame.SetSize(w, h)?;
        let mut px = *format;
        frame.SetPixelFormat(&mut px)?;
        frame.WriteSource(s, std::ptr::null())?;
        frame.Commit()?;
        e.Commit()?;
    }
    fs::rename(tmp, to)?;
    Ok(())
}

/// Store any picture as a banner: its middle, no wider than the screen needs.
pub fn import(from: &Path, to: &Path) -> windows::core::Result<()> {
    unsafe {
        let f = factory()?;
        let (s, w, h) = open(&f, from)?;
        let (cw, ch) = if w * SHAPE.1 > h * SHAPE.0 { (h * SHAPE.0 / SHAPE.1, h) } else { (w, w * SHAPE.1 / SHAPE.0) };
        let c = f.CreateBitmapClipper()?;
        c.Initialize(&s, &WICRect { X: ((w - cw) / 2) as i32, Y: ((h - ch) / 2) as i32, Width: cw.max(1) as i32, Height: ch.max(1) as i32 })?;
        let screen = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN) as u32;
        let nw = cw.min(screen.clamp(1920, 3840));
        let nh = (nw * SHAPE.1 / SHAPE.0).max(1);
        let z = convert(&f, &scale(&f, &c.cast()?, nw, nh)?, &GUID_WICPixelFormat24bppBGR)?;
        save(&f, &z, nw, nh, to, &GUID_ContainerFormatJpeg, &GUID_WICPixelFormat24bppBGR)
    }
}

/// Servers may answer with a stand-in picture; a real banner is wide.
fn is_banner(p: &Path) -> bool {
    unsafe { factory().and_then(|f| open(&f, p)) }.is_ok_and(|(_, w, h)| w >= 1200 && w > h * 2)
}
/// The background of a store page isn't as wide.
fn is_wide(p: &Path) -> bool {
    unsafe { factory().and_then(|f| open(&f, p)) }.is_ok_and(|(_, w, h)| w >= 1200 && w > h)
}

/// Store a logo without the empty space around it.
fn import_logo(from: &Path, to: &Path) -> windows::core::Result<()> {
    unsafe {
        let f = factory()?;
        let (s, mut w, mut h) = open(&f, from)?;
        let mut s = convert(&f, &s, &GUID_WICPixelFormat32bppPBGRA)?;
        // Twice the size it is shown at on an ordinary screen is plenty.
        if w > 900 {
            h = h * 900 / w;
            w = 900;
            s = scale(&f, &s, w, h)?;
        }
        let (wi, hi) = (w as usize, h as usize);
        let mut px = vec![0u8; wi * hi * 4];
        s.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        let solid = |x: usize, y: usize| px[(y * wi + x) * 4 + 3] > 12;
        let rows: Vec<usize> = (0..hi).filter(|y| (0..wi).any(|x| solid(x, *y))).collect();
        let cols: Vec<usize> = (0..wi).filter(|x| (0..hi).any(|y| solid(*x, y))).collect();
        let clear = px.chunks_exact(4).filter(|p| p[3] < 200).count();
        let (Some(t), Some(b), Some(l), Some(r)) = (rows.first(), rows.last(), cols.first(), cols.last()) else { return Err(windows::core::Error::empty()) };
        if clear * 50 < wi * hi {
            return Err(windows::core::Error::empty()); // a plain rectangle is no logo
        }
        let (w, h) = ((r - l + 1) as u32, (b - t + 1) as u32);
        let cut: Vec<u8> = (*t..=*b).flat_map(|y| px[(y * wi + l) * 4..][..w as usize * 4].to_vec()).collect();
        let m = f.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppPBGRA, w * 4, &cut)?;
        let z = convert(&f, &m.cast()?, &GUID_WICPixelFormat32bppBGRA)?;
        save(&f, &z, w, h, to, &GUID_ContainerFormatPng, &GUID_WICPixelFormat32bppBGRA)
    }
}

/// GET a page. Err = no connection; Ok(None) = the server doesn't have it.
fn get(host: &str, path: &str) -> Result<Option<Vec<u8>>, ()> {
    struct Handle(*mut core::ffi::c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { let _ = WinHttpCloseHandle(self.0); }
            }
        }
    }
    let good = |p: *mut core::ffi::c_void| if p.is_null() { Err(()) } else { Ok(Handle(p)) };
    unsafe {
        let s = good(WinHttpOpen(w!("GameShelf"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        let _ = WinHttpSetTimeouts(s.0, 10_000, 10_000, 15_000, 20_000);
        let c = good(WinHttpConnect(s.0, PCWSTR(wide(host).as_ptr()), HOSTS.2, 0))?;
        let r = good(WinHttpOpenRequest(c.0, w!("GET"), PCWSTR(wide(path).as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(),
            if HOSTS.3 { WINHTTP_FLAG_SECURE } else { Default::default() }))?;
        WinHttpSendRequest(r.0, None, None, 0, 0, 0).map_err(|_| ())?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(|_| ())?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(),
            Some(&mut code as *mut _ as _), &mut n, std::ptr::null_mut()).map_err(|_| ())?;
        match code {
            200 => {}
            404 | 403 | 410 => return Ok(None),
            _ => return Err(()),
        }
        let mut out = vec![];
        let mut b = vec![0u8; 1 << 16];
        loop {
            let mut got = 0;
            WinHttpReadData(r.0, b.as_mut_ptr() as _, b.len() as u32, &mut got).map_err(|_| ())?;
            if got == 0 {
                return Ok(Some(out));
            }
            out.extend(&b[..got as usize]);
            if out.len() > 30 << 20 {
                return Ok(None);
            }
        }
    }
}

/// What the store lists for a game: addresses of its banner and logo, best first
#[derive(Default)]
struct Listed {
    app: u32,
    banner: Vec<(String, bool)>,
    logo: Vec<String>,
    /// Background of the store page, for games without a banner
    page: Option<String>,
}

fn addresses(json: &str) -> Vec<Listed> {
    // The one place with braces inside text; without it, blocks can be found by their braces.
    let t = json.replace("${FILENAME}", "*").replace("\\/", "/");
    let field = |block: &str, name: &str| {
        let k = format!("\"{name}\"");
        let rest = &block[block.find(&k)? + k.len()..];
        let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
        Some(rest[..rest.find('"')?].to_string())
    };
    let mut out = vec![];
    for (at, _) in t.match_indices("\"asset_url_format\"") {
        let (Some(a), Some(b)) = (t[..at].rfind('{'), t[at..].find('}')) else { continue };
        let block = &t[a..at + b];
        let Some(format) = field(block, "asset_url_format") else { continue };
        let Some(app) = format.strip_prefix("steam/apps/").and_then(|r| r.split('/').next()?.parse().ok()) else { continue };
        let url = |name: &str| {
            let u = format!("/store_item_assets/{}", format.replace('*', &field(block, name)?));
            (u.bytes().all(|c| c.is_ascii_alphanumeric() || b"/._-?=&".contains(&c)) && !u.contains("..")).then_some(u)
        };
        out.push(Listed {
            app,
            banner: [("library_hero_2x", true), ("library_hero", false)].into_iter().filter_map(|(n, l)| Some((url(n)?, l))).collect(),
            page: url("raw_page_background").filter(|u| u.matches("steam/apps/").count() == 1),
            logo: ["library_logo_2x", "library_logo", "logo_2x", "logo"].into_iter().filter_map(url).collect(),
        });
    }
    out
}

/// Steam's own copy on this PC, in the current or the older folder layout.
fn local(root: &Path, app: u32, name: &str) -> Option<PathBuf> {
    let c = root.join(r"appcache\librarycache");
    let d = c.join(app.to_string());
    let inside = fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path().join(name));
    [d.join(name), c.join(format!("{app}_{name}"))].into_iter().chain(inside).find(|p| p.is_file())
}

/// The helper: get every picture that is missing for the shortcuts in `folder`, and print
/// each game's number when there is something new for it.
pub fn fetch(folder: &Path) {
    unsafe {
        crate::com();
        let _ = SetPriorityClass(GetCurrentProcess(), IDLE_PRIORITY_CLASS);
        let _ = SetPriorityClass(GetCurrentProcess(), PROCESS_MODE_BACKGROUND_BEGIN);
    }
    // Small pictures of the previous version
    let _ = fs::remove_dir_all(cache::data_dir().join("art"));
    let mut todo: Vec<u32> = cache::list(folder).unwrap_or_default().iter().filter_map(|e| steam::app_id(&folder.join(&e.file))).collect();
    let mut seen = std::collections::HashSet::new();
    todo.retain(|a| seen.insert(*a) && !was_asked(*a));
    // Work, then rest thirty times as long: never more than about 1% of the processor.
    let mut worked = std::time::Instant::now();
    let mut rest = move || {
        std::thread::sleep((worked.elapsed() * 30).min(std::time::Duration::from_secs(4)));
        worked = std::time::Instant::now();
    };
    let ready = |app: u32| {
        let mut o = std::io::stdout();
        // The main program has closed: stop.
        if writeln!(o, "{app}").and_then(|_| o.flush()).is_err() {
            std::process::exit(0);
        }
    };
    // First what is on this PC already: there at once
    if let Some(r) = steam::root() {
        for &a in &todo {
            let b = !banner(a, false).exists() && local(&r, a, "library_hero.jpg").is_some_and(|p| import(&p, &banner(a, false)).is_ok());
            let l = !logo(a).exists() && local(&r, a, "logo.png").is_some_and(|p| import_logo(&p, &logo(a)).is_ok());
            if b || l {
                ready(a);
                rest();
            }
        }
    }
    // Then the large originals
    for part in todo.chunks(50) {
        let ids: Vec<String> = part.iter().map(|a| format!("{{\"appid\":{a}}}")).collect();
        let ask = format!("{{\"ids\":[{}],\"context\":{{\"language\":\"english\",\"country_code\":\"US\"}},\"data_request\":{{\"include_assets\":true}}}}", ids.join(","));
        let ask: String = ask.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        let answer = get(HOSTS.0, &format!("/IStoreBrowseService/GetItems/v1/?input_json={ask}"));
        let mut known = answer.as_ref().ok().and_then(|a| a.as_ref()).map(|a| addresses(&String::from_utf8_lossy(a))).unwrap_or_default();
        for &app in part {
            let mut l = known.iter().position(|k| k.app == app).map(|i| known.swap_remove(i)).unwrap_or_default();
            // Older games keep theirs at plain addresses, which aren't always listed.
            let plain = |n: &str| format!("/store_item_assets/steam/apps/{app}/{n}");
            l.banner.extend([(plain("library_hero_2x.jpg"), true), (plain("library_hero.jpg"), false)]);
            l.logo.extend([plain("logo_2x.png"), plain("logo.png")]);
            let (mut online, mut new) = (matches!(answer, Ok(Some(_))), false);
            let tmp = dir().join(format!("{app}.download"));
            let mut have = |url: &str, use_it: &dyn Fn(&Path) -> bool| match get(HOSTS.1, url) {
                Ok(Some(b)) => fs::write(&tmp, b).is_ok() && use_it(&tmp),
                Ok(None) => false,
                Err(_) => { online = false; false }
            };
            for (url, large) in &l.banner {
                if !large && banner(app, false).exists() {
                    break;
                }
                if have(url, &|p| is_banner(p) && import(p, &banner(app, *large)).is_ok()) {
                    new = true;
                    break;
                }
            }
            if !banner(app, true).exists() && !banner(app, false).exists() {
                new |= l.page.into_iter().chain([plain("page_bg_raw.jpg")])
                    .any(|url| have(&url, &|p| is_wide(p) && import(p, &banner(app, false)).is_ok()));
            }
            if !logo(app).exists() {
                new |= l.logo.iter().any(|url| have(url, &|p| import_logo(p, &logo(app)).is_ok()));
            }
            let _ = fs::remove_file(&tmp);
            // After a lost connection, ask again next time.
            if online {
                let _ = fs::write(asked(app), b"2");
            }
            if new {
                ready(app);
            }
            rest();
        }
    }
}

/// Draws rows of the window, `len` pixels from `x0` on.
pub struct Rows<'a> {
    s: &'a Scene,
    pane: Option<Pane<'a>>,
    x0: usize,
    win: (i32, i32),
}

impl<'a> Rows<'a> {
    pub fn new(s: &'a Scene, win: (i32, i32), x0: i32, len: usize) -> Self {
        Rows { s, pane: (!s.glass.is_empty()).then(|| Pane::new(&s.glass, win, x0, len)), x0: x0 as usize, win }
    }

    pub fn draw(&self, y: i32, out: &mut [u32]) {
        let (s, x0, win) = (self.s, self.x0, self.win);
        if y as usize >= s.h {
            if let Some(p) = &self.pane {
                return p.draw(y, out);
            }
            // Two rows of a fine pattern stand in for the brightness steps in between.
            let k = ((y - s.h as i32) * 512 / (win.1 - s.h as i32).max(1)).clamp(0, 512);
            let v = |d: i32| (0..3).fold(0u32, |o, c| {
                let (a, b) = (s.base[0][c] as i32, s.base[1][c] as i32);
                o | (((a * 512 + (b - a) * k + d) >> 9) as u32) << (c * 8)
            });
            let f = if y & 1 == 0 { [v(64), v(320)] } else { [v(448), v(192)] };
            return simd::stripes(out, f[x0 & 1], f[(x0 + 1) & 1]);
        }
        let r = &s.px[s.skip + y as usize * s.w * 4..][..s.w * 4];
        if s.w as i32 == win.0 {
            simd::copy(out, &r[x0 * 4..]);
        } else {
            // Only for a moment while the window is being resized
            let pack = |p: &[u8]| u32::from_le_bytes([p[0], p[1], p[2], 0]);
            out.iter_mut().enumerate().for_each(|(i, o)| *o = pack(&r[(i + x0) * s.w / win.0 as usize * 4..]));
        }
    }
}
