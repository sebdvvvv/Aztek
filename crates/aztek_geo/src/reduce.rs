//! Quadric edge-collapse simplification.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use glam::DVec3;
use rayon::prelude::*;

use crate::attribute::{names, AttrType, Index, INVALID};
use crate::collapse::{Level, Quadric, Source, Surface, Target, Tri, FEATURE, LOCKED};
use crate::mesh::Mesh;
use crate::normals::{point_normals, NormalWeight};
use crate::ops::basic::{
    delete_faces, mirror_mesh, quadrangulate_faces, triangulate_faces, MirrorOptions, QuadrangulateOptions,
};
use crate::primitives::mark_uv_seams;
use crate::symmetry::{axis_plane, clear_symmetry_keys};
use crate::triangulate::TriangulateOptions;

const GRAIN: usize = 2048;

/// How hard each kind of line is held in shape: 1 is the usual, 0 leaves it out.
#[derive(Clone, Copy, Debug)]
pub struct FeatureWeights {
    pub border: f64,
    pub uv: f64,
    pub color: f64,
    pub material: f64,
    pub hard: f64,
    pub crease: f64,
}

impl Default for FeatureWeights {
    fn default() -> Self {
        Self { border: 1.0, uv: 1.0, color: 1.0, material: 1.0, hard: 1.0, crease: 1.0 }
    }
}

#[derive(Clone, Debug)]
pub struct ReduceOptions {
    /// Fraction of triangles to keep, 0 to 1.
    pub ratio: f64,
    /// Triangles to keep; positive overrides ratio.
    pub target_triangles: Index,
    /// Points to keep; positive overrides both.
    pub target_points: Index,
    /// Points move to where they fit the source best, which keeps the shape far longer. Only where nothing but the
    /// normals depends on them: with UVs, colours or point values every point stays where the source had it.
    pub move_points: bool,
    /// Open borders stay exactly where they are.
    pub keep_borders: bool,
    /// Hard edges stay intact like UV seams, material borders and colour splits always do: points slide along them
    /// but never off them, and their corners stay. Off lets hard edges collapse for a lower count.
    pub keep_hard_edges: bool,
    pub features: FeatureWeights,
    /// 0 to 1: how much more bent parts count than flat ones, so that they keep more of the points.
    pub sharpness: f64,
    /// -1 off, 0/1/2 to reduce the +x/+y/+z half and mirror it, so the result stays exactly symmetric.
    pub symmetry_axis: i32,
    /// Where the symmetry plane lies along its axis (the object's pivot).
    pub symmetry_offset: f64,
    /// Points this close to the symmetry plane count as on it.
    pub symmetry_tolerance: f64,
    /// Join triangle pairs back into quads where they make good ones.
    pub quads: bool,
}

impl Default for ReduceOptions {
    fn default() -> Self {
        Self {
            ratio: 0.5,
            target_triangles: 0,
            target_points: 0,
            move_points: false,
            keep_borders: true,
            keep_hard_edges: true,
            features: FeatureWeights::default(),
            sharpness: 0.0,
            symmetry_axis: -1,
            symmetry_offset: 0.0,
            symmetry_tolerance: 1e-4,
            quads: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ReduceResult {
    pub mesh: Mesh,
    /// Shape error reached, as a fraction of the mesh's size.
    pub error: f64,
    /// Symmetry was asked for but faces straddle the plane, so the mesh was reduced whole.
    pub symmetry_ignored: bool,
}

fn live_faces(m: &Mesh) -> Vec<Index> {
    (0..m.face_capacity()).filter(|&f| m.face_valid(f)).collect()
}

struct Wedges {
    of_corner: Vec<Index>,
    corner: Vec<Index>,
    point: Vec<Index>,
    /// An id shared by the corners round a point that a run of soft edges joins (one smoothing fan).
    fan: Vec<Index>,
}

/// Set, while a mesh is reduced, on the faces whose edges are all hard.
const FACET: &str = "reduce_facet";

/// Marks the faces with nothing but hard edges round them. Where they meet, the hard edges are how a faceted surface
/// looks (a scan read without normals has no others) and not lines drawn on it: held as lines they would hold every
/// point in place. The ones left are made hard again by `harden_facets`. A fold of over 60 degrees, as on a cube, is a
/// line all the same.
fn mark_facets(m: &mut Mesh) {
    let hard = m.edge_attrs().get::<bool>(names::HARD);
    if hard.is_empty() {
        return;
    }
    let facet: Vec<bool> = (0..m.face_capacity())
        .into_par_iter()
        .with_min_len(GRAIN)
        .map(|f| {
            let (mut all, mut any) = (m.face_valid(f), false);
            if all {
                m.for_each_face_corner(f, |c| {
                    let e = m.corner_edge(c);
                    let inside = m.is_manifold_edge(e);
                    all &= !inside || hard[e as usize];
                    any |= inside;
                });
            }
            all && any
        })
        .collect();
    if facet.contains(&true) {
        m.face_attrs_mut().get_or_add::<bool>(FACET).copy_from_slice(&facet);
    }
}

/// Edges between the faces `mark_facets` marked are hard, and the normals kept on their corners are the faces' own.
fn harden_facets(m: &mut Mesh) {
    let facet = m.face_attrs().get::<bool>(FACET).to_vec();
    if facet.is_empty() {
        return;
    }
    m.face_attrs_mut().remove(FACET);
    let edges: Vec<Index> = (0..m.edge_capacity())
        .filter(|&e| m.edge_valid(e) && m.is_manifold_edge(e))
        .filter(|&e| {
            let c = m.edge_corner(e);
            facet[m.corner_face(c) as usize] && facet[m.corner_face(m.corner_radial(c)) as usize]
        })
        .collect();
    let hard = m.edge_attrs_mut().get_or_add::<bool>(names::HARD);
    for e in edges {
        hard[e as usize] = true;
    }
    if m.corner_attrs().has(names::NORMAL) {
        let set: Vec<(Index, [f32; 3])> = live_faces(m)
            .into_iter()
            .filter(|&f| facet[f as usize])
            .flat_map(|f| {
                let n = m.face_normal(f).as_vec3().to_array();
                m.face_corners(f).into_iter().map(move |c| (c, n))
            })
            .collect();
        let normal = m.corner_attrs_mut().get_or_add::<[f32; 3]>(names::NORMAL);
        for (c, n) in set {
            normal[c as usize] = n;
        }
    }
}

/// Splits each point into one wedge per distinct look: smoothing fan, corner attributes (tangents aside), material.
fn build_wedges(m: &Mesh, use_hard_edges: bool) -> Wedges {
    let hard = if use_hard_edges { m.edge_attrs().get::<bool>(names::HARD) } else { &[] };
    let layers: Vec<_> =
        (0..m.corner_attrs().layer_count()).map(|i| m.corner_attrs().layer(i)).filter(|l| l.name() != names::TANGENT).collect();
    let material = m.face_attrs().get::<i32>(names::MATERIAL);
    let facet = m.face_attrs().get::<bool>(FACET);
    let is_facet = |c: Index| facet.get(m.corner_face(c) as usize).copied().unwrap_or(false);
    let of_corner: Vec<AtomicU32> = (0..m.corner_capacity()).into_par_iter().with_min_len(GRAIN).map(|_| AtomicU32::new(INVALID)).collect();
    const BLOCK: usize = 1 << 13;
    let blocks = (m.point_capacity() as usize).div_ceil(BLOCK);
    // Each block numbers its own wedges from 0; the blocks before it are added after.
    let parts: Vec<Wedges> = (0..blocks)
        .into_par_iter()
        .map(|b| {
            let mut w = Wedges { of_corner: vec![], corner: vec![], point: vec![], fan: vec![] };
            let (mut corners, mut fan): (Vec<Index>, Vec<usize>) = (Vec::new(), Vec::new());
            for p in (b * BLOCK) as Index..(((b + 1) * BLOCK) as Index).min(m.point_capacity()) {
                if !m.point_valid(p) {
                    continue;
                }
                corners.clear();
                m.for_each_point_corner(p, |c| corners.push(c));
                fan.clear();
                fan.extend(0..corners.len());
                for i in 0..corners.len() {
                    // The edge that leaves p in this face; every soft edge at p leaves it in one of its two faces, or
                    // both when they wind against each other.
                    for (e, other) in [(m.corner_edge(corners[i]), m.corner_radial(corners[i])), {
                        let back = m.corner_prev(corners[i]);
                        (m.corner_edge(back), m.corner_radial(back))
                    }] {
                        let line = hard.get(e as usize).copied().unwrap_or(false)
                            && !(is_facet(corners[i]) && is_facet(other) && {
                                let (a, b) = (tri_normal(m, m.corner_face(corners[i])), tri_normal(m, m.corner_face(other)));
                                a.dot(b) >= 0.5 * a.length() * b.length()
                            });
                        if !m.is_manifold_edge(e) || line {
                            continue;
                        }
                        let at_p = if m.corner_point(other) == p { other } else { m.corner_next(other) };
                        if let Some(j) = corners.iter().position(|&c| c == at_p) {
                            let (x, y) = (fan[i].min(fan[j]), fan[i].max(fan[j]));
                            if x != y {
                                fan.iter_mut().filter(|f| **f == y).for_each(|f| *f = x);
                            }
                        }
                    }
                }
                let first = w.corner.len();
                for (i, &c) in corners.iter().enumerate() {
                    let id = corners[fan[i]];
                    let found = (first..w.corner.len()).find(|&k| {
                        let o = w.corner[k];
                        w.fan[k] == id
                            && (material.is_empty() || material[m.corner_face(o) as usize] == material[m.corner_face(c) as usize])
                            && layers.iter().all(|l| {
                                l.raw(o as usize) == l.raw(c as usize) || (l.name() == names::NORMAL && is_facet(o) && is_facet(c))
                            })
                    });
                    let k = found.unwrap_or_else(|| {
                        w.corner.push(c);
                        w.point.push(p);
                        w.fan.push(id);
                        w.corner.len() - 1
                    });
                    of_corner[c as usize].store(k as u32, Relaxed);
                }
            }
            w
        })
        .collect();
    let mut first = Vec::with_capacity(blocks);
    let mut w = Wedges { of_corner: vec![], corner: vec![], point: vec![], fan: vec![] };
    for part in parts {
        first.push(w.corner.len() as Index);
        w.corner.extend(part.corner);
        w.point.extend(part.point);
        w.fan.extend(part.fan);
    }
    w.of_corner = of_corner
        .into_par_iter()
        .with_min_len(GRAIN)
        .enumerate()
        .map(|(c, k)| match k.into_inner() {
            INVALID => INVALID,
            k => k + first[m.corner_point(c as Index) as usize / BLOCK],
        })
        .collect();
    w
}

/// The mesh, all triangles, ready to collapse: what the collapses read, and each point's error quadric from the faces and
/// feature edges round it.
fn prepare(m: &Mesh, w: &Wedges, locked: &(dyn Fn(Index) -> bool + Sync), opts: &ReduceOptions) -> (Source, Vec<Quadric>, Vec<Tri>) {
    let areas: Vec<DVec3> = (0..m.face_capacity()).into_par_iter().with_min_len(GRAIN).map(|f| tri_normal(m, f)).collect();
    let hard = m.edge_attrs().get::<bool>(names::HARD);
    let crease = m.edge_attrs().get::<f32>(names::CREASE);
    let material = m.face_attrs().get::<i32>(names::MATERIAL);
    let on = &opts.features;
    let layers: Vec<(&crate::attribute::Attribute, f64)> = m
        .corner_attrs()
        .layers()
        .iter()
        .filter(|l| l.name() != names::TANGENT)
        .map(|l| (l, if l.ty() == AttrType::Float2 { on.uv } else if l.name() == names::NORMAL { on.hard } else { on.color }))
        .collect();
    // Whether an edge is a line to keep (a border, non-manifold, or the two faces disagree on a wedge at either end),
    // and how hard it is held.
    let feature = |e: Index| -> (bool, f64) {
        let creased = if crease.get(e as usize).is_some_and(|&c| c > 0.0) { on.crease } else { 0.0 };
        if !m.is_manifold_edge(e) {
            return (m.edge_corner(e) != INVALID, on.border.max(creased));
        }
        let c = m.edge_corner(e);
        let o = m.corner_radial(c);
        let (cn, next_o) = (m.corner_next(c), m.corner_next(o));
        let (at, next) = if m.corner_point(o) == m.corner_point(c) { (o, next_o) } else { (next_o, o) };
        let of = |c: Index| w.of_corner[c as usize];
        if of(c) == of(at) && of(cn) == of(next) {
            return (creased > 0.0, creased);
        }
        let mut weight = creased;
        if opts.keep_hard_edges && hard.get(e as usize).copied().unwrap_or(false) {
            weight = weight.max(on.hard);
        }
        if !material.is_empty() && material[m.corner_face(c) as usize] != material[m.corner_face(o) as usize] {
            weight = weight.max(on.material);
        }
        for &(l, v) in &layers {
            if v > weight && (l.raw(c as usize) != l.raw(at as usize) || l.raw(cn as usize) != l.raw(next as usize)) {
                weight = v;
            }
        }
        (true, weight)
    };
    let per_point: Vec<(Quadric, u8)> = (0..m.point_capacity())
        .into_par_iter()
        .with_min_len(GRAIN)
        .map(|p| {
            let (mut q, mut flags) = (Quadric::default(), 0);
            if !m.point_valid(p) {
                return (q, flags);
            }
            let at = m.position(p);
            let mut bent = 1.0;
            if opts.sharpness > 0.0 {
                let (mut sum, mut total) = (DVec3::ZERO, 0.0);
                m.for_each_point_corner(p, |c| {
                    let n = areas[m.corner_face(c) as usize];
                    sum += n;
                    total += n.length();
                });
                if total > 0.0 {
                    bent += 50.0 * opts.sharpness * (1.0 - sum.length() / total);
                }
            }
            m.for_each_point_corner(p, |c| {
                let n = areas[m.corner_face(c) as usize];
                let len = n.length();
                if len > 0.0 {
                    q.add_plane(n / len, -(n / len).dot(at), 0.5 * len * bent);
                }
            });
            // Planes standing on the feature edges keep seams, borders and hard lines straight as points slide along
            // them.
            m.for_each_point_edge(p, |e| {
                let (line, weight) = feature(e);
                if !line {
                    return;
                }
                flags |= FEATURE;
                if weight <= 0.0 {
                    return;
                }
                let along = m.position(m.edge_point(e, 1)) - m.position(m.edge_point(e, 0));
                let n = along.cross(areas[m.corner_face(m.edge_corner(e)) as usize].normalize_or_zero());
                let len = n.length();
                if len > 0.0 {
                    q.add_plane(n / len, -(n / len).dot(at), 10.0 * weight * along.length_squared());
                }
            });
            if locked(p) {
                flags |= LOCKED;
            }
            (q, flags)
        })
        .collect();
    // Normals, which a moved point still has use for, are the one thing on a corner that doesn't hold it in place.
    let tied = |n: &str| !matches!(n, names::NORMAL | names::TANGENT);
    let free = m.point_attrs().layer_count() == 0 && !m.corner_attrs().layers().iter().any(|l| tied(l.name()));
    let corner_uv = m.corner_attrs().get::<[f32; 2]>(&names::uv(0));
    let size = m.bounds().size().length();
    let source = Source {
        wedge_point: w.point.clone(),
        wedge_uv: if corner_uv.is_empty() { vec![] } else { w.corner.iter().map(|&c| corner_uv[c as usize]).collect() },
        flags: per_point.par_iter().with_min_len(GRAIN).map(|x| x.1).collect(),
        smooth: point_normals(m, NormalWeight::AreaAngle),
        face_normal: areas.par_iter().with_min_len(GRAIN).map(|n| n.normalize_or_zero().as_vec3()).collect(),
        keep_borders: opts.keep_borders,
        place: opts.move_points && free,
        min_area: 1e-12 * size * size,
    };
    let tris = live_faces(m)
        .par_iter()
        .with_min_len(GRAIN)
        .map(|&f| {
            let c = m.face_corner(f);
            let n = m.corner_next(c);
            Tri { w: [c, n, m.corner_next(n)].map(|c| w.of_corner[c as usize]), face: f }
        })
        .collect();
    (source, per_point.par_iter().with_min_len(GRAIN).map(|x| x.0).collect(), tris)
}

fn tri_normal(m: &Mesh, f: Index) -> DVec3 {
    if !m.face_valid(f) {
        return DVec3::ZERO;
    }
    let c = m.face_corner(f);
    let n = m.corner_next(c);
    let [a, b, d] = [c, n, m.corner_next(n)].map(|c| m.position(m.corner_point(c)));
    (b - a).cross(d - a)
}

fn minmax(a: Index, b: Index) -> (Index, Index) {
    if b < a {
        (b, a)
    } else {
        (a, b)
    }
}

/// Seam flags as point pairs, which survive the faces being rebuilt.
fn seam_pairs(m: &Mesh) -> BTreeSet<(Index, Index)> {
    let seam = m.edge_attrs().get::<bool>(names::SEAM);
    (0..seam.len() as Index)
        .filter(|&e| m.edge_valid(e) && seam[e as usize])
        .map(|e| minmax(m.edge_point(e, 0), m.edge_point(e, 1)))
        .collect()
}

/// Marks edges where the two faces' corners differ: hard where the smoothing fans part, seam where the uvs do.
fn mark_splits(m: &mut Mesh, fan_of_corner: &[Index], hard_from_fans: bool, had_seams: bool) {
    let n = m.edge_capacity() as usize;
    let mut hard_out: Vec<Option<bool>> = vec![None; n];
    let mut seam_out: Vec<bool> = vec![false; n];
    {
        let uvs: Vec<&[[f32; 2]]> = (0..8)
            .map(|i| m.corner_attrs().get::<[f32; 2]>(&names::uv(i)))
            .filter(|uv| !uv.is_empty())
            .collect();
        let old_seam = m.edge_attrs().get::<bool>(names::SEAM);
        for e in 0..m.edge_capacity() {
            if had_seams && (e as usize) < old_seam.len() {
                seam_out[e as usize] = old_seam[e as usize];
            }
            if !m.edge_valid(e) || !m.is_manifold_edge(e) {
                continue;
            }
            let c = m.edge_corner(e);
            let o = m.corner_radial(c);
            let cn = m.corner_next(c);
            let o_at_c = if m.corner_point(o) == m.corner_point(c) { o } else { m.corner_next(o) };
            let o_at_n = if o_at_c == o { m.corner_next(o) } else { o };
            if hard_from_fans {
                hard_out[e as usize] = Some(
                    fan_of_corner[c as usize] != fan_of_corner[o_at_c as usize]
                        && fan_of_corner[cn as usize] != fan_of_corner[o_at_n as usize],
                );
            }
            if had_seams {
                for uv in &uvs {
                    let s = &mut seam_out[e as usize];
                    *s = *s || uv[c as usize] != uv[o_at_c as usize] || uv[cn as usize] != uv[o_at_n as usize];
                }
            }
        }
    }
    if hard_from_fans {
        let hard = m.edge_attrs_mut().get_or_add::<bool>(names::HARD);
        for (e, h) in hard_out.iter().enumerate() {
            if let Some(h) = h {
                hard[e] = *h;
            }
        }
    }
    if had_seams {
        let seam = m.edge_attrs_mut().get_or_add::<bool>(names::SEAM);
        seam.copy_from_slice(&seam_out[..seam.len()]);
    }
}

/// The axis (0, 1, 2) across whose plane through the origin every point has its mirror image within tol, if there is one.
pub fn mirrored_axis(m: &Mesh, tol: f64) -> Option<i32> {
    let tol = tol.max(1e-9);
    let cell = |p: DVec3| (p / tol).round().as_i64vec3();
    let live: Vec<DVec3> = (0..m.point_capacity()).filter(|&p| m.point_valid(p)).map(|p| m.position(p)).collect();
    if live.is_empty() {
        return None;
    }
    let mut cells: std::collections::HashMap<glam::I64Vec3, Vec<DVec3>> = Default::default();
    for &p in &live {
        cells.entry(cell(p)).or_default().push(p);
    }
    (0..3).find(|&axis| {
        splits_cleanly(m, axis, tol)
            && live.par_iter().with_min_len(GRAIN).all(|&p| {
                let mut q = p;
                q[axis] = -q[axis];
                let c = cell(q);
                (0..27).any(|i| {
                    let d = glam::I64Vec3::new(i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1);
                    cells.get(&(c + d)).is_some_and(|l| l.iter().any(|o| o.distance_squared(q) <= tol * tol))
                })
            })
    }).map(|a| a as i32)
}

/// True when no face has points strictly on both sides of the plane.
fn splits_cleanly(m: &Mesh, axis: usize, tol: f64) -> bool {
    for f in 0..m.face_capacity() {
        if !m.face_valid(f) {
            continue;
        }
        let (mut neg, mut pos) = (false, false);
        m.for_each_face_corner(f, |c| {
            let x = m.position(m.corner_point(c))[axis];
            neg |= x < -tol;
            pos |= x > tol;
        });
        if neg && pos {
            return false;
        }
    }
    true
}

fn join_quads(m: &mut Mesh) {
    // Quads never join across a uv split, so the seam flags must cover every one while they run.
    let seam_layer = m.edge_attrs().has(names::SEAM);
    let user_seams = seam_pairs(m);
    for i in 0..8 {
        if m.corner_attrs().has(&names::uv(i)) {
            mark_uv_seams(m, &names::uv(i));
        }
    }
    let qo = QuadrangulateOptions { max_face_angle: 30.0, ..Default::default() };
    let faces = live_faces(m);
    quadrangulate_faces(m, &faces, &qo);
    if !seam_layer {
        m.edge_attrs_mut().remove(names::SEAM);
    } else {
        let flags: Vec<bool> = (0..m.edge_capacity())
            .map(|e| m.edge_valid(e) && user_seams.contains(&minmax(m.edge_point(e, 0), m.edge_point(e, 1))))
            .collect();
        let seam = m.edge_attrs_mut().get_or_add::<bool>(names::SEAM);
        for (e, f) in flags.into_iter().enumerate() {
            seam[e] = f;
        }
    }
    m.compact(None);
}

/// The reduced mesh, with what the source had on each point, edge, face and corner that is left; and the smoothing fan
/// of each corner.
fn rebuild(src: &Mesh, w: &Wedges, s: &Surface) -> (Mesh, Vec<Index>) {
    let mut new_id = vec![INVALID; src.point_capacity() as usize];
    for t in &s.tris {
        for x in t.w {
            new_id[w.point[x as usize] as usize] = 0;
        }
    }
    let points: Vec<Index> = (0..src.point_capacity()).filter(|&p| new_id[p as usize] == 0).collect();
    for (n, &p) in points.iter().enumerate() {
        new_id[p as usize] = n as Index;
    }
    let at: Vec<DVec3> = points.iter().map(|&p| s.pos[p as usize]).collect();
    let wedges: Vec<Index> = s.tris.iter().flat_map(|t| t.w).collect();
    let corners: Vec<Index> = wedges.iter().map(|&x| w.corner[x as usize]).collect();
    let ids: Vec<Index> = wedges.iter().map(|&x| new_id[w.point[x as usize] as usize]).collect();
    let faces: Vec<Index> = s.tris.iter().map(|t| t.face).collect();
    let m = src.rebuilt(&at, &vec![3; faces.len()], &ids, &points, &faces, &corners);
    (m, wedges.iter().map(|&x| w.fan[x as usize]).collect())
}

/// A mesh made ready to be reduced, to any target.
pub struct Reducer {
    opts: ReduceOptions,
    /// The source, or its half when symmetric, in triangles.
    mesh: Mesh,
    /// The source's vertices and triangles, before any halving.
    points: Index,
    triangles: Index,
    symmetric: bool,
    symmetry_ignored: bool,
    shift: f64,
    wedges: Wedges,
    source: Source,
    quadrics: Vec<Quadric>,
    tris: Vec<Tri>,
    levels: Option<Vec<Level>>,
}

impl Reducer {
    /// `keep` holds on to the mesh halved and halved again, so that another target of the same mesh takes a fraction of
    /// the time. The targets in opts are not read.
    pub fn new(mesh: &Mesh, opts: &ReduceOptions, keep: bool) -> Self {
        let mut m = mesh.clone();
        if m.has_deleted() {
            m.compact(None);
        }
        mark_facets(&mut m);
        let points = m.num_points();
        let triangles = (0..m.face_capacity()).filter(|&f| m.face_valid(f)).map(|f| m.face_size(f) - 2).sum();
        let tol = opts.symmetry_tolerance.max(0.0);
        let mut symmetric = (0..3).contains(&opts.symmetry_axis);
        let axis = opts.symmetry_axis.clamp(0, 2) as usize;
        // The halves are found and mirrored about the origin, so the plane is moved there for the run.
        let shift = if symmetric { opts.symmetry_offset } else { 0.0 };
        shift_by(&mut m, axis, -shift);
        let symmetry_ignored = symmetric && !splits_cleanly(&m, axis, tol);
        if symmetry_ignored {
            symmetric = false;
        }
        if symmetric {
            let negative: Vec<Index> = (0..m.face_capacity())
                .filter(|&f| {
                    let mut neg = false;
                    m.for_each_face_corner(f, |c| neg |= m.position(m.corner_point(c))[axis] < -tol);
                    neg
                })
                .collect();
            delete_faces(&mut m, &negative, None);
            m.compact(None);
        }
        let faces = live_faces(&m);
        if faces.iter().any(|&f| m.face_size(f) != 3) {
            triangulate_faces(&mut m, &faces, &TriangulateOptions::default());
            m.compact(None);
        }
        let wedges = build_wedges(&m, opts.keep_hard_edges);
        let (source, quadrics, tris) = prepare(&m, &wedges, &|p| symmetric && m.position(p)[axis].abs() <= tol, opts);
        Reducer {
            opts: opts.clone(),
            mesh: m,
            points,
            triangles,
            symmetric,
            symmetry_ignored,
            shift,
            wedges,
            source,
            quadrics,
            tris,
            levels: keep.then(Vec::new),
        }
    }

    pub fn to_points(&mut self, n: Index) -> ReduceResult {
        // Half the mesh gets down to its share.
        let share = self.mesh.num_points() as f64 / self.points.max(1) as f64;
        self.run(Target::Points((n as f64 * share).round().max(1.0) as usize))
    }

    pub fn to_triangles(&mut self, n: f64) -> ReduceResult {
        self.run(Target::Triangles((n * if self.symmetric { 0.5 } else { 1.0 }).round().max(1.0) as usize))
    }

    fn run(&mut self, target: Target) -> ReduceResult {
        // What a run starts from: the first level holds it from the second run on.
        let started = self.levels.as_ref().is_some_and(|l| !l.is_empty());
        let keep = self.levels.is_some();
        let n = self.mesh.point_capacity() as usize;
        let mut s = Surface {
            src: &self.source,
            place: false,
            pos: if started { vec![DVec3::ZERO; n] } else { self.mesh.positions().to_vec() },
            quadric: if started { vec![Quadric::default(); n] } else if keep { std::mem::take(&mut self.quadrics) } else { self.quadrics.clone() },
            tris: if started { vec![] } else if keep { std::mem::take(&mut self.tris) } else { self.tris.clone() },
        };
        let cost = s.reduce(target, self.levels.as_mut());
        // The triangles in the source's order, whichever cluster each came from.
        s.tris.par_sort_unstable_by_key(|t| t.face);
        let had_seams = self.mesh.edge_attrs().has(names::SEAM);
        let (mut m, fan_of_corner) = rebuild(&self.mesh, &self.wedges, &s);
        mark_splits(&mut m, &fan_of_corner, self.opts.keep_hard_edges, had_seams);
        if self.opts.quads {
            join_quads(&mut m);
        }
        if self.symmetric {
            let mo = MirrorOptions {
                plane: axis_plane(self.opts.symmetry_axis, 0.0),
                weld: true,
                tolerance: self.opts.symmetry_tolerance.max(1e-9),
                ..Default::default()
            };
            let first_new = m.point_capacity();
            mirror_mesh(&mut m, &mo);
            clear_symmetry_keys(&mut m, first_new);
            m.compact(None);
        }
        harden_facets(&mut m);
        shift_by(&mut m, self.opts.symmetry_axis.clamp(0, 2) as usize, self.shift);
        let size = self.mesh.bounds().size().length().max(1e-300);
        ReduceResult { mesh: m, error: cost.max(0.0).sqrt() / size, symmetry_ignored: self.symmetry_ignored }
    }
}

fn shift_by(m: &mut Mesh, axis: usize, d: f64) {
    if d != 0.0 {
        for p in m.positions_mut() {
            p[axis] += d;
        }
    }
}

/// Quadric edge-collapse simplification. Surviving points keep all their attributes, and stay where they were unless
/// move_points is set, and every corner keeps its own UVs, normals and colours, so textures don't swim. No collapse may pinch an edge, turn a
/// triangle over (in space or in UV) or leave a sliver. The result is triangles unless quads is set; a mesh that runs
/// out of legal collapses stops above the target.
pub fn reduce_mesh(mesh: &Mesh, opts: &ReduceOptions) -> ReduceResult {
    let mut r = Reducer::new(mesh, opts, false);
    if opts.target_points > 0 {
        r.to_points(opts.target_points)
    } else if opts.target_triangles > 0 {
        r.to_triangles(opts.target_triangles as f64)
    } else {
        r.to_triangles(r.triangles as f64 * opts.ratio.clamp(0.0, 1.0))
    }
}
