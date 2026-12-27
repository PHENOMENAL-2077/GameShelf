//! Every option is one number in a table, so saving, loading, limits and reset are shared.
use crate::cache;
use std::{collections::BTreeMap, path::PathBuf};
use windows::Win32::Foundation::RECT;

pub const ICON_SIZE: usize = 0;
pub const RADIUS: usize = 1;
pub const SPACING: usize = 2;
pub const LINES: usize = 3;
pub const FONT_SIZE: usize = 4;
pub const BOLD: usize = 5;
pub const ITALIC: usize = 6;
pub const BACKGROUND: usize = 7;
pub const TEXT: usize = 8;
pub const ACCENT: usize = 9;
pub const OPACITY: usize = 10;
pub const SEARCH_BAR: usize = 11;
pub const TYPE_SEARCH: usize = 12;
pub const SHOW_COUNT: usize = 13;
pub const SHOW_TIME: usize = 14;
pub const SINGLE_CLICK: usize = 15;
pub const AFTER_LAUNCH: usize = 16;
pub const SORT: usize = 17;
pub const GLASS: usize = 18;
pub const GLASS_BLUR: usize = 19;
pub const GLASS_TINT: usize = 20;
pub const STEAM: usize = 21;
pub const ART: usize = 22;
pub const BANNER: usize = 23;
pub const AMBIENT: usize = 24;
pub const SCROLLBAR: usize = 25;
/// The glass behind the games
pub const BLUR: usize = 26;
pub const BRIGHT: usize = 27;
pub const TINT: usize = 28;
pub const TINT_COLOR: usize = 29;
pub const SHADE: usize = 30;
/// 0 = the picture goes on mirrored below the banner, 1 = the whole picture lies behind everything
pub const STYLE: usize = 31;
/// The whole picture has sliders of its own, in the order of `GLASS_OF`.
pub const WHOLE: usize = 32;
pub const COUNT: usize = 38;

/// Blur, colour, brightness, tint, its colour and darkness below, for the mirrored picture
pub const GLASS_OF: [usize; 6] = [BLUR, AMBIENT, BRIGHT, TINT, TINT_COLOR, SHADE];

/// name, default, min, max
const DEFS: [(&str, i32, i32, i32); COUNT] = [
    ("icon_size", 80, 32, 128),
    ("corner_radius", 0, 0, 50),
    ("spacing", 8, 0, 48),
    ("name_lines", 3, 0, 6),
    ("font_size", 9, 6, 24),
    ("bold", 0, 0, 1),
    ("italic", 0, 0, 1),
    ("background", 0x1e1e1e, 0, 0xffffff),
    ("text", 0xf2f2f2, 0, 0xffffff),
    ("accent", 0x5b8def, 0, 0xffffff),
    ("opacity", 100, 40, 100),
    ("search_bar", 0, 0, 1),
    ("type_to_search", 1, 0, 1),
    ("show_count", 0, 0, 1),
    ("show_time", 0, 0, 1),
    ("single_click", 0, 0, 1),
    ("after_launch", 0, 0, 2),
    ("sort", 0, 0, 1),
    ("glass", 0, 0, 1),
    ("glass_blur", 40, 0, 100),
    ("glass_tint", 55, 0, 95),
    ("switch_steam_account", 1, 0, 1),
    ("game_background", 1, 0, 2),
    ("banner_height", 40, 20, 70),
    ("banner_colour", 60, 0, 100),
    ("scroll_bar", 1, 0, 1),
    ("games_blur", 100, 0, 100),
    ("games_brightness", 100, 20, 200),
    ("games_tint", 0, 0, 95),
    ("games_tint_colour", 0x000000, 0, 0xffffff),
    ("games_darker_below", 50, 0, 100),
    ("games_whole_artwork", 0, 0, 1),
    ("whole_blur", 60, 0, 100),
    ("whole_colour", 100, 0, 100),
    ("whole_brightness", 100, 20, 200),
    ("whole_tint", 0, 0, 95),
    ("whole_tint_colour", 0x000000, 0, 0xffffff),
    ("whole_darker_below", 0, 0, 100),
];

/// background, text, accent
pub const THEMES: [(i32, i32, i32); 8] = [
    (0x1e1e1e, 0xf2f2f2, 0x5b8def),
    (0x000000, 0xffffff, 0x8a8a8a),
    (0x10182b, 0xdfe8ff, 0x4f8cff),
    (0x1d1429, 0xf0e6ff, 0xa66bff),
    (0x10201a, 0xe0f5ea, 0x35b57c),
    (0x261414, 0xffe8e4, 0xe2553d),
    (0x2b2620, 0xf6ead8, 0xe0a040),
    (0xf4f4f4, 0x1a1a1a, 0x3b78e7),
];

pub struct Settings {
    pub v: [i32; COUNT],
    /// Empty = the font Windows uses for icon names
    pub font: String,
    pub folder: Option<PathBuf>,
    /// Steam game number -> account picked by hand
    pub accounts: BTreeMap<u32, u64>,
    pub window: Option<(RECT, bool)>,
}

impl Settings {
    pub fn load() -> Self {
        let mut s = Settings { v: DEFS.map(|d| d.1), font: String::new(), folder: None, accounts: BTreeMap::new(), window: None };
        for line in std::fs::read_to_string(cache::data_dir().join("config.txt")).unwrap_or_default().lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k {
                "folder" => s.folder = Some(v.into()),
                "font" => s.font = v.into(),
                "window" => {
                    let n: Vec<i32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
                    if n.len() == 5 && n[2] - n[0] > 200 && n[3] - n[1] > 150 {
                        s.window = Some((RECT { left: n[0], top: n[1], right: n[2], bottom: n[3] }, n[4] != 0));
                    }
                }
                _ => {
                    if let Some(app) = k.strip_prefix("steam_account.") {
                        if let (Ok(a), Ok(id)) = (app.parse(), v.parse()) {
                            s.accounts.insert(a, id);
                        }
                        continue;
                    }
                    let n = match v.strip_prefix('#') {
                        Some(h) => i32::from_str_radix(h, 16).ok(),
                        None => v.parse().ok(),
                    };
                    if let (Some(i), Some(n)) = (DEFS.iter().position(|d| d.0 == k), n) {
                        s.set(i, n);
                    }
                }
            }
        }
        s
    }

    pub fn save(&self) {
        let mut o = String::new();
        for (d, v) in DEFS.iter().zip(self.v) {
            o += &if d.3 == 0xffffff { format!("{}=#{v:06x}\n", d.0) } else { format!("{}={v}\n", d.0) };
        }
        o += &format!("font={}\n", self.font);
        for (a, id) in &self.accounts {
            o += &format!("steam_account.{a}={id}\n");
        }
        if let Some((r, max)) = self.window {
            o += &format!("window={},{},{},{},{}\n", r.left, r.top, r.right, r.bottom, max as i32);
        }
        if let Some(f) = &self.folder {
            o += &format!("folder={}\n", f.display());
        }
        let _ = std::fs::write(cache::data_dir().join("config.txt"), o);
    }

    /// Returns whether anything changed.
    pub fn set(&mut self, k: usize, v: i32) -> bool {
        let v = v.clamp(DEFS[k].2, DEFS[k].3);
        std::mem::replace(&mut self.v[k], v) != v
    }
    pub fn range(k: usize) -> (i32, i32) {
        (DEFS[k].2, DEFS[k].3)
    }
    pub fn on(&self, k: usize) -> bool {
        self.v[k] != 0
    }
    /// The present value of slider `i` of the glass behind the games, see `GLASS_OF`
    pub fn glass(&self, i: usize) -> i32 {
        self.v[if self.on(STYLE) { WHOLE + i } else { GLASS_OF[i] }]
    }
    pub fn reset(&mut self) {
        self.v = DEFS.map(|d| d.1);
        self.font.clear();
    }
    /// Background blended towards another colour: hover, borders, dim text...
    pub fn mix(&self, k: usize, percent: u32) -> u32 {
        let (a, b) = (self.v[BACKGROUND] as u32, self.v[k] as u32);
        [0, 8, 16].iter().fold(0, |o, s| o | (((a >> s & 255) * (100 - percent) + (b >> s & 255) * percent) / 100) << s)
    }
    /// See-through colour for fills: `percent` of colour k over whatever is behind.
    pub fn over(&self, k: usize, percent: u32) -> u32 {
        self.v[k] as u32 | (255 - percent * 255 / 100) << 24
    }
    pub fn is_dark(&self) -> bool {
        let c = self.v[BACKGROUND];
        (c >> 16 & 255) * 3 + (c >> 8 & 255) * 6 + (c & 255) < 1280
    }
}
