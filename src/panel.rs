//! The settings panel. It exists only while open and is drawn with the same routines as the grid.
use crate::{settings::*, App};
use windows::Win32::{Foundation::*, Graphics::Gdi::*};

pub struct Panel {
    pub scroll: i32,
    /// Slider being dragged
    pub drag: Option<usize>,
    /// Installed fonts, while the font list is showing
    fonts: Option<Vec<String>>,
}

/// Things that open a dialog, run by the window procedure once App is no longer borrowed.
pub enum Action {
    None,
    Color(usize),
    Folder,
}

enum Row {
    Head(&'static str),
    Slider(usize, &'static str, i32, &'static str),
    Toggle(usize, &'static str),
    Choice(usize, &'static str, &'static [&'static str]),
    Color(usize, &'static str),
    Themes,
    Font,
    Folder,
    Reload,
    Reset,
}

const ROWS: [Row; 50] = [
    Row::Head("TEXT"),
    Row::Font,
    Row::Slider(FONT_SIZE, "Size", 1, " pt"),
    Row::Toggle(BOLD, "Bold"),
    Row::Toggle(ITALIC, "Italic"),
    Row::Choice(LINES, "Lines per name", &["Off", "1", "2", "3", "4", "5", "6"]),
    Row::Head("ICONS"),
    Row::Slider(ICON_SIZE, "Size", 4, ""),
    Row::Slider(SPACING, "Spacing", 2, ""),
    Row::Slider(RADIUS, "Round corners", 5, "%"),
    Row::Choice(SORT, "Order", &["Name", "Newest"]),
    Row::Head("COLOURS"),
    Row::Themes,
    Row::Color(BACKGROUND, "Background"),
    Row::Color(TEXT, "Text"),
    Row::Color(ACCENT, "Highlight"),
    Row::Slider(OPACITY, "Window opacity", 5, "%"),
    Row::Head("GAME BANNER"),
    Row::Choice(ART, "Show game on", &["Off", "Hover", "Click"]),
    Row::Slider(BANNER, "Banner height", 5, "%"),
    Row::Head("GLASS BEHIND THE GAMES"),
    Row::Choice(STYLE, "Show", &["Mirrored", "Whole artwork"]),
    Row::Slider(BLUR, "Blur", 5, "%"),
    Row::Slider(AMBIENT, "Colour from picture", 5, "%"),
    Row::Slider(BRIGHT, "Brightness", 5, "%"),
    Row::Slider(TINT, "Tint strength", 5, "%"),
    Row::Color(TINT_COLOR, "Tint colour"),
    Row::Slider(SHADE, "Darker downwards", 5, "%"),
    Row::Slider(WHOLE, "Blur", 5, "%"),
    Row::Slider(WHOLE + 1, "Colour from picture", 5, "%"),
    Row::Slider(WHOLE + 2, "Brightness", 5, "%"),
    Row::Slider(WHOLE + 3, "Tint strength", 5, "%"),
    Row::Color(WHOLE + 4, "Tint colour"),
    Row::Slider(WHOLE + 5, "Darker downwards", 5, "%"),
    Row::Head("WALLPAPER GLASS (WHEN BANNER IS OFF)"),
    Row::Toggle(GLASS, "Wallpaper glass"),
    Row::Slider(GLASS_BLUR, "Wallpaper blur", 5, "%"),
    Row::Slider(GLASS_TINT, "Wallpaper tint", 5, "%"),
    Row::Head("WINDOW AND SEARCH"),
    Row::Toggle(SCROLLBAR, "Scroll bar"),
    Row::Toggle(SEARCH_BAR, "Search bar"),
    Row::Toggle(TYPE_SEARCH, "Search by typing"),
    Row::Toggle(SHOW_COUNT, "Number of games"),
    Row::Toggle(SHOW_TIME, "Loading time"),
    Row::Head("GAMES"),
    Row::Choice(SINGLE_CLICK, "Start with", &["Double click", "One click"]),
    Row::Choice(AFTER_LAUNCH, "After starting", &["Stay", "Minimise", "Close"]),
    Row::Toggle(STEAM, "Switch Steam account"),
    Row::Folder,
    Row::Reload,
];
const LAST: Row = Row::Reset;

/// The rows to show: each way of showing the picture has its own sliders.
fn rows(whole: bool) -> impl Iterator<Item = &'static Row> {
    ROWS.iter().chain(std::iter::once(&LAST)).filter(move |r| match r {
        Row::Slider(k, ..) | Row::Color(k, _) => {
            if whole { !GLASS_OF.contains(k) } else { !(WHOLE..WHOLE + GLASS_OF.len()).contains(k) }
        }
        _ => true,
    })
}

fn installed_fonts(dc: HDC) -> Vec<String> {
    unsafe extern "system" fn add(lf: *const LOGFONTW, _: *const TEXTMETRICW, _: u32, out: LPARAM) -> i32 {
        let n = &(*lf).lfFaceName;
        let s = String::from_utf16_lossy(&n[..n.iter().position(|c| *c == 0).unwrap_or(n.len())]);
        if !s.starts_with('@') {
            (*(out.0 as *mut Vec<String>)).push(s);
        }
        1
    }
    let mut v: Vec<String> = Vec::new();
    let lf = LOGFONTW { lfCharSet: DEFAULT_CHARSET, ..Default::default() };
    unsafe { EnumFontFamiliesExW(dc, &lf, Some(add), LPARAM(&mut v as *mut _ as isize), 0); }
    v.sort_by_key(|s| s.to_lowercase());
    v.dedup();
    v.insert(0, String::new());
    v
}

impl App {
    pub fn toggle_panel(&mut self) {
        if self.panel.take().is_some() {
            self.save_config();
        } else {
            self.panel = Some(Panel { scroll: 0, drag: None, fonts: None });
        }
        self.hover = None;
        self.invalidate();
    }

    pub fn panel_left(&self) -> i32 {
        if self.panel.is_some() { (self.w - self.px(390)).max(0) } else { self.w }
    }
    fn panel_top(&self) -> i32 {
        self.px(48)
    }
    fn row_h(&self, r: &Row) -> i32 {
        self.px(if matches!(r, Row::Head(_)) { 38 } else { 34 })
    }

    pub fn panel_scroll(&mut self, d: i32) {
        let rows = rows(self.set.on(STYLE)).map(|r| self.row_h(r)).sum::<i32>() + self.px(12);
        let (line, view) = (self.px(30), self.h - self.panel_top());
        if let Some(p) = &mut self.panel {
            let total = p.fonts.as_ref().map_or(rows, |f| f.len() as i32 * line);
            p.scroll = (p.scroll + d).clamp(0, (total - view).max(0));
        }
        self.invalidate();
    }

    /// The right-hand part of a row, where its control sits.
    fn control(&self, y: i32, h: i32) -> RECT {
        RECT { left: self.w - self.px(236), top: y + self.px(5), right: self.w - self.px(20), bottom: y + h - self.px(5) }
    }
    fn track(&self, c: RECT) -> (i32, i32) {
        (c.left, c.right - self.px(48))
    }

    fn slide(&mut self, k: usize, x: i32) {
        let step = rows(self.set.on(STYLE)).find_map(|r| match r { Row::Slider(i, _, s, _) if *i == k => Some(*s), _ => None }).unwrap_or(1);
        let (a, b) = self.track(self.control(0, 0));
        let (lo, hi) = Settings::range(k);
        let f = ((x - a) as f32 / (b - a).max(1) as f32).clamp(0.0, 1.0);
        let v = lo + ((hi - lo) as f32 * f / step as f32).round() as i32 * step;
        self.change(k, v);
    }

    pub fn panel_drag(&mut self, x: i32) -> bool {
        match self.panel.as_ref().and_then(|p| p.drag) {
            Some(k) => { self.slide(k, x); true }
            None => false,
        }
    }

    pub fn panel_click(&mut self, x: i32, y: i32) -> Action {
        let (top, close) = (self.panel_top(), self.w - self.px(52));
        let Some(p) = &mut self.panel else { return Action::None };
        if y < top {
            if x > close {
                self.toggle_panel();
            } else if p.fonts.take().is_some() {
                p.scroll = 0;
                self.invalidate();
            }
            return Action::None;
        }
        let cy = y - top + p.scroll;
        if let Some(f) = &p.fonts {
            if let Some(name) = f.get((cy / (30 * self.dpi / 96)) as usize) {
                self.set.font = name.clone();
                self.apply();
            }
            return Action::None;
        }
        let mut ry = 0;
        for r in rows(self.set.on(STYLE)) {
            let h = self.row_h(r);
            if cy >= ry && cy < ry + h {
                let c = self.control(0, h);
                let part = |n: usize| ((x - c.left) * n as i32 / (c.right - c.left)).clamp(0, n as i32 - 1) as usize;
                match r {
                    Row::Head(_) => {}
                    Row::Slider(k, ..) => {
                        if x >= c.left - self.px(8) {
                            if let Some(p) = &mut self.panel {
                                p.drag = Some(*k);
                            }
                            self.slide(*k, x);
                        }
                    }
                    Row::Toggle(k, _) => self.change(*k, 1 - self.set.v[*k]),
                    Row::Choice(k, _, o) => if x >= c.left { self.change(*k, part(o.len()) as i32) },
                    Row::Color(k, _) => return Action::Color(*k),
                    Row::Themes => if x >= c.left {
                        let t = THEMES[part(THEMES.len())];
                        self.set.set(BACKGROUND, t.0);
                        self.set.set(TEXT, t.1);
                        self.set.set(ACCENT, t.2);
                        self.apply();
                    },
                    Row::Font => {
                        let f = installed_fonts(self.dc);
                        let at = f.iter().position(|n| *n == self.set.font).unwrap_or(0) as i32;
                        self.panel = Some(Panel { scroll: 0, drag: None, fonts: Some(f) });
                        self.panel_scroll((at - 4) * self.px(30));
                    }
                    Row::Folder => return Action::Folder,
                    Row::Reload => self.start_refresh(true),
                    Row::Reset => {
                        self.set.reset();
                        self.rescale();
                        self.apply();
                    }
                }
                break;
            }
            ry += h;
        }
        Action::None
    }

    pub unsafe fn draw_panel(&mut self, buf: &mut [u32]) {
        let Some(p) = &self.panel else { return };
        let (l, top, s) = (self.panel_left(), self.panel_top(), &self.set);
        let (bg, line, dim, fg, accent) = (s.mix(TEXT, 5), s.mix(TEXT, 16), s.mix(TEXT, 60), s.v[TEXT] as u32, s.v[ACCENT] as u32);
        // On glass the panel lets a little of the picture through.
        let back = if self.glass.is_some() || self.set.on(ART) { bg | 40 << 24 } else { bg };
        let under = RECT { left: l, top: 0, right: self.w, bottom: self.h };
        self.background(buf, under);
        self.fill(buf, under, back);
        // Shapes first, words after: GDI text and direct pixel writes must not interleave.
        let mut words: Vec<(String, RECT, u32, DRAW_TEXT_FORMAT)> = vec![];
        let x = l + self.px(20);
        let right = self.w - self.px(20);
        if let Some(f) = &p.fonts {
            let h = self.px(30);
            for (i, name) in f.iter().enumerate().skip((p.scroll / h) as usize).take((self.h / h) as usize + 1) {
                let y = top + i as i32 * h - p.scroll;
                let r = RECT { left: x, top: y, right, bottom: y + h };
                if *name == s.font {
                    self.round(buf, RECT { left: x - self.px(8), ..r }, self.px(5), s.mix(ACCENT, 45));
                }
                words.push((if name.is_empty() { "Windows default".into() } else { name.clone() }, r, fg, DT_LEFT));
            }
        } else {
            let mut y = top - p.scroll;
            for r in rows(self.set.on(STYLE)) {
                let h = self.row_h(r);
                let c = self.control(y, h);
                let label = RECT { left: x, top: y, right: c.left - self.px(8), bottom: y + h };
                let mut name = |t: &str| words.push((t.into(), label, fg, DT_LEFT));
                match r {
                    Row::Head(t) => words.push(((*t).into(), RECT { top: y + self.px(10), right, ..label }, dim, DT_LEFT)),
                    Row::Slider(k, t, _, unit) => {
                        name(t);
                        let (a, b) = self.track(c);
                        let (lo, hi) = Settings::range(*k);
                        let (m, k2) = ((c.top + c.bottom) / 2, self.px(7));
                        let at = a + (b - a) * (s.v[*k] - lo) / (hi - lo);
                        self.round(buf, RECT { left: a, right: b, top: m - self.px(2), bottom: m + self.px(2) }, self.px(2), line);
                        self.round(buf, RECT { left: a, right: at, top: m - self.px(2), bottom: m + self.px(2) }, self.px(2), accent);
                        self.round(buf, RECT { left: at - k2, right: at + k2, top: m - k2, bottom: m + k2 }, k2, accent);
                        words.push((format!("{}{unit}", s.v[*k]), RECT { left: b, ..c }, dim, DT_RIGHT));
                    }
                    Row::Toggle(k, t) => {
                        name(t);
                        let (on, m, k2) = (s.on(*k), (c.top + c.bottom) / 2, self.px(9));
                        let b = RECT { left: c.right - self.px(36), right: c.right, top: m - k2, bottom: m + k2 };
                        self.round(buf, b, k2, if on { accent } else { line });
                        let (e, d) = (self.px(3), k2 * 2 - self.px(6));
                        let kx = if on { b.right - e - d } else { b.left + e };
                        self.round(buf, RECT { left: kx, right: kx + d, top: b.top + e, bottom: b.top + e + d }, d / 2, if on { bg } else { dim });
                    }
                    Row::Choice(k, t, o) => {
                        name(t);
                        self.round(buf, c, self.px(5), line);
                        let w = (c.right - c.left) / o.len() as i32;
                        for (i, t) in o.iter().enumerate() {
                            let b = RECT { left: c.left + w * i as i32, right: c.left + w * (i as i32 + 1), ..c };
                            let on = s.v[*k] == i as i32;
                            if on {
                                self.round(buf, b, self.px(5), s.mix(ACCENT, 60));
                            }
                            words.push(((*t).into(), b, if on { fg } else { dim }, DT_CENTER));
                        }
                    }
                    Row::Color(k, t) => {
                        name(t);
                        let b = RECT { left: c.right - self.px(60), ..c };
                        self.round(buf, b, self.px(5), dim);
                        let e = 1;
                        self.round(buf, RECT { left: b.left + e, top: b.top + e, right: b.right - e, bottom: b.bottom - e }, self.px(4), s.v[*k] as u32);
                        words.push((format!("#{:06X}", s.v[*k]), RECT { right: b.left - self.px(10), ..c }, dim, DT_RIGHT));
                    }
                    Row::Themes => {
                        name("Theme");
                        let w = (c.right - c.left) / THEMES.len() as i32;
                        for (i, t) in THEMES.iter().enumerate() {
                            let b = RECT { left: c.left + w * i as i32 + 1, right: c.left + w * (i as i32 + 1) - 2, ..c };
                            let on = (s.v[BACKGROUND], s.v[TEXT], s.v[ACCENT]) == *t;
                            self.round(buf, b, self.px(5), if on { fg } else { line });
                            let e = if on { self.px(2) } else { 1 };
                            self.round(buf, RECT { left: b.left + e, top: b.top + e, right: b.right - e, bottom: b.bottom - e }, self.px(4), t.0 as u32);
                            let (mx, my, d) = ((b.left + b.right) / 2, (b.top + b.bottom) / 2, self.px(5));
                            self.round(buf, RECT { left: mx - d, right: mx + d, top: my - d, bottom: my + d }, d, t.2 as u32);
                        }
                    }
                    Row::Font => {
                        name("Font");
                        self.round(buf, c, self.px(5), line);
                        let t = if s.font.is_empty() { "Windows default" } else { &s.font };
                        words.push((format!("{t}  >"), RECT { left: c.left + self.px(10), right: c.right - self.px(10), ..c }, fg, DT_RIGHT));
                    }
                    Row::Folder | Row::Reload | Row::Reset => {
                        let b = RECT { left: x, ..c };
                        self.round(buf, b, self.px(5), line);
                        let t = match r { Row::Folder => "Choose folder...", Row::Reload => "Reload all icons", _ => "Reset to defaults" };
                        words.push((t.into(), b, fg, DT_CENTER));
                    }
                }
                y += h;
            }
        }
        let old = SelectObject(self.dc, self.ui_font.into());
        let f = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
        for (t, r, c, a) in &words {
            self.text(t, *r, *c, *a | f);
        }
        let _ = GdiFlush();
        let head = RECT { left: l, top: 0, right: self.w, bottom: top };
        self.background(buf, head);
        self.fill(buf, head, back);
        self.fill(buf, RECT { left: l, top: top - 1, right: self.w, bottom: top }, line);
        let head = RECT { left: x, top: 0, right, bottom: top };
        self.text(if p.fonts.is_some() { "<  Back" } else { "Settings" }, head, fg, DT_LEFT | f);
        self.text("\u{d7}", head, dim, DT_RIGHT | f);
        let _ = GdiFlush();
        SelectObject(self.dc, old);
    }
}
