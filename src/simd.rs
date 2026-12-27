//! The loops that touch every pixel, four pixels at a time. SSE2 is part of every 64-bit
//! x86 processor, so nothing has to be checked. Colours are 16 bits here, 8 of them a fraction.
use std::{arch::x86_64::*, sync::OnceLock};

/// Grain below one step of brightness, the same for the colours of a pixel. Without it, soft
/// gradients show stripes. Repeats after 2048 pixels; a few more are there to read past the end.
fn grain() -> &'static [[u16; 4]; 2052] {
    static GRAIN: OnceLock<Box<[[u16; 4]; 2052]>> = OnceLock::new();
    GRAIN.get_or_init(|| {
        let mut seed = 0x9e3779b9u32;
        let mut g = Box::new([[0u16; 4]; 2052]);
        for v in g.iter_mut() {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            *v = [(seed >> 24) as u16; 4];
        }
        g
    })
}

/// Some pixels between two stored colours: how many, after which colour, and where in between
pub struct Span {
    pub len: usize,
    pub cell: usize,
    pub at: f32,
    pub slope: f32,
}

/// A row of a small picture stretched to window size. `a` and `b` are its rows above and below,
/// `fy` the position between them; the result is colour * keep + add. `n`: where in the grain.
pub fn row(out: &mut [u32], spans: &[Span], a: &[[f32; 4]], b: &[[f32; 4]], fy: f32, keep: f32, add: [f32; 3], n: usize) {
    assert!(a.len() == b.len() && spans.iter().all(|s| s.cell < a.len()) && spans.iter().map(|s| s.len).sum::<usize>() == out.len());
    let g = grain().as_ptr();
    unsafe {
        let (fy, keep, add) = (_mm_set1_ps(fy), _mm_set1_ps(keep * 256.0), _mm_set_ps(0.0, add[2] * 256.0, add[1] * 256.0, add[0] * 256.0));
        // Kept off both ends, so that rounding on the way can't run over them, nor can the grain
        let (low, high) = (_mm_set1_ps(80.0), _mm_set1_ps(254.0 * 256.0));
        let colour = |k: usize| {
            let (p, q) = (_mm_loadu_ps(a[k].as_ptr()), _mm_loadu_ps(b[k].as_ptr()));
            let v = _mm_add_ps(p, _mm_mul_ps(_mm_sub_ps(q, p), fy));
            _mm_min_ps(_mm_max_ps(_mm_add_ps(_mm_mul_ps(v, keep), add), low), high)
        };
        // The fourth lane, unused, must be zero.
        let colours = _mm_set1_epi32(0xffffff);
        let short = |v: __m128| {
            let v = _mm_cvtps_epi32(v);
            // To 16 bits without a limit at 32767
            let v = _mm_srai_epi32(_mm_slli_epi32(v, 16), 16);
            _mm_packs_epi32(v, v)
        };
        let (mut to, mut n) = (out.as_mut_ptr(), n & 2047);
        for s in spans {
            let (p, q) = (colour(s.cell), colour((s.cell + 1).min(a.len() - 1)));
            let diff = _mm_sub_ps(q, p);
            let c = short(_mm_add_ps(p, _mm_mul_ps(diff, _mm_set1_ps(s.at))));
            let d = short(_mm_mul_ps(diff, _mm_set1_ps(s.slope)));
            let d2 = _mm_add_epi16(d, d);
            let d4 = _mm_add_epi16(d2, d2);
            let mut x = _mm_add_epi16(c, _mm_slli_si128(d, 8));
            let mut y = _mm_add_epi16(x, d2);
            let mut left = s.len;
            while left > 0 {
                let p = g.add(n) as *const __m128i;
                let u = _mm_srli_epi16(_mm_add_epi16(x, _mm_loadu_si128(p)), 8);
                let v = _mm_srli_epi16(_mm_add_epi16(y, _mm_loadu_si128(p.add(1))), 8);
                let four = _mm_and_si128(_mm_packus_epi16(u, v), colours);
                if left >= 4 {
                    _mm_storeu_si128(to as _, four);
                    (to, left, n) = (to.add(4), left - 4, (n + 4) & 2047);
                    x = _mm_add_epi16(x, d4);
                    y = _mm_add_epi16(y, d4);
                } else {
                    let mut t = [0u32; 4];
                    _mm_storeu_si128(t.as_mut_ptr() as _, four);
                    std::ptr::copy_nonoverlapping(t.as_ptr(), to, left);
                    (to, n) = (to.add(left), (n + left) & 2047);
                    left = 0;
                }
            }
        }
    }
}

/// Let `back` show through a row of a picture (BGRA bytes), which is changed in place. Opacity of
/// the picture: `across[x] * down / 256`, up to 256.
pub fn melt(px: &mut [u8], back: &[u32], across: &[[u16; 4]], down: u16, n: usize) {
    let len = back.len().min(px.len() / 4).min(across.len());
    let (g, n) = (grain(), n & 2047);
    unsafe {
        let (zero, full, colours) = (_mm_setzero_si128(), _mm_set1_epi16(256), _mm_set1_epi32(0xffffff));
        let down = _mm_set1_epi16(down as i16);
        let four = |p: *mut u8, d: *const u32, k: *const __m128i, n: usize| {
            // across * down / 256; both are up to 256, so the product needs its upper half too
            let part = |k: __m128i| _mm_or_si128(_mm_srli_epi16(_mm_mullo_epi16(k, down), 8), _mm_slli_epi16(_mm_mulhi_epu16(k, down), 8));
            let (k1, k2) = (part(_mm_loadu_si128(k)), part(_mm_loadu_si128(k.add(1))));
            if _mm_movemask_epi8(_mm_cmpeq_epi16(_mm_and_si128(k1, k2), full)) == 0xffff {
                // Only the picture; its fourth byte is cleared as everywhere else.
                return _mm_storeu_si128(p as _, _mm_and_si128(_mm_loadu_si128(p as _), colours));
            }
            let (d, s) = (_mm_loadu_si128(d as _), _mm_loadu_si128(p as _));
            let grain = g.as_ptr().add(n) as *const __m128i;
            let half = |d: __m128i, s: __m128i, k: __m128i, g: __m128i| {
                let v = _mm_add_epi16(_mm_mullo_epi16(s, k), _mm_mullo_epi16(d, _mm_sub_epi16(full, k)));
                _mm_srli_epi16(_mm_adds_epu16(v, g), 8)
            };
            let x = half(_mm_unpacklo_epi8(d, zero), _mm_unpacklo_epi8(s, zero), k1, _mm_loadu_si128(grain));
            let y = half(_mm_unpackhi_epi8(d, zero), _mm_unpackhi_epi8(s, zero), k2, _mm_loadu_si128(grain.add(1)));
            _mm_storeu_si128(p as _, _mm_and_si128(_mm_packus_epi16(x, y), colours));
        };
        let whole = len / 4 * 4;
        for i in (0..whole).step_by(4) {
            four(px.as_mut_ptr().add(i * 4), back.as_ptr().add(i), across.as_ptr().add(i) as _, (n + i) & 2047);
        }
        if whole < len {
            let m = len - whole;
            let (mut d, mut p, mut k) = ([0u32; 4], [0u8; 16], [[0u16; 4]; 4]);
            d[..m].copy_from_slice(&back[whole..len]);
            p[..m * 4].copy_from_slice(&px[whole * 4..len * 4]);
            k[..m].copy_from_slice(&across[whole..len]);
            four(p.as_mut_ptr(), d.as_ptr(), k.as_ptr() as _, (n + whole) & 2047);
            px[whole * 4..len * 4].copy_from_slice(&p[..m * 4]);
        }
    }
}

/// Put a row of an icon (premultiplied BGRA) over `out`.
pub fn over(out: &mut [u32], px: &[u8]) {
    let len = out.len().min(px.len() / 4);
    unsafe {
        let (zero, full, colours) = (_mm_setzero_si128(), _mm_set1_epi16(256), _mm_set1_epi32(0xffffff));
        let four = |o: *mut u32, p: *const u8| {
            let s = _mm_loadu_si128(p as _);
            let a = _mm_srli_epi32(s, 24);
            // Most pixels of an icon are either solid or clear.
            if _mm_movemask_epi8(_mm_cmpeq_epi32(a, _mm_set1_epi32(255))) == 0xffff {
                return _mm_storeu_si128(o as _, _mm_and_si128(s, colours));
            }
            if _mm_movemask_epi8(_mm_cmpeq_epi32(a, zero)) == 0xffff {
                return;
            }
            let d = _mm_loadu_si128(o as _);
            let half = |d: __m128i, s: __m128i| {
                let a = _mm_shufflehi_epi16(_mm_shufflelo_epi16(s, 0xff), 0xff);
                let clear = _mm_sub_epi16(full, _mm_add_epi16(a, _mm_srli_epi16(a, 7)));
                _mm_srli_epi16(_mm_mullo_epi16(d, clear), 8)
            };
            let v = _mm_packus_epi16(half(_mm_unpacklo_epi8(d, zero), _mm_unpacklo_epi8(s, zero)), half(_mm_unpackhi_epi8(d, zero), _mm_unpackhi_epi8(s, zero)));
            _mm_storeu_si128(o as _, _mm_and_si128(_mm_adds_epu8(v, s), colours));
        };
        let whole = len / 4 * 4;
        for i in (0..whole).step_by(4) {
            four(out.as_mut_ptr().add(i), px.as_ptr().add(i * 4));
        }
        if whole < len {
            let m = len - whole;
            let (mut o, mut p) = ([0u32; 4], [0u8; 16]);
            o[..m].copy_from_slice(&out[whole..len]);
            p[..m * 4].copy_from_slice(&px[whole * 4..len * 4]);
            four(o.as_mut_ptr(), p.as_ptr());
            out[whole..len].copy_from_slice(&o[..m]);
        }
    }
}

/// Fill with two colours in turn.
pub fn stripes(out: &mut [u32], a: u32, b: u32) {
    let whole = out.len() / 4 * 4;
    unsafe {
        let v = _mm_set_epi32(b as i32, a as i32, b as i32, a as i32);
        for i in (0..whole).step_by(4) {
            _mm_storeu_si128(out.as_mut_ptr().add(i) as _, v);
        }
    }
    out[whole..].iter_mut().enumerate().for_each(|(i, o)| *o = if i & 1 == 0 { a } else { b });
}

/// Copy pixels stored as bytes.
pub fn copy(out: &mut [u32], px: &[u8]) {
    assert!(px.len() >= out.len() * 4);
    unsafe { std::ptr::copy_nonoverlapping(px.as_ptr(), out.as_mut_ptr() as *mut u8, out.len() * 4) }
}
