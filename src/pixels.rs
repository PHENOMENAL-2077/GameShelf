//! Pixel buffers (premultiplied BGRA) and resampling.

/// For each output pixel: first source index and its weights (sum = 1).
fn weights(s: usize, d: usize) -> Vec<(usize, Vec<f32>)> {
    let r = s as f32 / d as f32;
    (0..d)
        .map(|i| {
            if s >= d {
                // Area average.
                let (a, b) = (i as f32 * r, (i + 1) as f32 * r);
                let first = a.floor() as usize;
                let last = (b.ceil() as usize).clamp(first + 1, s);
                let w = (first..last)
                    .map(|k| ((b.min(k as f32 + 1.0) - a.max(k as f32)).max(0.0)) / r)
                    .collect();
                (first, w)
            } else {
                // Linear interpolation.
                let c = ((i as f32 + 0.5) * r - 0.5).clamp(0.0, (s - 1) as f32);
                let k = (c.floor() as usize).min(s.saturating_sub(2));
                let f = c - k as f32;
                if s == 1 { (0, vec![1.0]) } else { (k, vec![1.0 - f, f]) }
            }
        })
        .collect()
}

/// Resample a square image.
pub fn resample(src: &[u8], s: usize, d: usize) -> Vec<u8> {
    if s == d {
        return src.to_vec();
    }
    let w = weights(s, d);
    let mut tmp = vec![0f32; d * s * 4];
    for y in 0..s {
        for (x, (first, ws)) in w.iter().enumerate() {
            let o = (y * d + x) * 4;
            for (k, wt) in ws.iter().enumerate() {
                let i = (y * s + first + k) * 4;
                for c in 0..4 {
                    tmp[o + c] += src[i + c] as f32 * wt;
                }
            }
        }
    }
    let mut out = vec![0u8; d * d * 4];
    let mut row = vec![0f32; d * 4];
    for (y, (first, ws)) in w.iter().enumerate() {
        row.fill(0.0);
        for (k, wt) in ws.iter().enumerate() {
            let t = &tmp[(first + k) * d * 4..][..d * 4];
            for (r, t) in row.iter_mut().zip(t) {
                *r += t * wt;
            }
        }
        for (o, r) in out[y * d * 4..][..d * 4].iter_mut().zip(&row) {
            *o = (r + 0.5) as u8;
        }
    }
    out
}

/// Bring an icon to `d` x `d`; tiny pixel-art icons are enlarged with hard edges first.
pub fn normalize(src: Vec<u8>, s: usize, d: usize) -> Vec<u8> {
    let k = d / s;
    if s <= 48 && k >= 2 {
        let n = s * k;
        let mut big = vec![0u8; n * n * 4];
        for y in 0..n {
            for x in 0..n {
                let (o, i) = ((y * n + x) * 4, ((y / k) * s + x / k) * 4);
                big[o..o + 4].copy_from_slice(&src[i..i + 4]);
            }
        }
        return resample(&big, n, d);
    }
    resample(&src, s, d)
}

/// Pad a w x h image to a centred square.
pub fn square(src: Vec<u8>, w: usize, h: usize) -> (Vec<u8>, usize) {
    if w == h {
        return (src, w);
    }
    let n = w.max(h);
    let (ox, oy) = ((n - w) / 2, (n - h) / 2);
    let mut out = vec![0u8; n * n * 4];
    for y in 0..h {
        out[((y + oy) * n + ox) * 4..][..w * 4].copy_from_slice(&src[y * w * 4..][..w * 4]);
    }
    (out, n)
}

/// How much of pixel (x, y) lies inside a w x h rectangle with corner radius r.
pub fn coverage(x: i32, y: i32, w: i32, h: i32, r: f32) -> f32 {
    let d = |v: i32, n: i32| {
        let v = v as f32 + 0.5;
        (r - v).max(v - (n as f32 - r)).max(0.0)
    };
    let (dx, dy) = (d(x, w), d(y, h));
    (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
}
