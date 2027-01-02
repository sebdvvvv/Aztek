//! A mesh cut finer and displaced, for the views' displacement preview: every triangle's edges in the same number of
//! parts, each point moved as a render moves it (`displace::Disp::offset`). Points that lie in one place move together,
//! so no crack opens along a UV seam or a hard edge.

use std::collections::HashMap;

use glam::{Vec2, Vec3, Vec4};
use rayon::prelude::*;

use crate::displace::{Disp, ShapeDisp};
use crate::shader::{Network, ShadeCtx};
use crate::texture::TextureCache;

/// The most triangles one mesh is cut into.
pub const MOST_TRIANGLES: usize = 2_000_000;

/// The mesh to cut: one entry per vertex, and the triangles.
pub struct Source<'a> {
    pub positions: &'a [Vec3],
    pub normals: &'a [Vec3],
    pub uvs: &'a [[f32; 2]],
    /// The point each vertex stands for: vertices split at a seam share one.
    pub points: &'a [u32],
    pub tris: &'a [[u32; 3]],
}

/// A cut mesh, before displacement.
pub struct Refined {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<[f32; 2]>,
    tangents: Vec<Vec4>,
    pub tris: Vec<[u32; 3]>,
    /// The triangle of the source each is part of.
    pub from: Vec<u32>,
    /// Which place each vertex is at, shared by those in the same one.
    place: Vec<u32>,
    places: usize,
    /// The new vertices along each edge of the source, from the lower of its two vertices.
    edges: HashMap<(usize, usize), Vec<u32>>,
    /// The parts each edge is in: one more than the cuts asked for, or fewer to stay under `MOST_TRIANGLES`.
    pub parts: usize,
}

/// How many parts `cuts` a side make of each edge, for a mesh of `tris` triangles.
pub fn parts_for(tris: usize, cuts: usize) -> usize {
    let most = ((MOST_TRIANGLES / tris.max(1)) as f64).sqrt() as usize;
    (cuts + 1).min(most.max(1))
}

/// For a smoothed surface: the Catmull-Clark levels, each of which halves every edge, and the cuts left to make in each
/// edge after them, together no coarser than `cuts`. `corners` is how many the mesh's faces
/// have together.
pub fn smooth_plan(corners: usize, cuts: usize) -> (u32, usize) {
    let mut levels = (cuts + 1).ilog2().min(3);
    // The first level makes a quad of each corner, the next ones four of each.
    while levels > 0 && (corners * 2) << (2 * (levels - 1)) > MOST_TRIANGLES {
        levels -= 1;
    }
    (levels, (cuts + 1).div_ceil(1 << levels) - 1)
}

impl Refined {
    pub fn new(src: &Source, cuts: usize) -> Refined {
        let n = parts_for(src.tris.len(), cuts);
        let base_tangents = tangents(src);
        let mut out = Refined {
            positions: src.positions.to_vec(),
            normals: src.normals.to_vec(),
            uvs: src.uvs.to_vec(),
            tangents: base_tangents.clone(),
            tris: Vec::with_capacity(src.tris.len() * n * n),
            from: Vec::with_capacity(src.tris.len() * n * n),
            place: src.points.to_vec(),
            places: src.points.iter().max().map_or(0, |m| *m as usize + 1),
            parts: n,
            edges: HashMap::new(),
        };
        // The first of an edge's new vertices, by its two vertices, and of its new places, by its two points. Both run
        // from the lower of the two.
        let (mut edge_vertices, mut edge_places): (HashMap<(usize, usize), Vec<u32>>, _) = (HashMap::new(), HashMap::new());
        let mut grid = vec![0u32; (n + 1) * (n + 1)];
        for (t, tri) in src.tris.iter().enumerate() {
            let [a, b, c] = tri.map(|v| v as usize);
            let add = |out: &mut Refined, x: usize, y: usize, place: u32| -> u32 {
                let (v, w) = (x as f32 / n as f32, y as f32 / n as f32);
                let u = 1.0 - v - w;
                out.positions.push(src.positions[a] * u + src.positions[b] * v + src.positions[c] * w);
                let nrm = src.normals[a] * u + src.normals[b] * v + src.normals[c] * w;
                out.normals.push(nrm.try_normalize().unwrap_or(src.normals[a]));
                let uv = Vec2::from(src.uvs[a]) * u + Vec2::from(src.uvs[b]) * v + Vec2::from(src.uvs[c]) * w;
                out.uvs.push(uv.to_array());
                let tan = base_tangents[a].truncate() * u + base_tangents[b].truncate() * v + base_tangents[c].truncate() * w;
                out.tangents.push(tan.normalize_or_zero().extend(base_tangents[a].w));
                out.place.push(place);
                out.positions.len() as u32 - 1
            };
            // (x, y) is x parts toward b and y toward c.
            for y in 0..=n {
                for x in 0..=n - y {
                    let corner = match (x, y) {
                        (0, 0) => Some(a),
                        (x, 0) if x == n => Some(b),
                        (0, y) if y == n => Some(c),
                        _ => None,
                    };
                    // On an edge: its two ends, and how many parts from the first.
                    let edge = if y == 0 {
                        Some((a, b, x))
                    } else if x == 0 {
                        Some((a, c, y))
                    } else if x + y == n {
                        Some((b, c, y))
                    } else {
                        None
                    };
                    grid[y * (n + 1) + x] = match (corner, edge) {
                        (Some(v), _) => v as u32,
                        (None, Some((p, q, k))) => {
                            let (lo, hi, k_v) = if p <= q { (p, q, k) } else { (q, p, n - k) };
                            let ids = edge_vertices.entry((lo, hi)).or_insert_with(|| vec![u32::MAX; n - 1]);
                            if ids[k_v - 1] == u32::MAX {
                                let (pp, pq) = (src.points[p], src.points[q]);
                                let (plo, phi, k_p) = if pp <= pq { (pp, pq, k) } else { (pq, pp, n - k) };
                                let first = *edge_places.entry((plo, phi)).or_insert_with(|| {
                                    out.places += n - 1;
                                    (out.places - (n - 1)) as u32
                                });
                                ids[k_v - 1] = add(&mut out, x, y, first + k_p as u32 - 1);
                            }
                            ids[k_v - 1]
                        }
                        (None, None) => {
                            out.places += 1;
                            let place = out.places as u32 - 1;
                            add(&mut out, x, y, place)
                        }
                    };
                }
            }
            let at = |x: usize, y: usize| grid[y * (n + 1) + x];
            for y in 0..n {
                for x in 0..n - y {
                    out.tris.push([at(x, y), at(x + 1, y), at(x, y + 1)]);
                    if x + y + 1 < n {
                        out.tris.push([at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)]);
                    }
                }
            }
            out.from.resize(out.tris.len(), t as u32);
        }
        out.edges = edge_vertices;
        out
    }

    /// The wire of the cut mesh, two vertices a line. `sides`: per triangle of the source, bit k set where its side k is
    /// an edge of a face; lines that run along any other side only split a face in triangles and are left out.
    pub fn wire(&self, sides: &[u8]) -> Vec<u32> {
        let n = self.parts;
        let mut out = Vec::with_capacity(self.tris.len() * 3);
        for (t, cut) in self.tris.chunks_exact(n * n).enumerate() {
            let sides = sides.get(t).copied().unwrap_or(7);
            let mut at = 0;
            for y in 0..n {
                for x in 0..n - y {
                    // Every line is a side of one that stands as the source's does; those between are upside down.
                    let tri = cut[at];
                    at += if x + y + 1 < n { 2 } else { 1 };
                    for k in (0..3).filter(|k| sides & (1 << k) != 0) {
                        out.extend([tri[k], tri[(k + 1) % 3]]);
                    }
                }
            }
        }
        out
    }

    /// The vertices along an edge of the source's triangles, from one end to the other.
    pub fn along(&self, a: u32, b: u32) -> Vec<u32> {
        let mut out = vec![a];
        if let Some(between) = self.edges.get(&(a.min(b) as usize, a.max(b) as usize)) {
            if a <= b {
                out.extend(between);
            } else {
                out.extend(between.iter().rev());
            }
        }
        out.push(b);
        out
    }

    /// The positions and normals displaced. `group`: per triangle of the source, which of `disps` moves it.
    pub fn displaced(&self, group: &[usize], disps: &[Option<Disp>], shape: &ShapeDisp, net: &Network, tex: &TextureCache) -> (Vec<Vec3>, Vec<Vec3>) {
        // Each vertex's displacement: that of the first triangle that uses it, as at render.
        let mut which = vec![usize::MAX; self.positions.len()];
        for (tri, &t) in self.tris.iter().zip(&self.from) {
            let g = group.get(t as usize).copied().unwrap_or(usize::MAX - 1);
            for &v in tri {
                if which[v as usize] == usize::MAX {
                    which[v as usize] = g;
                }
            }
        }
        let by: Vec<Vec3> = (0..self.positions.len())
            .into_par_iter()
            .map(|v| {
                let Some(d) = disps.get(which[v]).copied().flatten() else { return Vec3::ZERO };
                let (p, n) = (self.positions[v], self.normals[v]);
                let ctx = ShadeCtx { p, p_obj: p, n, ng: n, uv: Vec2::from(self.uvs[v]), tangent: self.tangents[v], footprint: 0.0, ..Default::default() };
                let by = d.offset(&ctx, shape, net, tex);
                if by.is_finite() { by } else { Vec3::ZERO }
            })
            .collect();
        let mut moved = vec![(Vec3::ZERO, 0.0f32); self.places];
        for (v, by) in by.iter().enumerate() {
            let m = &mut moved[self.place[v] as usize];
            *m = (m.0 + *by, m.1 + 1.0);
        }
        let at = |v: usize| {
            let (sum, count) = moved[self.place[v] as usize];
            self.positions[v] + sum / count
        };
        let positions: Vec<Vec3> = (0..self.positions.len()).into_par_iter().map(at).collect();
        // Normals of the moved surface, area weighted: joined where the old ones agreed, so a hard edge stays one.
        let (mut own, mut joined) = (vec![Vec3::ZERO; positions.len()], vec![Vec3::ZERO; self.places]);
        for tri in &self.tris {
            let [a, b, c] = tri.map(|v| positions[v as usize]);
            let n = (b - a).cross(c - a);
            for &v in tri {
                own[v as usize] += n;
                joined[self.place[v as usize] as usize] += n;
            }
        }
        let normals = (0..positions.len())
            .into_par_iter()
            .map(|v| {
                let (own, joined) = (own[v].normalize_or_zero(), joined[self.place[v] as usize].normalize_or_zero());
                if joined.dot(self.normals[v]) > 0.7 {
                    joined
                } else if own != Vec3::ZERO {
                    own
                } else {
                    self.normals[v]
                }
            })
            .collect();
        (positions, normals)
    }
}

/// Per vertex, the direction u grows along the surface and, in w, which side v runs to.
fn tangents(src: &Source) -> Vec<Vec4> {
    let mut acc = vec![(Vec3::ZERO, Vec3::ZERO); src.positions.len()];
    for tri in src.tris {
        let [a, b, c] = tri.map(|v| v as usize);
        let (e1, e2) = (src.positions[b] - src.positions[a], src.positions[c] - src.positions[a]);
        let uv = |v: usize| Vec2::from(src.uvs[v]);
        let (d1, d2) = (uv(b) - uv(a), uv(c) - uv(a));
        let sign = (d1.x * d2.y - d1.y * d2.x).signum();
        for v in [a, b, c] {
            acc[v].0 += (e1 * d2.y - e2 * d1.y) * sign;
            acc[v].1 += (e2 * d1.x - e1 * d2.x) * sign;
        }
    }
    acc.iter()
        .zip(src.normals)
        .map(|((t, b), n)| {
            let t = (*t - *n * n.dot(*t)).normalize_or_zero();
            t.extend(if n.cross(t).dot(*b) < 0.0 { -1.0 } else { 1.0 })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shader::Input;
    use glam::Mat3;

    fn lifted(by: f32) -> Vec<Option<Disp>> {
        vec![Some(Disp { height: Input::c(by), vector: None, scale: 1.0, zero: 0.0, autobump: false })]
    }

    const SHAPE: ShapeDisp = ShapeDisp { height: 1.0, zero: 0.0, from_world: Mat3::IDENTITY };

    /// Two triangles of a square, their shared edge split by a UV seam.
    fn square(normals: [Vec3; 2]) -> (Vec<Vec3>, Vec<Vec3>, Vec<[f32; 2]>, Vec<u32>, Vec<[u32; 3]>) {
        let p = [Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y];
        let points = vec![0u32, 1, 2, 0, 2, 3];
        let positions: Vec<Vec3> = points.iter().map(|&i| p[i as usize]).collect();
        let uvs = positions.iter().enumerate().map(|(v, p)| [p.x + if v > 2 { 5.0 } else { 0.0 }, p.y]).collect();
        (positions, (0..6).map(|v| normals[v / 3]).collect(), uvs, points, vec![[0, 1, 2], [3, 4, 5]])
    }

    #[test]
    fn each_edge_is_cut_and_the_area_kept() {
        let (p, n, uv, pt, t) = square([Vec3::Z; 2]);
        for cuts in [0, 1, 2, 12] {
            let r = Refined::new(&Source { positions: &p, normals: &n, uvs: &uv, points: &pt, tris: &t }, cuts);
            let parts = cuts + 1;
            assert_eq!(r.tris.len(), 2 * parts * parts);
            // A triangle's grid of points, and the places the shared edge has in common.
            let each = (parts + 1) * (parts + 2) / 2;
            assert_eq!((r.positions.len(), r.places), (2 * each, 2 * each - (parts + 1)));
            let area: f32 = r.tris.iter().map(|t| (r.positions[t[1] as usize] - r.positions[t[0] as usize]).cross(r.positions[t[2] as usize] - r.positions[t[0] as usize]).z * 0.5).sum();
            assert!((area - 1.0).abs() < 1e-4, "{area}");
            // All three directions, or without the square's diagonal, which is the last side of one triangle and the
            // first of the other.
            assert_eq!(r.wire(&[7, 7]).len(), 2 * 2 * 3 * parts * (parts + 1) / 2);
            let wire = r.wire(&[0b011, 0b110]);
            assert_eq!(wire.len(), 2 * 2 * 2 * parts * (parts + 1) / 2);
            assert!(wire.chunks(2).all(|l| {
                let d = r.positions[l[1] as usize] - r.positions[l[0] as usize];
                d.x.abs() < 1e-5 || d.y.abs() < 1e-5
            }));
            // An edge's vertices run along it, either way.
            let way = r.along(0, 1);
            assert_eq!(way.len(), parts + 1);
            assert!(way.windows(2).all(|w| r.positions[w[1] as usize].x > r.positions[w[0] as usize].x && r.positions[w[1] as usize].y == 0.0));
            assert!(r.along(1, 0).iter().rev().eq(way.iter()));
            // Vertices at one place are in one place.
            let mut at: HashMap<u32, Vec3> = HashMap::new();
            for (v, pl) in r.place.iter().enumerate() {
                assert!(at.entry(*pl).or_insert(r.positions[v]).distance(r.positions[v]) < 1e-5);
            }
        }
    }

    #[test]
    fn a_hard_edge_stays_closed() {
        let (p, n, uv, pt, t) = square([Vec3::Z, Vec3::X]);
        let r = Refined::new(&Source { positions: &p, normals: &n, uvs: &uv, points: &pt, tris: &t }, 3);
        let (moved, _) = r.displaced(&[0, 0], &lifted(0.5), &SHAPE, &Network::default(), &TextureCache::new(0));
        let mut at: HashMap<u32, Vec3> = HashMap::new();
        for (v, pl) in r.place.iter().enumerate() {
            assert!(at.entry(*pl).or_insert(moved[v]).distance(moved[v]) < 1e-5);
        }
        // Away from the edge a point moves by the whole height along its own normal.
        assert!((moved[1] - (p[1] + Vec3::Z * 0.5)).length() < 1e-5, "{:?}", moved[1]);
    }

    #[test]
    fn a_face_without_displacement_stays() {
        let (p, n, uv, pt, t) = square([Vec3::Z; 2]);
        let r = Refined::new(&Source { positions: &p, normals: &n, uvs: &uv, points: &pt, tris: &t }, 1);
        let (moved, _) = r.displaced(&[0, usize::MAX], &lifted(0.5), &SHAPE, &Network::default(), &TextureCache::new(0));
        assert!((moved[1].z - 0.5).abs() < 1e-5 && moved[5].z == 0.0);
    }

    #[test]
    fn a_dense_mesh_is_cut_less() {
        assert_eq!(parts_for(100, 12), 13);
        assert_eq!(parts_for(98, 64), 65);
        assert_eq!(parts_for(500_000, 12), 2);
        assert_eq!(parts_for(5_000_000, 12), 1);
        assert_eq!(smooth_plan(100, 0), (0, 0));
        assert_eq!(smooth_plan(100, 1), (1, 0));
        assert_eq!(smooth_plan(100, 2), (1, 1));
        assert_eq!(smooth_plan(100, 12), (3, 1));
        assert_eq!(smooth_plan(100, 63), (3, 7));
        assert_eq!(smooth_plan(1_000_000, 12), (1, 6));
        assert_eq!(smooth_plan(3_000_000, 12), (0, 12));
    }
}
