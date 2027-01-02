//! The edge collapses behind `reduce`, run on every core.
//!
//! The mesh is cut into clusters of neighbouring points. Each cluster collapses on its own, cheapest first, touching only
//! points whose triangles all lie in it, so no two clusters can disagree. The clusters' collapses are then put in one
//! order of cost and the dearest dropped, which spends the budget where it shows least over the whole mesh rather than
//! evenly per cluster. The next round cuts the mesh elsewhere, so the points between two clusters get their turn. Once
//! the mesh is small it is one cluster, and the last collapses are those of a plain global order.
//!
//! Nothing depends on the number of threads: the same mesh and settings give the same result on any machine.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use glam::{DMat3, DVec2, DVec3, Vec3};
use rayon::prelude::*;

use crate::attribute::{Index, INVALID};

/// Points in a cluster: enough to keep few points on the cuts, few enough to stay in a core's own cache.
const CLUSTER: usize = 6144;
/// At most this many points are reduced as one cluster.
const WHOLE: usize = 12288;
/// Points move to their best place once this few are left: in a denser mesh the gain is too small to see and the fitting
/// takes as long as everything else.
const PLACE_BELOW: usize = 100_000;
const GRAIN: usize = 2048;

/// Symmetric 4x4 error quadric, upper triangle.
#[derive(Clone, Copy, Default)]
pub(crate) struct Quadric {
    q: [f64; 10],
}

impl Quadric {
    pub fn add_plane(&mut self, n: DVec3, d: f64, w: f64) {
        let v = [n.x, n.y, n.z, d];
        let mut k = 0;
        for i in 0..4 {
            for j in i..4 {
                self.q[k] += w * v[i] * v[j];
                k += 1;
            }
        }
    }
    fn plus(&self, o: &Quadric) -> Quadric {
        let mut r = *self;
        for k in 0..10 {
            r.q[k] += o.q[k];
        }
        r
    }
    fn eval(&self, p: DVec3) -> f64 {
        let q = &self.q;
        let (x, y, z) = (p.x, p.y, p.z);
        q[0] * x * x + 2.0 * q[1] * x * y + 2.0 * q[2] * x * z + 2.0 * q[3] * x + q[4] * y * y + 2.0 * q[5] * y * z
            + 2.0 * q[6] * y
            + q[7] * z * z
            + 2.0 * q[8] * z
            + q[9]
    }
    /// The point of least error, held near `near` along the directions the planes leave free (on a flat part, a ridge).
    fn best_point(&self, near: DVec3) -> Option<DVec3> {
        let q = &self.q;
        let a = DMat3::from_cols(DVec3::new(q[0], q[1], q[2]), DVec3::new(q[1], q[4], q[5]), DVec3::new(q[2], q[5], q[7]));
        let hold = 1e-3 * (q[0] + q[4] + q[7]);
        if hold <= 0.0 {
            return None;
        }
        let held = a + DMat3::from_diagonal(DVec3::splat(hold));
        let slope = a * near + DVec3::new(q[3], q[6], q[8]);
        let x = near - held.inverse() * slope;
        x.is_finite().then_some(x)
    }
}

/// A triangle by its wedges, and the face it came from.
#[derive(Clone, Copy)]
pub(crate) struct Tri {
    pub w: [Index; 3],
    pub face: Index,
}

/// A point that may not move; others may still collapse into it.
pub(crate) const LOCKED: u8 = 1;
/// A point on a seam, hard edge or border: it slides along it and is never placed off it.
pub(crate) const FEATURE: u8 = 2;
/// A point with triangles outside the cluster: nothing may change around it this round.
const FROZEN: u8 = 4;

/// What the collapses read and never change, by global ids.
#[derive(Default)]
pub(crate) struct Source {
    pub wedge_point: Vec<Index>,
    /// The wedge's uv; empty without uvs.
    pub wedge_uv: Vec<[f32; 2]>,
    pub flags: Vec<u8>,
    /// The source's smooth normal at each point.
    pub smooth: Vec<Vec3>,
    /// The source's face normal by face.
    pub face_normal: Vec<Vec3>,
    pub keep_borders: bool,
    /// Points may move to where they fit the source best, rather than stay where the source had one.
    pub place: bool,
    pub min_area: f64,
}

/// The mesh at one stage of its reduction. Only the points its triangles use hold anything.
pub(crate) struct Surface<'a> {
    pub src: &'a Source,
    pub place: bool,
    pub pos: Vec<DVec3>,
    pub quadric: Vec<Quadric>,
    pub tris: Vec<Tri>,
}

/// A stage kept to go on from.
pub(crate) struct Level {
    points: Vec<(Index, DVec3, Quadric)>,
    tris: Vec<Tri>,
    /// The dearest collapse that led to it.
    cost: f64,
}

/// What to get down to.
#[derive(Clone, Copy)]
pub(crate) enum Target {
    Points(usize),
    Triangles(usize),
}

#[derive(Clone, Copy)]
struct Entry {
    cost: f64,
    from: Index,
    to: Index,
    version: u32,
}

impl PartialEq for Entry {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Entry {}
impl PartialOrd for Entry {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Entry {
    /// Reversed, so the max-heap pops the cheapest first.
    fn cmp(&self, o: &Self) -> Ordering {
        o.cost.total_cmp(&self.cost).then(o.from.cmp(&self.from)).then(o.to.cmp(&self.to)).then(o.version.cmp(&self.version))
    }
}

#[derive(Clone, Copy)]
struct Step {
    from: Index,
    to: Index,
    /// The dearest collapse so far, so a cluster's steps are in order of it.
    cost: f64,
    /// Triangles the collapse took.
    tris: u32,
}

/// A point round another: how many triangles they share, and whether the wedges part across their edge.
#[derive(Clone, Copy)]
struct Near {
    point: Index,
    shared: u32,
    wedge: Index,
    split: bool,
}

/// Working memory of one thread.
struct Scratch {
    stamp: Vec<u32>,
    at: Vec<u32>,
    tick: u32,
    near: Vec<Near>,
    choice: Vec<(f64, Index, DVec3)>,
    map: Vec<(Index, Index)>,
    across: Vec<Index>,
}

impl Scratch {
    fn new(points: usize) -> Self {
        Scratch { stamp: vec![0; points], at: vec![0; points], tick: 0, near: vec![], choice: vec![], map: vec![], across: vec![] }
    }
}

/// One cluster, by local ids. Half-edge collapse over wedges: a point merges into a neighbour, which keeps its
/// attributes, so nothing is interpolated. A point on a seam, hard edge or border may only slide along it, and never past
/// where it ends or branches. Every collapse is checked: the link condition (no pinched or doubled edges), and no
/// triangle may turn over, collapse to a sliver, or turn over in uv.
struct Cluster<'a> {
    s: &'a Surface<'a>,
    /// The global point of each local one.
    points: &'a [Index],
    pos: Vec<DVec3>,
    q: Vec<Quadric>,
    flags: Vec<u8>,
    /// Corner points (local) and wedges (global) of each triangle.
    tp: Vec<[Index; 3]>,
    tw: Vec<[Index; 3]>,
    face: Vec<Index>,
    alive: Vec<bool>,
    /// Each point's triangles: a run of `pool`. A grown list is written again at the end.
    start: Vec<u32>,
    len: Vec<u32>,
    pool: Vec<u32>,
}

impl<'a> Cluster<'a> {
    fn new(s: &'a Surface<'a>, points: &'a [Index], tris: &[u32], local: &[u32], frozen: &[bool]) -> Self {
        let n = points.len();
        let mut c = Cluster {
            s,
            points,
            pos: points.iter().map(|&p| s.pos[p as usize]).collect(),
            q: points.iter().map(|&p| s.quadric[p as usize]).collect(),
            flags: points.iter().map(|&p| s.src.flags[p as usize] | if frozen[p as usize] { FROZEN } else { 0 }).collect(),
            tp: Vec::with_capacity(tris.len()),
            tw: Vec::with_capacity(tris.len()),
            face: Vec::with_capacity(tris.len()),
            alive: vec![true; tris.len()],
            start: vec![0; n],
            len: vec![0; n],
            pool: Vec::with_capacity(tris.len() * 6),
        };
        for &t in tris {
            let t = s.tris[t as usize];
            let p = t.w.map(|w| local[s.src.wedge_point[w as usize] as usize]);
            for x in p {
                c.len[x as usize] += 1;
            }
            c.tp.push(p);
            c.tw.push(t.w);
            c.face.push(t.face);
        }
        let mut at = 0;
        for p in 0..n {
            c.start[p] = at;
            at += c.len[p];
            c.len[p] = 0;
        }
        c.pool.resize(at as usize, 0);
        for (t, p) in c.tp.iter().enumerate() {
            for &x in p {
                let x = x as usize;
                c.pool[(c.start[x] + c.len[x]) as usize] = t as u32;
                c.len[x] += 1;
            }
        }
        c
    }

    fn around(&self, p: Index) -> &[u32] {
        let s = self.start[p as usize] as usize;
        &self.pool[s..s + self.len[p as usize] as usize]
    }

    fn slot(&self, t: u32, p: Index) -> Option<usize> {
        self.tp[t as usize].iter().position(|&x| x == p)
    }

    /// Triangle t's normal, twice its area long, with the points a and b standing at x.
    fn normal_with(&self, t: u32, a: Index, b: Index, x: DVec3) -> DVec3 {
        let [p, q, r] = self.tp[t as usize].map(|i| if i == a || i == b { x } else { self.pos[i as usize] });
        (q - p).cross(r - p)
    }

    fn uv_area(&self, w: [Index; 3]) -> f64 {
        let [a, b, c] = w.map(|i| DVec2::from(self.s.src.wedge_uv[i as usize].map(f64::from)));
        (b - a).perp_dot(c - a)
    }

    fn gather(&self, u: Index, k: &mut Scratch) {
        k.near.clear();
        k.tick += 1;
        for &t in self.around(u) {
            let p = self.tp[t as usize];
            let wedge = self.tw[t as usize][self.slot(t, u).unwrap()];
            for x in p {
                if x == u {
                    continue;
                }
                if k.stamp[x as usize] != k.tick {
                    k.stamp[x as usize] = k.tick;
                    k.at[x as usize] = k.near.len() as u32;
                    k.near.push(Near { point: x, shared: 1, wedge, split: false });
                } else {
                    let n = &mut k.near[k.at[x as usize] as usize];
                    n.shared += 1;
                    n.split |= n.wedge != wedge;
                }
            }
        }
    }

    /// Where the point left by collapsing u into v stands.
    fn target(&self, u: Index, v: Index) -> DVec3 {
        let pv = self.pos[v as usize];
        if !self.s.place || (self.flags[u as usize] | self.flags[v as usize]) & (FEATURE | LOCKED) != 0 {
            return pv;
        }
        let pu = self.pos[u as usize];
        let q = self.q[u as usize].plus(&self.q[v as usize]);
        // The middle of the edge holds the point along a flat part; one thrown far off is a near singular fit.
        match q.best_point((pu + pv) * 0.5) {
            Some(x) if x.distance_squared(pv) < 4.0 * pu.distance_squared(pv) && q.eval(x) <= q.eval(pv) => x,
            _ => pv,
        }
    }

    /// The cheapest collapse of u that breaks nothing.
    fn best(&self, u: Index, k: &mut Scratch) -> Option<(f64, Index)> {
        if self.flags[u as usize] & (LOCKED | FROZEN) != 0 || self.len[u as usize] == 0 {
            return None;
        }
        self.gather(u, k);
        let (mut features, mut borders, mut ends) = (0, 0, [INVALID; 2]);
        for n in &k.near {
            if n.shared != 2 || n.split {
                if features < 2 {
                    ends[features] = n.point;
                }
                features += 1;
                borders += (n.shared == 1) as i32;
            }
        }
        if (features != 0 && features != 2) || (borders != 0 && self.s.src.keep_borders) || borders == 1 {
            return None;
        }
        let pu = self.pos[u as usize];
        // Where a feature line turns sharply the point is a corner of it, and stays.
        if features == 2 {
            let a = pu - self.pos[ends[0] as usize];
            let b = self.pos[ends[1] as usize] - pu;
            if a.dot(b) < std::f64::consts::FRAC_1_SQRT_2 * a.length() * b.length() {
                return None;
            }
        }
        let mut choice = std::mem::take(&mut k.choice);
        choice.clear();
        for n in &k.near {
            let v = n.point;
            if self.flags[v as usize] & FROZEN != 0 || (features == 2 && v != ends[0] && v != ends[1]) {
                continue;
            }
            let x = self.target(u, v);
            let cost = self.q[u as usize].eval(x) + self.q[v as usize].eval(x) + 1e-9 * pu.distance(self.pos[v as usize]);
            choice.push((cost, v, x));
        }
        choice.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let found = choice.iter().find(|&&(_, v, x)| self.legal(u, v, x, k)).map(|&(cost, v, _)| (cost, v));
        k.choice = choice;
        found
    }

    /// The v wedge each u wedge becomes: the one the triangles across edge uv use on the same side.
    fn wedge_map(&self, u: Index, v: Index, map: &mut Vec<(Index, Index)>) -> bool {
        map.clear();
        for &t in self.around(u) {
            let Some(sv) = self.slot(t, v) else { continue };
            let wu = self.tw[t as usize][self.slot(t, u).unwrap()];
            let wv = self.tw[t as usize][sv];
            match map.iter().find(|e| e.0 == wu) {
                None => map.push((wu, wv)),
                Some(e) if e.1 != wv => return false,
                _ => {}
            }
        }
        !map.is_empty() && self.around(u).iter().all(|&t| map.iter().any(|e| e.0 == self.tw[t as usize][self.slot(t, u).unwrap()]))
    }

    fn legal(&self, u: Index, v: Index, x: DVec3, k: &mut Scratch) -> bool {
        if !self.wedge_map(u, v, &mut k.map) {
            return false;
        }
        // Link condition: the only points u and v share are the far corners of the triangles on edge uv.
        k.across.clear();
        k.tick += 1;
        for &t in self.around(v) {
            let p = self.tp[t as usize];
            let on_edge = p.contains(&u);
            for q in p {
                k.stamp[q as usize] = k.tick;
                if on_edge && q != u && q != v {
                    k.across.push(q);
                }
            }
        }
        for &t in self.around(u) {
            for q in self.tp[t as usize] {
                if q != u && q != v && k.stamp[q as usize] == k.tick && !k.across.contains(&q) {
                    return false;
                }
            }
        }
        for &t in self.around(u) {
            if self.slot(t, v).is_some() {
                continue;
            }
            if !self.still_faces(t, u, v, x) {
                return false;
            }
            if !self.s.src.wedge_uv.is_empty() {
                let orig = self.tw[t as usize];
                let mut moved = orig;
                let su = self.slot(t, u).unwrap();
                moved[su] = k.map.iter().find(|e| e.0 == moved[su]).unwrap().1;
                let (before, after) = (self.uv_area(orig), self.uv_area(moved));
                if before != 0.0 && (after == 0.0 || (after > 0.0) != (before > 0.0)) {
                    return false;
                }
            }
        }
        // v's own triangles only change when v moves.
        x == self.pos[v as usize] || self.around(v).iter().all(|&t| self.slot(t, u).is_some() || self.still_faces(t, u, v, x))
    }

    /// Whether triangle t, with u and v at x, keeps some area and faces the way it did.
    fn still_faces(&self, t: u32, u: Index, v: Index, x: DVec3) -> bool {
        let before = self.normal_with(t, INVALID, INVALID, x);
        let after = self.normal_with(t, u, v, x);
        let la = after.length();
        if la <= self.s.src.min_area
            || after.dot(before) <= 0.2 * la * before.length()
            || after.dot(self.s.src.face_normal[self.face[t as usize] as usize].as_dvec3()) <= 0.0
        {
            return false;
        }
        // Against the source's smooth normals too: a triangle that started out backwards (a folded quad) mustn't spread.
        let around: DVec3 = self.tp[t as usize]
            .iter()
            .map(|&i| self.s.src.smooth[self.points[if i == u { v } else { i } as usize] as usize].as_dvec3())
            .sum();
        after.dot(around) >= -0.3 * la * around.length()
    }

    /// Merges u into v; the triangles that went.
    fn collapse(&mut self, u: Index, v: Index, map: &mut Vec<(Index, Index)>) -> u32 {
        self.wedge_map(u, v, map);
        let x = self.target(u, v);
        let list = self.pool.len();
        let mut gone = 0;
        for i in 0..self.len[v as usize] {
            let t = self.pool[(self.start[v as usize] + i) as usize];
            if self.slot(t, u).is_none() {
                self.pool.push(t);
            }
        }
        for i in 0..self.len[u as usize] {
            let t = self.pool[(self.start[u as usize] + i) as usize];
            if self.slot(t, v).is_some() {
                self.alive[t as usize] = false;
                gone += 1;
                for q in self.tp[t as usize] {
                    if q != u && q != v {
                        let (s, n) = (self.start[q as usize] as usize, self.len[q as usize] as usize);
                        if let Some(at) = self.pool[s..s + n].iter().position(|&y| y == t) {
                            self.pool.copy_within(s + at + 1..s + n, s + at);
                            self.len[q as usize] -= 1;
                        }
                    }
                }
            } else {
                let su = self.slot(t, u).unwrap();
                let w = &mut self.tw[t as usize][su];
                *w = map.iter().find(|e| e.0 == *w).unwrap().1;
                self.tp[t as usize][su] = v;
                self.pool.push(t);
            }
        }
        self.start[v as usize] = list as u32;
        self.len[v as usize] = (self.pool.len() - list) as u32;
        self.len[u as usize] = 0;
        self.q[v as usize] = self.q[v as usize].plus(&self.q[u as usize]);
        self.pos[v as usize] = x;
        gone
    }

    /// Collapses, cheapest first, until `budget` (points, or triangles when by_tris) is spent or nothing legal is left.
    fn run(&mut self, budget: usize, by_tris: bool) -> Vec<Step> {
        let n = self.points.len();
        let mut k = Scratch::new(n);
        let mut version = vec![0u32; n];
        // Whether the point's entry in the heap is older than its surroundings. It is worked out again when it comes up:
        // a collapse nearly always makes its neighbours dearer, so most never need it.
        let mut stale = vec![false; n];
        let mut listed = vec![false; n];
        let first: Vec<Option<Entry>> = {
            let c: &Cluster = self;
            (0..n as Index)
                .into_par_iter()
                .with_min_len(GRAIN)
                .map_init(|| Scratch::new(n), |k, u| c.best(u, k).map(|(cost, to)| Entry { cost, from: u, to, version: 0 }))
                .collect()
        };
        for (l, e) in listed.iter_mut().zip(&first) {
            *l = e.is_some();
        }
        let mut heap = BinaryHeap::from(first.into_iter().flatten().collect::<Vec<_>>());
        let mut steps = Vec::new();
        let (mut spent, mut dearest) = (0usize, 0.0f64);
        let mut touched = Vec::new();
        while spent < budget {
            let Some(Entry { cost, from: u, to: v, version: ver }) = heap.pop() else { break };
            let i = u as usize;
            if ver != version[i] || self.len[i] == 0 {
                continue;
            }
            if stale[i] || self.len[v as usize] == 0 || !self.legal(u, v, self.target(u, v), &mut k) {
                stale[i] = false;
                version[i] += 1;
                match self.best(u, &mut k) {
                    Some((cost, to)) => heap.push(Entry { cost, from: u, to, version: version[i] }),
                    None => listed[i] = false,
                }
                continue;
            }
            let gone = self.collapse(u, v, &mut k.map);
            dearest = dearest.max(cost);
            spent += if by_tris { gone as usize } else { 1 };
            steps.push(Step { from: u, to: v, cost: dearest, tris: gone });
            // u's neighbours all became v's, so v's ring is everything whose options changed.
            self.gather(v, &mut k);
            touched.clear();
            touched.extend(k.near.iter().map(|n| n.point));
            for &p in &touched {
                let i = p as usize;
                if listed[i] {
                    stale[i] = true;
                } else if let Some((cost, to)) = self.best(p, &mut k) {
                    version[i] += 1;
                    (listed[i], stale[i]) = (true, false);
                    heap.push(Entry { cost, from: p, to, version: version[i] });
                }
            }
            let i = v as usize;
            version[i] += 1;
            stale[i] = false;
            listed[i] = match self.best(v, &mut k) {
                Some((cost, to)) => {
                    heap.push(Entry { cost, from: v, to, version: version[i] });
                    true
                }
                None => false,
            };
        }
        steps
    }
}

/// Spreads the low 21 bits of x to every third bit.
fn spread(x: u64) -> u64 {
    let mut x = x & 0x1f_ffff;
    x = (x | x << 32) & 0x1f00000000ffff;
    x = (x | x << 16) & 0x1f0000ff0000ff;
    x = (x | x << 8) & 0x100f00f00f00f00f;
    x = (x | x << 4) & 0x10c30c30c30c30c3;
    (x | x << 2) & 0x1249249249249249
}

/// Triangles of each cluster, one after the other, and where each cluster's start.
struct Cut {
    tris: Vec<u32>,
    start: Vec<usize>,
}

impl Surface<'_> {
    fn points_used(&self) -> Vec<Index> {
        let mut used = vec![false; self.pos.len()];
        for t in &self.tris {
            for w in t.w {
                used[self.src.wedge_point[w as usize] as usize] = true;
            }
        }
        (0..used.len() as Index).filter(|&p| used[p as usize]).collect()
    }

    /// Puts points that are near each other next to each other. Each round's grid is shifted, so its cuts fall elsewhere.
    fn in_space_order(&self, points: &mut Vec<Index>, round: u32) {
        let (lo, hi) = points
            .par_iter()
            .with_min_len(GRAIN)
            .map(|&p| (self.pos[p as usize], self.pos[p as usize]))
            .reduce(|| (DVec3::INFINITY, DVec3::NEG_INFINITY), |a, b| (a.0.min(b.0), a.1.max(b.1)));
        let size = (hi - lo).max_element().max(1e-300);
        let shift = DVec3::new(0.618, 0.755, 0.570) * round as f64;
        let scale = (1u64 << 20) as f64 / size;
        let mut keyed: Vec<(u64, Index)> = points
            .par_iter()
            .with_min_len(GRAIN)
            .map(|&p| {
                let at = ((self.pos[p as usize] - lo) * scale + shift.fract() * (1u64 << 20) as f64).max(DVec3::ZERO);
                (spread(at.x as u64) | spread(at.y as u64) << 1 | spread(at.z as u64) << 2, p)
            })
            .collect();
        keyed.par_sort_unstable();
        points.clear();
        points.extend(keyed.iter().map(|k| k.1));
    }

    pub fn level(&self, cost: f64) -> Level {
        let points = self.points_used().into_par_iter().with_min_len(GRAIN).map(|p| (p, self.pos[p as usize], self.quadric[p as usize])).collect();
        Level { points, tris: self.tris.clone(), cost }
    }

    /// The count the target is in.
    fn count(&self, points: usize, target: Target) -> (usize, usize, bool) {
        match target {
            Target::Points(n) => (points, n, false),
            Target::Triangles(n) => (self.tris.len(), n, true),
        }
    }

    /// Collapses edges until the target is met or nothing legal is left; returns the error of the dearest collapse made.
    ///
    /// A mesh far from its target is halved, whatever the target is, and then taken down to it. With `levels`, each
    /// halving is kept there, and a later run with another target goes on from the last one it shares: the result is the
    /// one a run from the start gives.
    pub fn reduce(&mut self, target: Target, mut levels: Option<&mut Vec<Level>>) -> f64 {
        let mut dearest = 0.0f64;
        let halves = |count: usize, goal: usize, points: usize| points > WHOLE && count as f64 * 0.5 >= goal as f64 * 1.25;
        let mut round = 0;
        if let Some(l) = levels.as_deref_mut().filter(|l| !l.is_empty()) {
            let goes_on = |l: &Level| match target {
                Target::Points(n) => halves(l.points.len(), n, l.points.len()),
                Target::Triangles(n) => halves(l.tris.len(), n, l.points.len()),
            };
            while round + 1 < l.len() && goes_on(&l[round]) {
                round += 1;
            }
            let from = &l[round];
            for &(p, x, q) in &from.points {
                self.pos[p as usize] = x;
                self.quadric[p as usize] = q;
            }
            self.tris = from.tris.clone();
            dearest = from.cost;
        } else if let Some(l) = levels.as_deref_mut() {
            l.push(self.level(0.0));
        }
        loop {
            let mut points = self.points_used();
            let (now, goal, by_tris) = self.count(points.len(), target);
            if now <= goal {
                return dearest;
            }
            let excess = now - goal;
            let whole = points.len() <= WHOLE;
            self.place = self.src.place && points.len() <= PLACE_BELOW;
            let halve = halves(now, goal, points.len());
            // Most of what is left each time, so that the points on the cuts don't stand out.
            let (want, by_tris) = if halve {
                (points.len() / 2, false)
            } else if whole || excess * 20 <= now {
                (excess, by_tris)
            } else {
                (excess * 3 / 4, by_tris)
            };
            let size = if whole { points.len() } else { CLUSTER };
            if !whole {
                self.in_space_order(&mut points, round as u32);
            }
            let (made, cost) = self.round(&points, size, want, by_tris);
            dearest = dearest.max(cost);
            if whole && made < want {
                return dearest;
            }
            // What the cuts hold up, or a mesh that is running out of legal collapses, is finished as one.
            if !whole && made * 50 < want {
                let points = self.points_used();
                let (now, goal, by_tris) = self.count(points.len(), target);
                if now > goal {
                    dearest = dearest.max(self.round(&points, points.len(), now - goal, by_tris).1);
                }
                return dearest;
            }
            round += 1;
            if let Some(l) = levels.as_deref_mut().filter(|l| halve && l.len() == round) {
                l.push(self.level(dearest));
            }
        }
    }

    /// One round over clusters of `size` points: how much of `want` was taken, and the cost of the dearest collapse.
    fn round(&mut self, points: &[Index], size: usize, want: usize, by_tris: bool) -> (usize, f64) {
        let clusters = points.len().div_ceil(size);
        let mut local = vec![0u32; self.pos.len()];
        let mut cluster = vec![0u32; self.pos.len()];
        for (i, &p) in points.iter().enumerate() {
            local[p as usize] = (i % size) as u32;
            cluster[p as usize] = (i / size) as u32;
        }
        let mut frozen = vec![false; self.pos.len()];
        let cut = self.cut(&cluster, clusters, &mut frozen);

        let total = if by_tris { self.tris.len() } else { points.len() };
        let s: &Surface = self;
        let make = |i: usize| {
            Cluster::new(s, &points[i * size..((i + 1) * size).min(points.len())], &cut.tris[cut.start[i]..cut.start[i + 1]], &local, &frozen)
        };
        // Each goes past its even share, so that flat parts can give more than detailed ones.
        let mut done: Vec<(Cluster, Vec<Step>)> = (0..clusters)
            .into_par_iter()
            .with_max_len(1)
            .map(|i| {
                let mut c = make(i);
                let mine = if by_tris { c.tp.len() } else { c.points.len() };
                let budget = if clusters == 1 { want } else { (want * mine * 3 / (total * 2) + 1).min(mine * 3 / 4) };
                let steps = c.run(budget, by_tris);
                (c, steps)
            })
            .collect();

        let amount = |st: &Step| if by_tris { st.tris as usize } else { 1 };
        let mut made: usize = done.iter().flat_map(|(_, steps)| steps.iter().map(amount)).sum();
        if clusters > 1 && made > want {
            let mut order: Vec<(f64, u32, u32)> = done
                .iter()
                .enumerate()
                .flat_map(|(c, (_, steps))| steps.iter().enumerate().map(move |(i, st)| (st.cost, c as u32, i as u32)))
                .collect();
            order.par_sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
            let mut keep = vec![0usize; clusters];
            made = 0;
            for (_, c, i) in order {
                if made >= want {
                    break;
                }
                made += amount(&done[c as usize].1[i as usize]);
                keep[c as usize] += 1;
            }
            // A cluster that went too far is made again and takes only the steps it may keep.
            done.par_iter_mut().zip(keep).enumerate().with_max_len(1).for_each(|(i, ((c, steps), keep))| {
                if keep < steps.len() {
                    steps.truncate(keep);
                    *c = make(i);
                    let mut map = Vec::new();
                    for st in steps.iter() {
                        c.collapse(st.from, st.to, &mut map);
                    }
                }
            });
        }

        let dearest = done.iter().filter_map(|(_, steps)| steps.last()).map(|st| st.cost).fold(0.0, f64::max);
        let parts: Vec<(Vec<Tri>, Vec<(Index, DVec3, Quadric)>)> = done
            .into_par_iter()
            .with_max_len(1)
            .map(|(c, steps)| {
                let tris = (0..c.tp.len()).filter(|&t| c.alive[t]).map(|t| Tri { w: c.tw[t], face: c.face[t] }).collect();
                let mut moved: Vec<Index> = steps.iter().map(|st| st.to).filter(|&v| c.len[v as usize] > 0).collect();
                moved.sort_unstable();
                moved.dedup();
                (tris, moved.into_iter().map(|v| (c.points[v as usize], c.pos[v as usize], c.q[v as usize])).collect())
            })
            .collect();
        let mut tris: Vec<Tri> = cut.tris[cut.start[clusters]..].iter().map(|&t| self.tris[t as usize]).collect();
        for (t, moved) in parts {
            tris.extend(t);
            for (p, x, q) in moved {
                self.pos[p as usize] = x;
                self.quadric[p as usize] = q;
            }
        }
        self.tris = tris;
        (made, dearest)
    }

    /// Sorts the triangles into the clusters that hold all their points, those of none last, and freezes the points of
    /// the latter.
    fn cut(&self, cluster: &[u32], clusters: usize, frozen: &mut [bool]) -> Cut {
        let of: Vec<u32> = self
            .tris
            .par_iter()
            .with_min_len(GRAIN)
            .map(|t| {
                let [a, b, c] = t.w.map(|w| cluster[self.src.wedge_point[w as usize] as usize]);
                if a == b && b == c { a } else { clusters as u32 }
            })
            .collect();
        let mut start = vec![0usize; clusters + 2];
        for &c in &of {
            start[c as usize + 1] += 1;
        }
        for c in 0..=clusters {
            start[c + 1] += start[c];
        }
        let mut next = start.clone();
        let mut tris = vec![0u32; of.len()];
        for (t, &c) in of.iter().enumerate() {
            tris[next[c as usize]] = t as u32;
            next[c as usize] += 1;
            if c as usize == clusters {
                for w in self.tris[t].w {
                    frozen[self.src.wedge_point[w as usize] as usize] = true;
                }
            }
        }
        Cut { tris, start }
    }
}
