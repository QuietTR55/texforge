//! Curve logic for the Path tool: a Catmull-Rom curve through control points, even sampling
//! by arc length, taper, and turning a polyline into brush dabs. Pure CPU code; the editor
//! (`app/pathtool.rs`) decides where the points are and projects them to the screen.

use crate::alpha::Rng;
use crate::document::Brush;
use crate::engine::Dab;

/// Point `t` (0..=1) of segment `seg` of a Catmull-Rom curve through `pts`. Open curves
/// repeat their end points; closed curves wrap around. `seg` is 0..segment count.
pub fn catmull_rom<const N: usize>(pts: &[[f32; N]], closed: bool, seg: usize, t: f32) -> [f32; N] {
    let n = pts.len();
    let at = |i: isize| -> [f32; N] {
        let k = if closed {
            i.rem_euclid(n as isize) as usize
        } else {
            i.clamp(0, n as isize - 1) as usize
        };
        pts[k]
    };
    let (p0, p1, p2, p3) = (at(seg as isize - 1), at(seg as isize), at(seg as isize + 1), at(seg as isize + 2));
    let (t2, t3) = (t * t, t * t * t);
    std::array::from_fn(|c| {
        0.5 * (2.0 * p1[c]
            + (-p0[c] + p2[c]) * t
            + (2.0 * p0[c] - 5.0 * p1[c] + 4.0 * p2[c] - p3[c]) * t2
            + (-p0[c] + 3.0 * p1[c] - 3.0 * p2[c] + p3[c]) * t3)
    })
}

/// Number of curve segments: `n - 1` for an open path, `n` for a closed one.
pub fn segment_count(points: usize, closed: bool) -> usize {
    match points {
        0 | 1 => 0,
        n if closed => n,
        n => n - 1,
    }
}

/// A dense polyline along the curve, `per_seg` samples per segment. It passes through every
/// control point, and an open curve ends on the last one. One point gives just that point.
pub fn dense<const N: usize>(pts: &[[f32; N]], closed: bool, per_seg: usize) -> Vec<[f32; N]> {
    if pts.len() < 2 {
        return pts.to_vec();
    }
    let per_seg = per_seg.max(1);
    let mut out = Vec::with_capacity(segment_count(pts.len(), closed) * per_seg + 1);
    for seg in 0..segment_count(pts.len(), closed) {
        for k in 0..per_seg {
            out.push(catmull_rom(pts, closed, seg, k as f32 / per_seg as f32));
        }
    }
    if !closed {
        out.push(*pts.last().unwrap());
    }
    out
}

/// A point on a resampled path: position, unit direction of travel, and arc length from the
/// start of the polyline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample<const N: usize> {
    pub pos: [f32; N],
    pub dir: [f32; N],
    pub s: f32,
}

/// Length of a polyline.
pub fn length<const N: usize>(poly: &[[f32; N]]) -> f32 {
    poly.windows(2).map(|w| dist(&w[0], &w[1])).sum()
}

fn dist<const N: usize>(a: &[f32; N], b: &[f32; N]) -> f32 {
    (0..N).map(|c| (a[c] - b[c]).powi(2)).sum::<f32>().sqrt()
}

/// Points spaced `spacing` apart along the polyline's arc length, the first at the start.
/// The last point closer than `spacing` to the end is not added, so every gap is `spacing`.
pub fn resample<const N: usize>(poly: &[[f32; N]], spacing: f32) -> Vec<Sample<N>> {
    if poly.is_empty() {
        return Vec::new();
    }
    let spacing = spacing.max(1e-3);
    let total = length(poly);
    let segs = poly.len().saturating_sub(1);
    if segs == 0 {
        return vec![Sample { pos: poly[0], dir: [0.0; N], s: 0.0 }];
    }
    let lens: Vec<f32> = poly.windows(2).map(|w| dist(&w[0], &w[1])).collect();
    let count = (total / spacing + 1e-4).floor() as usize + 1;
    let mut out = Vec::with_capacity(count);
    let (mut seg, mut seg_start) = (0usize, 0.0f32);
    for k in 0..count {
        let s = (k as f32 * spacing).min(total);
        while seg + 1 < segs && seg_start + lens[seg] < s {
            seg_start += lens[seg];
            seg += 1;
        }
        let len = lens[seg];
        let f = if len > 1e-9 { ((s - seg_start) / len).clamp(0.0, 1.0) } else { 0.0 };
        let (a, b) = (poly[seg], poly[seg + 1]);
        let pos: [f32; N] = std::array::from_fn(|c| a[c] + (b[c] - a[c]) * f);
        let mut dir: [f32; N] = std::array::from_fn(|c| b[c] - a[c]);
        let dl = dist(&dir, &[0.0; N]);
        if dl > 1e-9 {
            dir.iter_mut().for_each(|d| *d /= dl);
        }
        out.push(Sample { pos, dir, s });
    }
    out
}

/// Size factor at arc length `s` of a path `total` long, ramping from `ramp` at each end.
/// Returns 1 away from the ends, falls smoothly to 0.05 at the very ends, and 1 everywhere
/// when `ramp` is 0.
pub fn taper_scale(s: f32, total: f32, ramp: f32) -> f32 {
    if ramp <= 0.0 {
        return 1.0;
    }
    let a = (s / ramp).clamp(0.0, 1.0);
    let b = ((total - s) / ramp).clamp(0.0, 1.0);
    let f = a.min(b);
    let smooth = f * f * (3.0 - 2.0 * f);
    0.05 + 0.95 * smooth
}

/// Splits a sequence of possibly invisible points (`None`, e.g. behind the camera) into runs
/// of consecutive visible ones. Each run is painted as its own piece of the stroke.
pub fn visible_runs<const N: usize>(pts: &[Option<[f32; N]>]) -> Vec<Vec<[f32; N]>> {
    let mut runs: Vec<Vec<[f32; N]>> = Vec::new();
    let mut cur: Vec<[f32; N]> = Vec::new();
    for p in pts {
        match p {
            Some(p) => cur.push(*p),
            None => {
                if cur.len() > 1 {
                    runs.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
            }
        }
    }
    if cur.len() > 1 {
        runs.push(cur);
    }
    runs
}

/// Brush dabs along screen-space runs (pixels). Dabs are `spacing` apart, where spacing is
/// `radius_px * brush.spacing` (the same rule as the free-hand tool), and they get the
/// curve's direction for "follow stroke". `taper` is the fraction of the total path length
/// at each end over which the size ramps down (0 = no taper). Runs are not joined: a gap
/// between runs (e.g. behind the camera) just starts a new run of dabs.
pub fn dabs_for_runs(runs: &[Vec<[f32; 2]>], radius_px: f32, brush: &Brush, taper: f32, rng: &mut Rng) -> Vec<Dab> {
    let spacing = (radius_px * brush.spacing).max(1.0);
    let total: f32 = runs.iter().map(|r| length(r)).sum();
    let ramp = (total * taper.clamp(0.0, 0.5)).max(0.0);
    let mut dabs = Vec::new();
    let mut offset = 0.0;
    for run in runs {
        for sm in resample(run, spacing) {
            let s = offset + sm.s;
            let r = radius_px * taper_scale(s, total, ramp);
            let (dab, _) = brush.make_dab(rng, sm.pos, r, sm.dir, 1.0);
            dabs.push(dab);
        }
        offset += length(run);
    }
    dabs
}
