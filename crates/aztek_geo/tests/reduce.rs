//! Tests: reduce.

mod corpus;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use aztek_geo::normals::{corner_normals, CornerNormalOptions};
use aztek_geo::primitives::{make_sphere, SphereOptions};
use aztek_geo::reduce::{mirrored_axis, reduce_mesh, FeatureWeights, ReduceOptions, Reducer};
use aztek_geo::triangulate::TriangulateOptions;
use aztek_geo::ops::triangulate_faces;
use aztek_geo::{Index, Mesh};
use corpus::*;

fn key(p: glam::DVec3) -> [u64; 3] {
    [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]
}

/// Corners whose uv isn't one the source had at that point: interpolated or swapped uvs make textures swim.
fn foreign_uvs(src: &Mesh, out: &Mesh) -> Index {
    let a = src.corner_attrs().get::<[f32; 2]>("uv0");
    let b = out.corner_attrs().get::<[f32; 2]>("uv0");
    if a.is_empty() {
        return 0;
    }
    if b.is_empty() {
        return 1;
    }
    let mut at: BTreeMap<[u64; 3], Vec<[f32; 2]>> = BTreeMap::new();
    for f in all_faces(src) {
        src.for_each_face_corner(f, |c| at.entry(key(src.position(src.corner_point(c)))).or_default().push(a[c as usize]));
    }
    let mut bad = 0;
    for f in all_faces(out) {
        out.for_each_face_corner(f, |c| {
            let list = at.get(&key(out.position(out.corner_point(c))));
            bad += !list.is_some_and(|l| l.contains(&b[c as usize])) as Index;
        });
    }
    bad
}

/// Faces whose uv triangle winds against the majority, i.e. mirrored or folded in uv space.
fn uv_flips(m: &Mesh) -> Index {
    let uv = m.corner_attrs().get::<[f32; 2]>("uv0");
    if uv.is_empty() {
        return 0;
    }
    let (mut pos, mut neg) = (0, 0);
    let g = |c: Index| glam::DVec2::new(uv[c as usize][0] as f64, uv[c as usize][1] as f64);
    for f in all_faces(m) {
        let mut area = 0.0;
        let c0 = m.face_corner(f);
        let mut c = m.corner_next(c0);
        while m.corner_next(c) != c0 {
            let (p, q, r) = (g(c0), g(c), g(m.corner_next(c)));
            area += (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
            c = m.corner_next(c);
        }
        pos += (area > 1e-12) as Index;
        neg += (area < -1e-12) as Index;
    }
    pos.min(neg)
}

fn border_points(m: &Mesh) -> BTreeSet<[u64; 3]> {
    (0..m.point_capacity()).filter(|&p| m.point_valid(p) && m.is_boundary_point(p)).map(|p| key(m.position(p))).collect()
}

#[test]
fn corpus_reduce() {
    let mut failures = Vec::new();
    for c in all() {
        for (quads, ratio) in [(false, 0.5), (true, 0.5), (false, 0.15)] {
            let r = reduce_mesh(&c.mesh, &ReduceOptions { ratio, quads, ..Default::default() });
            let m = &r.mesh;
            let mut p = introduced(&c.mesh, m);
            let before = triangle_count(&c.mesh);
            let after = triangle_count(m);
            if after > before {
                p.push(format!("more triangles {before} -> {after}"));
            }
            if !quads
                && boundary_edges(&c.mesh) == 0
                && before >= 200
                && (after as f64 - ratio * before as f64).abs() > 0.05 * before as f64
            {
                p.push(format!("missed target: {before} -> {after}"));
            }
            // A thin wall cut down to a handful of triangles crosses itself, which reads as flipped.
            let f = if after >= 100 { flipped_faces(m, &c.mesh, -0.2) } else { 0 };
            if f > 0 {
                p.push(format!("{f} flipped faces"));
            }
            // Halving a coarse mesh has to cut corners; a dense one must keep its shape.
            let h = hausdorff(&c.mesh, m);
            if h > if before >= 500 { if ratio < 0.5 { 0.04 } else { 0.015 } } else { 0.3 } {
                p.push(format!("hausdorff {h}"));
            }
            if border_points(m) != border_points(&c.mesh) {
                p.push("border points changed".into());
            }
            if (boundary_length(m) - boundary_length(&c.mesh)).abs() > 1e-9 * (1.0 + boundary_length(&c.mesh)) {
                p.push("border length changed".into());
            }
            let u = foreign_uvs(&c.mesh, m);
            if u > 0 {
                p.push(format!("{u} corners with uvs the source didn't have"));
            }
            let mut triangulated = c.mesh.clone();
            let faces = all_faces(&triangulated);
            triangulate_faces(&mut triangulated, &faces, &TriangulateOptions::default());
            if !quads && uv_flips(m) > uv_flips(&triangulated) {
                p.push(format!("uv flips {} -> {}", uv_flips(&triangulated), uv_flips(m)));
            }
            if !p.is_empty() {
                failures.push(format!("{} quads={quads} ratio={ratio}: {}", c.name, join(&p)));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn reduce_hits_counts_keeps_hard_edges_and_symmetry() {
    let mut sphere = make_sphere(&SphereOptions { radius: 50.0, subdiv_axis: 64, subdiv_height: 64, ..Default::default() });
    sphere.compact(None);
    for target in [2000, 500, 100] {
        let got = triangle_count(&reduce_mesh(&sphere, &ReduceOptions { target_triangles: target, ..Default::default() }).mesh);
        assert!((got as f64 - target as f64).abs() <= 0.05 * target as f64 + 2.0, "{target} -> {got}");
    }

    // Faces of a hard-edged cube stay flat-shaded: every corner normal matches its face.
    let cube = hard_cube();
    let reduced = reduce_mesh(&cube, &ReduceOptions { ratio: 0.3, ..Default::default() }).mesh;
    let normals = corner_normals(&reduced, &CornerNormalOptions::default());
    let mut soft = 0;
    for f in all_faces(&reduced) {
        reduced.for_each_face_corner(f, |c| soft += (normals[c as usize].as_dvec3().dot(reduced.face_normal(f)) < 0.999) as i32);
    }
    assert_eq!(soft, 0);
    assert!(triangle_count(&reduced) < triangle_count(&cube));

    // Symmetric: one half reduced and mirrored, so every point has an exact mirror image.
    let sym_src = make_sphere(&SphereOptions { radius: 50.0, subdiv_axis: 40, subdiv_height: 30, ..Default::default() });
    let sr = reduce_mesh(&sym_src, &ReduceOptions { ratio: 0.3, symmetry_axis: 0, ..Default::default() });
    assert!(!sr.symmetry_ignored);
    let pts: BTreeSet<[u64; 3]> = (0..sr.mesh.point_capacity()).map(|p| key(sr.mesh.position(p))).collect();
    let unmatched = pts
        .iter()
        .filter(|q| {
            let x = f64::from_bits(q[0]);
            let mx = if x == 0.0 { 0.0 } else { -x };
            !pts.contains(&[mx.to_bits(), q[1], q[2]])
        })
        .count();
    assert_eq!(unmatched, 0);
    assert_eq!(boundary_edges(&sr.mesh), 0);
    assert!(introduced(&sym_src, &sr.mesh).is_empty());
}

#[test]
fn reduce_dense_mesh_timing() {
    let mut dense = noisy_sphere(360, 0.002, 2);
    dense.compact(None);
    let start = Instant::now();
    let m = reduce_mesh(&dense, &ReduceOptions { ratio: 0.1, ..Default::default() }).mesh;
    println!("{} -> {} triangles in {} s", triangle_count(&dense), triangle_count(&m), start.elapsed().as_secs_f64());
    assert!(introduced(&dense, &m).is_empty());
    assert_eq!(flipped_faces(&m, &dense, -0.2), 0);
    assert!(hausdorff(&dense, &m) < 0.01);
}

/// Dense enough for several clusters and levels.
fn big_sphere() -> Mesh {
    let mut m = noisy_sphere(260, 0.002, 3);
    m.compact(None);
    m
}

fn same(a: &Mesh, b: &Mesh) -> bool {
    a.positions() == b.positions() && a.topology_dump() == b.topology_dump()
}

#[test]
fn a_kept_reduction_gives_what_a_fresh_one_does() {
    let m = big_sphere();
    let opts = ReduceOptions { move_points: true, ..Default::default() };
    let mut kept = Reducer::new(&m, &opts, true);
    // Down, back up and down again, by points and by triangles.
    for percent in [90.0, 30.0, 99.5, 75.0, 0.5] {
        let n = (m.num_points() as f64 * (1.0 - percent / 100.0)).round() as Index;
        let fresh = reduce_mesh(&m, &ReduceOptions { target_points: n, ..opts.clone() });
        let again = kept.to_points(n);
        assert_eq!(again.mesh.num_points(), n, "{percent}");
        assert!(same(&fresh.mesh, &again.mesh), "{percent}");
        assert_eq!(fresh.error, again.error);
    }
    let fresh = reduce_mesh(&m, &ReduceOptions { target_triangles: 3000, ..opts.clone() });
    assert!(same(&fresh.mesh, &kept.to_triangles(3000.0).mesh));
}

/// A scan read without normals has every edge hard. It reduces like any other, and stays faceted.
#[test]
fn a_faceted_mesh_reduces_and_stays_faceted() {
    let hard = aztek_geo::attribute::names::HARD;
    let all_hard = |m: &Mesh| {
        let h = m.edge_attrs().get::<bool>(hard);
        (0..m.edge_capacity()).filter(|&e| m.edge_valid(e) && m.is_manifold_edge(e)).all(|e| h[e as usize])
    };
    let mut quads = make_sphere(&SphereOptions { radius: 5.0, subdiv_axis: 60, subdiv_height: 60, ..Default::default() });
    let n = quads.corner_capacity() as usize;
    quads.corner_attrs_mut().clear();
    quads.corner_attrs_mut().resize(n);
    for mut m in [big_sphere(), quads] {
        m.edge_attrs_mut().get_or_add::<bool>(hard).fill(true);
        let points = m.num_points();
        for keep_hard_edges in [true, false] {
            let r = reduce_mesh(&m, &ReduceOptions { target_points: points / 20, move_points: true, keep_hard_edges, ..Default::default() });
            assert_eq!(r.mesh.num_points(), points / 20);
            assert!(all_hard(&r.mesh));
            assert_eq!(r.mesh.face_attrs().layer_count(), m.face_attrs().layer_count());
        }
    }
}

#[test]
fn threads_dont_change_the_result() {
    let m = big_sphere();
    let opts = ReduceOptions { target_points: 2000, move_points: true, ..Default::default() };
    let on = |n: usize| rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap().install(|| reduce_mesh(&m, &opts).mesh);
    assert!(same(&on(1), &on(4)));
}

#[test]
fn moved_points_fit_better_and_sound() {
    let m = make_sphere(&SphereOptions { radius: 10.0, subdiv_axis: 200, subdiv_height: 200, ..Default::default() });
    let mut m = m;
    m.corner_attrs_mut().clear();
    let n = m.corner_capacity() as usize;
    m.corner_attrs_mut().resize(n);
    let go = |move_points| reduce_mesh(&m, &ReduceOptions { target_points: 300, move_points, ..Default::default() }).mesh;
    let (stay, moved) = (go(false), go(true));
    assert_eq!((stay.num_points(), moved.num_points()), (300, 300));
    // A closed mesh of n points has 2n - 4 triangles.
    assert_eq!(moved.num_faces(), 596);
    let volume = |m: &Mesh| -> f64 {
        all_faces(m).iter().map(|&f| m.face_points(f)).map(|p| m.position(p[0]).dot(m.position(p[1]).cross(m.position(p[2]))) / 6.0).sum()
    };
    let whole = 4.0 / 3.0 * std::f64::consts::PI * 1000.0;
    assert!((volume(&moved) - whole).abs() < (volume(&stay) - whole).abs(), "{} {}", volume(&moved), volume(&stay));
    assert!(introduced(&m, &moved).is_empty());
}

#[test]
fn borders_let_go_only_when_told() {
    let plane = {
        let mut pts = Vec::new();
        for y in 0..41 {
            for x in 0..41 {
                let (x, y) = (x as f64, y as f64);
                pts.push(glam::DVec3::new(x, (x * 0.7).sin() * 0.2, y + (x * 0.9).sin() * 0.3 * (y == 0.0) as i32 as f64));
            }
        }
        let quads: Vec<Index> = (0..40u32).flat_map(|y| (0..40u32).flat_map(move |x| { let a = y * 41 + x; [a, a + 41, a + 42, a + 1] })).collect();
        Mesh::from_polygons(&pts, &[4; 1600], &quads)
    };
    let go = |keep_borders, border| {
        let features = FeatureWeights { border, ..Default::default() };
        reduce_mesh(&plane, &ReduceOptions { ratio: 0.1, keep_borders, features, ..Default::default() }).mesh
    };
    assert_eq!(border_points(&go(true, 1.0)), border_points(&plane));
    let drift = |m: &Mesh| (boundary_length(m) - boundary_length(&plane)).abs();
    let (held, loose) = (go(false, 1.0), go(false, 0.0));
    assert!(border_points(&held).len() < border_points(&plane).len());
    assert!(drift(&held) <= drift(&loose), "{} {}", drift(&held), drift(&loose));
}

#[test]
fn mirrored_axis_is_found() {
    let m = make_sphere(&SphereOptions { radius: 5.0, subdiv_axis: 12, subdiv_height: 8, ..Default::default() });
    assert_eq!(mirrored_axis(&m, 1e-4), Some(0));
    let mut off = m.clone();
    for p in off.positions_mut() {
        p.x += 1.0;
    }
    assert_eq!(mirrored_axis(&off, 1e-4), Some(1));
    for p in off.positions_mut() {
        *p += glam::DVec3::new(0.0, 2.0, 3.0);
    }
    assert_eq!(mirrored_axis(&off, 1e-4), None);
}

/// Times a real scan: `AZTEK_REDUCE_OBJ=file.obj AZTEK_REDUCE_PERCENT=99 cargo test -p aztek_geo --test reduce -- --ignored
/// --nocapture`, with CARGO_PROFILE_TEST_OPT_LEVEL=3 for the speed a release has.
#[test]
#[ignore]
fn reduce_scan_timing() {
    let Ok(path) = std::env::var("AZTEK_REDUCE_OBJ") else { return };
    let percent: f64 = std::env::var("AZTEK_REDUCE_PERCENT").ok().and_then(|v| v.parse().ok()).unwrap_or(50.0);
    let text = std::fs::read_to_string(path).unwrap();
    let (mut points, mut sizes, mut faces) = (Vec::new(), Vec::new(), Vec::new());
    for line in text.lines() {
        let mut words = line.split_ascii_whitespace();
        match words.next() {
            Some("v") => {
                let v: Vec<f64> = words.take(3).map(|x| x.parse().unwrap()).collect();
                points.push(glam::DVec3::new(v[0], v[1], v[2]));
            }
            Some("f") => {
                let before = faces.len();
                faces.extend(words.map(|x| x.split('/').next().unwrap().parse::<Index>().unwrap() - 1));
                sizes.push((faces.len() - before) as Index);
            }
            _ => {}
        }
    }
    let scan = Mesh::from_polygons(&points, &sizes, &faces);
    let opts = ReduceOptions { move_points: std::env::var("AZTEK_REDUCE_STAY").is_err(), ..Default::default() };
    let n = |percent: f64| (points.len() as f64 * (1.0 - percent / 100.0)).round() as Index;
    let start = Instant::now();
    let mut kept = Reducer::new(&scan, &opts, true);
    let r = kept.to_points(n(percent));
    println!(
        "{} -> {} triangles in {:.3} s, error {:.2e}",
        triangle_count(&scan),
        triangle_count(&r.mesh),
        start.elapsed().as_secs_f64(),
        r.error
    );
    for other in [99.95, 99.5, 97.0, 90.0, 70.0, 50.0, 20.0] {
        let start = Instant::now();
        let again = kept.to_points(n(other));
        println!("then {other}%: {} triangles in {:.3} s", triangle_count(&again.mesh), start.elapsed().as_secs_f64());
    }
    // How far the scan's points lie from the result, in parts of its size.
    let near = aztek_geo::bvh::MeshBvh::new(&r.mesh);
    let size = scan.bounds().size().length();
    let far: Vec<f64> = points.iter().step_by(7).map(|&p| near.closest_point(p).unwrap().point.distance(p) / size).collect();
    println!("mean {:.3e}, furthest {:.3e}", far.iter().sum::<f64>() / far.len() as f64, far.iter().copied().fold(0.0, f64::max));
    let p = introduced(&scan, &r.mesh);
    assert!(p.is_empty(), "{p:?}");
}
