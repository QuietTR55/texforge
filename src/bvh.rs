//! Bounding volume hierarchy over a mesh's triangles, for fast ray casts.
//!
//! Built once per mesh (binned SAH, flat node array). Traversal gives exactly the result of
//! testing every triangle: the same intersection routine, and ties between equally distant
//! triangles go to the lowest triangle index, like a linear scan would.

use crate::mesh::Vertex;
use glam::Vec3;

const LEAF_SIZE: usize = 4;
const BINS: usize = 16;

/// Padding of node boxes, relative to the mesh size, so rounding in the slab test can never
/// reject a triangle the exact test would accept.
const BOX_PAD: f32 = 1e-5;

#[derive(Clone, Copy, Debug)]
struct Node {
    min: [f32; 3],
    max: [f32; 3],
    /// Leaf: first entry in `Bvh::order`. Inner node: index of the right child (the left one
    /// directly follows its parent).
    first: u32,
    /// Triangles in a leaf; 0 for an inner node.
    count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Bvh {
    nodes: Vec<Node>,
    /// Triangle indices, grouped by leaf.
    order: Vec<u32>,
    tri_count: usize,
}

/// A ray/triangle hit: distance along the ray and the barycentric `u`, `v` of vertices 1, 2.
#[derive(Clone, Copy, Debug)]
pub struct TriHit {
    pub dist: f32,
    pub u: f32,
    pub v: f32,
}

/// Möller–Trumbore, both sides counted, `t > 0`.
#[inline]
pub fn intersect_triangle(origin: Vec3, dir: Vec3, p0: Vec3, p1: Vec3, p2: Vec3) -> Option<TriHit> {
    let e1 = p1 - p0;
    let e2 = p2 - p0;
    let pv = dir.cross(e2);
    let det = e1.dot(pv);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let tv = origin - p0;
    let u = tv.dot(pv) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let qv = tv.cross(e1);
    let v = dir.dot(qv) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let dist = e2.dot(qv) * inv;
    if dist <= 0.0 {
        return None;
    }
    Some(TriHit { dist, u, v })
}

#[derive(Clone, Copy)]
struct Aabb {
    min: Vec3,
    max: Vec3,
}

impl Aabb {
    const EMPTY: Aabb = Aabb { min: Vec3::splat(f32::MAX), max: Vec3::splat(f32::MIN) };
    fn grow(&mut self, p: Vec3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }
    fn merge(&mut self, o: &Aabb) {
        self.min = self.min.min(o.min);
        self.max = self.max.max(o.max);
    }
    fn area(&self) -> f32 {
        let d = (self.max - self.min).max(Vec3::ZERO);
        2.0 * (d.x * d.y + d.y * d.z + d.z * d.x)
    }
}

struct Prim {
    index: u32,
    bounds: Aabb,
    centroid: Vec3,
}

impl Bvh {
    /// Builds the hierarchy for `indices` (three per triangle) into `vertices`.
    pub fn build(vertices: &[Vertex], indices: &[u32]) -> Bvh {
        let tri_count = indices.len() / 3;
        let mut prims: Vec<Prim> = (0..tri_count)
            .map(|t| {
                let mut b = Aabb::EMPTY;
                for k in 0..3 {
                    b.grow(Vec3::from(vertices[indices[t * 3 + k] as usize].pos));
                }
                Prim { index: t as u32, bounds: b, centroid: (b.min + b.max) * 0.5 }
            })
            .collect();
        let mut bvh = Bvh { nodes: Vec::with_capacity(tri_count / 2 + 1), order: Vec::new(), tri_count };
        if tri_count == 0 {
            return bvh;
        }
        let mut total = Aabb::EMPTY;
        for p in &prims {
            total.merge(&p.bounds);
        }
        let pad = (total.max - total.min).max_element().max(1e-6) * BOX_PAD;
        bvh.build_range(&mut prims, 0, pad);
        bvh.order = prims.iter().map(|p| p.index).collect();
        bvh
    }

    /// Number of triangles the hierarchy was built for.
    pub fn triangle_count(&self) -> usize {
        self.tri_count
    }

    /// Adds the node for `prims` (a sub-slice starting at `offset` in the final order) and
    /// returns its index.
    fn build_range(&mut self, prims: &mut [Prim], offset: usize, pad: f32) -> usize {
        let mut bounds = Aabb::EMPTY;
        let mut cb = Aabb::EMPTY;
        for p in prims.iter() {
            bounds.merge(&p.bounds);
            cb.grow(p.centroid);
        }
        let node = self.nodes.len();
        self.nodes.push(Node {
            min: (bounds.min - Vec3::splat(pad)).into(),
            max: (bounds.max + Vec3::splat(pad)).into(),
            first: offset as u32,
            count: prims.len() as u32,
        });
        if prims.len() <= LEAF_SIZE {
            return node;
        }
        let ext = cb.max - cb.min;
        let axis = if ext.x >= ext.y && ext.x >= ext.z {
            0
        } else if ext.y >= ext.z {
            1
        } else {
            2
        };
        let mid = if ext[axis] <= 1e-12 {
            // Every centroid coincides: split by count so leaves stay small.
            prims.len() / 2
        } else {
            match Self::sah_split(prims, axis, cb.min[axis], ext[axis], bounds.area()) {
                Some(m) => m,
                None => {
                    if prims.len() <= 16 {
                        return node; // cheaper to test them all than to descend
                    }
                    Self::median_split(prims, axis)
                }
            }
        };
        let mid = mid.clamp(1, prims.len() - 1);
        let (lo, hi) = prims.split_at_mut(mid);
        self.build_range(lo, offset, pad);
        let right = self.build_range(hi, offset + mid, pad);
        self.nodes[node].first = right as u32;
        self.nodes[node].count = 0;
        node
    }

    /// Binned SAH along `axis`. Partitions `prims` in place and returns the split position,
    /// or None if no split beats a leaf.
    fn sah_split(prims: &mut [Prim], axis: usize, lo: f32, extent: f32, parent_area: f32) -> Option<usize> {
        let mut bins = [(Aabb::EMPTY, 0usize); BINS];
        let scale = BINS as f32 / extent;
        let bin_of = |p: &Prim| (((p.centroid[axis] - lo) * scale) as usize).min(BINS - 1);
        for p in prims.iter() {
            let b = &mut bins[bin_of(p)];
            b.0.merge(&p.bounds);
            b.1 += 1;
        }
        // Sweep from both ends for the cost of every split plane.
        let mut left_cost = [0.0f32; BINS - 1];
        let mut acc = Aabb::EMPTY;
        let mut n = 0;
        for i in 0..BINS - 1 {
            acc.merge(&bins[i].0);
            n += bins[i].1;
            left_cost[i] = if n > 0 { acc.area() * n as f32 } else { 0.0 };
        }
        let mut best = (f32::MAX, 0usize);
        let mut acc = Aabb::EMPTY;
        let mut n = 0;
        for i in (1..BINS).rev() {
            acc.merge(&bins[i].0);
            n += bins[i].1;
            let cost = left_cost[i - 1] + if n > 0 { acc.area() * n as f32 } else { 0.0 };
            if cost < best.0 {
                best = (cost, i);
            }
        }
        let split_bin = best.1;
        // Partition by bin.
        let mut i = 0;
        let mut j = prims.len();
        while i < j {
            if bin_of(&prims[i]) < split_bin {
                i += 1;
            } else {
                j -= 1;
                prims.swap(i, j);
            }
        }
        if i == 0 || i == prims.len() {
            return None;
        }
        // For small sets a leaf wins unless the split pays for the extra traversal step.
        let leaf_cost = parent_area * prims.len() as f32;
        if prims.len() <= 4 * LEAF_SIZE && best.0 + parent_area >= leaf_cost {
            return None;
        }
        Some(i)
    }

    fn median_split(prims: &mut [Prim], axis: usize) -> usize {
        let mid = prims.len() / 2;
        prims.select_nth_unstable_by(mid, |a, b| a.centroid[axis].total_cmp(&b.centroid[axis]));
        mid
    }

    /// Closest hit of the ray `origin + t * dir`, `t > 0`: `(triangle, hit)`.
    pub fn raycast(&self, vertices: &[Vertex], indices: &[u32], origin: Vec3, dir: Vec3) -> Option<(usize, TriHit)> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = Vec3::new(1.0 / dir.x, 1.0 / dir.y, 1.0 / dir.z);
        let mut best: Option<(usize, TriHit)> = None;
        let mut stack = [0u32; 64];
        let mut sp = 0;
        let mut cur = 0usize;
        loop {
            let n = &self.nodes[cur];
            let tmax = best.map_or(f32::INFINITY, |b| b.1.dist);
            if slab(n, origin, inv, tmax).is_some() {
                if n.count > 0 {
                    let (first, count) = (n.first as usize, n.count as usize);
                    for &ti in &self.order[first..first + count] {
                        let ti = ti as usize;
                        let k = |j: usize| Vec3::from(vertices[indices[ti * 3 + j] as usize].pos);
                        if let Some(h) = intersect_triangle(origin, dir, k(0), k(1), k(2)) {
                            let better = match best {
                                None => true,
                                Some((bi, b)) => h.dist < b.dist || (h.dist == b.dist && ti < bi),
                            };
                            if better {
                                best = Some((ti, h));
                            }
                        }
                    }
                } else {
                    // Visit the nearer child first.
                    let (l, r) = (cur + 1, n.first as usize);
                    let dl = slab(&self.nodes[l], origin, inv, tmax).unwrap_or(f32::INFINITY);
                    let dr = slab(&self.nodes[r], origin, inv, tmax).unwrap_or(f32::INFINITY);
                    let (near, far, dfar) = if dl <= dr { (l, r, dr) } else { (r, l, dl) };
                    if dfar.is_finite() && sp < stack.len() {
                        stack[sp] = far as u32;
                        sp += 1;
                    }
                    if dl.min(dr).is_finite() {
                        cur = near;
                        continue;
                    }
                }
            }
            if sp == 0 {
                break;
            }
            sp -= 1;
            cur = stack[sp] as usize;
        }
        best
    }
}

/// Entry distance of the ray into the node's box, if it reaches it before `tmax`.
#[inline]
fn slab(n: &Node, o: Vec3, inv: Vec3, tmax: f32) -> Option<f32> {
    let mut t0 = 0.0f32;
    let mut t1 = tmax;
    for a in 0..3 {
        // f32::min/max drop a NaN (0 * inf for a ray lying in a slab plane), which keeps
        // the slab open: conservative, never a false miss.
        let ta = (n.min[a] - o[a]) * inv[a];
        let tb = (n.max[a] - o[a]) * inv[a];
        t0 = t0.max(ta.min(tb));
        t1 = t1.min(ta.max(tb));
    }
    (t0 <= t1).then_some(t0)
}
