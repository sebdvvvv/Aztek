//! Numerical checks of the renderer against known answers. Small images, few threads, fast.

use std::sync::Arc;

use aztek_render::camera::Camera;
use aztek_render::geom::{quad, sphere, Instance};
use aztek_render::lights::{Light, Shape};
use aztek_render::scene::{Options, Scene};
use aztek_render::shader::{Input, Material, Standard};
use glam::{Mat4, Vec3, Vec4};

fn opts(w: u32, h: u32, aa: u32) -> Options {
    Options { width: w, height: h, aa_samples: aa, diffuse_samples: 2, specular_samples: 2, diffuse_depth: 16, specular_depth: 16, total_depth: 32, low_light_threshold: 0.0, indirect_clamp: 1e9, filter_width: 1.0, ..Default::default() }
}

fn white(spec: f32) -> Material {
    Material::Standard(Box::new(Standard { base: Input::c(1.0), base_color: Input::c(1.0), specular: Input::c(spec), ..Default::default() }))
}

fn mean(img: &[Vec4], mask: impl Fn(usize) -> bool) -> Vec3 {
    let (mut s, mut n) = (Vec3::ZERO, 0);
    for (i, p) in img.iter().enumerate() {
        if mask(i) {
            s += p.truncate();
            n += 1;
        }
    }
    s / n.max(1) as f32
}

fn render(scene: Scene) -> (u32, Vec<Vec4>) {
    let w = scene.options.width;
    let mut scene = scene;
    scene.prepare();
    let (film, _) = aztek_render::render::render(Arc::new(scene), 2);
    let i = film.index_of("RGBA").unwrap();
    (w, film.pixels(i))
}

/// A white sphere in a uniform white environment returns the environment: nothing is lost or made.
#[test]
fn furnace_diffuse() {
    let mut s = Scene::new(opts(32, 32, 4));
    s.camera = Camera::looking(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, 50.0);
    s.geo.meshes.push(Arc::new(sphere(Vec3::ZERO, 1.0, 48, 96)));
    let m = s.add_material("white", white(0.0));
    s.geo.instances.push(Instance::new("ball", 0, Mat4::IDENTITY, vec![m]));
    s.lights.push(Light::new("dome", Shape::Dome { to_local: Mat4::IDENTITY, image: None, dist: None,
            physical_sky: None,
            physical_sky_params: None, source: None }, Vec3::ONE));
    let (w, img) = render(s);
    // The middle of the image is all sphere.
    let c = mean(&img, |i| {
        let (x, y) = ((i as u32 % w) as i32 - 16, (i as u32 / w) as i32 - 16);
        x * x + y * y < 36
    });
    assert!((c.x - 1.0).abs() < 0.03, "furnace: {c}");
}

/// The same with the full white standard surface: specular over diffuse keeps nearly everything.
#[test]
fn furnace_standard() {
    let mut s = Scene::new(opts(32, 32, 4));
    s.camera = Camera::looking(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, 50.0);
    s.geo.meshes.push(Arc::new(sphere(Vec3::ZERO, 1.0, 48, 96)));
    let m = s.add_material("white", white(1.0));
    s.geo.instances.push(Instance::new("ball", 0, Mat4::IDENTITY, vec![m]));
    s.lights.push(Light::new("dome", Shape::Dome { to_local: Mat4::IDENTITY, image: None, dist: None,
            physical_sky: None,
            physical_sky_params: None, source: None }, Vec3::ONE));
    let (w, img) = render(s);
    let c = mean(&img, |i| {
        let (x, y) = ((i as u32 % w) as i32 - 16, (i as u32 / w) as i32 - 16);
        x * x + y * y < 36
    });
    assert!(c.x > 0.95 && c.x < 1.03, "furnace standard: {c}");
}

/// A point light above a lambert plane: radiance is albedo / pi * I cos / d^2.
#[test]
fn point_light_on_plane() {
    let mut s = Scene::new(opts(16, 16, 2));
    s.camera = Camera::looking(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO, 200.0);
    let q = quad(Vec3::new(-10.0, -10.0, 0.0), Vec3::new(10.0, -10.0, 0.0), Vec3::new(10.0, 10.0, 0.0), Vec3::new(-10.0, 10.0, 0.0));
    s.geo.meshes.push(Arc::new(q));
    let m = s.add_material("grey", Material::Standard(Box::new(Standard { base: Input::c(1.0), base_color: Input::c(0.5), specular: Input::c(0.0), ..Default::default() })));
    s.geo.instances.push(Instance::new("plane", 0, Mat4::IDENTITY, vec![m]));
    s.lights.push(Light::new("pt", Shape::Point { pos: Vec3::new(0.0, 0.0, 2.0), radius: 0.0 }, Vec3::splat(10.0)));
    s.options.diffuse_depth = 0;
    let (_, img) = render(s);
    let c = mean(&img, |_| true);
    // Telephoto: the view is a small patch at the centre, cos about 1 and d = 2.
    let expect = 0.5 / std::f32::consts::PI * 10.0 / 4.0;
    assert!((c.x - expect).abs() / expect < 0.02, "{} vs {expect}", c.x);
}

fn sphere_scene(m: Material, aa: u32) -> Scene {
    let mut s = Scene::new(opts(32, 32, aa));
    s.options.transmission_depth = 32;
    s.camera = Camera::looking(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, 50.0);
    s.geo.meshes.push(Arc::new(sphere(Vec3::ZERO, 1.0, 64, 128)));
    let m = s.add_material("m", m);
    s.geo.instances.push(Instance::new("ball", 0, Mat4::IDENTITY, vec![m]));
    s.lights.push(Light::new("dome", Shape::Dome { to_local: Mat4::IDENTITY, image: None, dist: None,
            physical_sky: None,
            physical_sky_params: None, source: None }, Vec3::ONE));
    s
}

#[test]
fn preparing_after_a_material_edit_updates_the_next_render() {
    let mut scene = sphere_scene(white(0.5), 2);
    scene.prepare();
    let scene = Arc::new(scene);
    let (before, _) = aztek_render::render::render(scene.clone(), 2);
    let mut scene = Arc::try_unwrap(scene).ok().unwrap();
    let material = Material::Standard(Box::new(Standard {
        base_color: Input::rgb(0.7, 0.1, 0.2),
        coat: Input::c(0.3),
        coat_affect_color: Input::c(0.5),
        coat_affect_roughness: Input::c(0.3),
        specular_anisotropy: Input::c(0.6),
        ..Default::default()
    }));
    scene.materials[1] = material.clone();
    scene.prepare();
    let (after, _) = aztek_render::render::render(Arc::new(scene), 2);
    let mut fresh = sphere_scene(material, 2);
    fresh.prepare();
    let (expected, _) = aztek_render::render::render(Arc::new(fresh), 2);
    assert_ne!(before.sums, after.sums);
    assert_eq!(after.sums, expected.sums);
}

#[test]
fn progressive_output_is_independent_of_preview() {
    use aztek_render::render::{render, JobOptions, Render};

    for adaptive in [false, true] {
        let mut scene = sphere_scene(white(0.4), 2);
        scene.options.region = Some([3, 4, 31, 29]);
        scene.options.bucket_size = 8;
        scene.options.adaptive = adaptive;
        scene.options.aa_samples_max = 3;
        scene.prepare();
        let scene = Arc::new(scene);
        let mut baseline = Render::start_progressive(scene.clone(), JobOptions { preview: false, threads: 2 });
        baseline.wait();
        let expected = baseline.film();
        let rgba = expected.index_of("RGBA").unwrap();

        let mut preview = Render::start_progressive(scene.clone(), JobOptions { preview: true, threads: 2 });
        preview.wait();
        assert!(preview.status().done && !preview.status().cancelled);
        let actual = preview.film();
        assert_eq!(actual.counts, expected.counts);
        assert_eq!(actual.pixels(rgba), expected.pixels(rgba));

        if !adaptive {
            let (batch, _) = render(scene, 2);
            assert_eq!(actual.counts, batch.counts);
            assert_eq!(actual.pixels(rgba), batch.pixels(rgba));
        }
    }
}

/// Waits for `ready`, then stops the render there.
fn stop_when(scene: Arc<Scene>, preview: bool, ready: impl Fn(&aztek_render::render::Status) -> bool) -> aztek_render::render::Render {
    use aztek_render::render::{JobOptions, Render};
    let mut r = Render::start(scene, JobOptions { preview, threads: 1 });
    let t = std::time::Instant::now();
    while !ready(&r.status()) {
        assert!(t.elapsed().as_secs() < 60, "nothing to show after a minute");
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
    r.cancel();
    r
}

/// Buckets are seen as they finish: over the preview in an interactive render, over nothing in a plain one, and the
/// counts move with them rather than at the end of the pass.
#[test]
fn finished_buckets_show_before_the_first_pass_is_over() {
    for preview in [true, false] {
        let mut scene = sphere_scene(white(0.4), if preview { 1 } else { 4 });
        scene.options.width = 256;
        scene.options.height = 256;
        scene.options.bucket_size = 8;
        scene.prepare();
        let r = stop_when(Arc::new(scene), preview, |st| st.samples > 0);
        let st = r.status();
        assert_eq!(st.pass, 0, "stopped in the first pass");
        assert!(st.image > 0 && st.rays > 0);
        let film = r.film();
        let done = film.counts.iter().filter(|&&c| c > 0).count();
        assert!(done > 0 && done < film.counts.len(), "{done} pixels");
        let (raw, shown) = (film.pixels(0), r.image("RGBA").unwrap().2);
        let mut lit = 0;
        for i in 0..raw.len() {
            if film.counts[i] > 0 {
                assert_eq!(shown[i], raw[i], "a finished bucket's pixel {i}");
            } else if shown[i] != Vec4::ZERO {
                lit += 1;
            }
        }
        if preview {
            assert!(lit > 0, "the preview shows where no bucket is done");
        } else {
            assert_eq!(lit, 0);
        }
    }
}

/// The first thing to see is a whole coarse image.
#[test]
fn the_preview_comes_first_and_covers_the_image() {
    let mut scene = sphere_scene(white(0.4), 1);
    scene.options.width = 256;
    scene.options.height = 256;
    scene.prepare();
    let r = stop_when(Arc::new(scene), true, |st| st.image > 0);
    assert!(r.status().image >= 1);
    let (w, h, px) = r.image("beauty").expect("the beauty by its other name");
    assert_eq!((w, h, px.len()), (256, 256, 256 * 256));
    assert!(px[128 * 256 + 128].w > 0.0);
}

/// With a region, the preview fills it to its edges, which no preview block lines up with, and nothing outside it. So
/// do the buckets, and only they add samples.
#[test]
fn a_region_is_filled_and_nothing_outside_it() {
    let [x0, y0, x1, y1] = [90u32, 100, 157, 141];
    let inside = |i: usize| {
        let (x, y) = (i as u32 % 256, i as u32 / 256);
        (x0..x1).contains(&x) && (y0..y1).contains(&y)
    };
    let region = || {
        let mut scene = sphere_scene(white(0.4), 1);
        scene.options.width = 256;
        scene.options.height = 256;
        scene.options.region = Some([x0, y0, x1, y1]);
        scene.prepare();
        Arc::new(scene)
    };
    let check = |r: &aztek_render::render::Render, what: &str| {
        let px = r.image("RGBA").unwrap().2;
        for (i, p) in px.iter().enumerate() {
            // The sphere covers the whole region.
            assert_eq!(p.w > 0.0, inside(i), "{what}: pixel {}, {}: {p}", i % 256, i / 256);
        }
    };
    check(&stop_when(region(), true, |st| st.image > 0), "preview");
    let done = stop_when(region(), true, |st| st.done);
    check(&done, "finished");
    assert!(done.film().counts.iter().enumerate().all(|(i, &n)| (n > 0) == inside(i)), "samples outside the region");
}

fn middle(w: u32, img: &[Vec4]) -> Vec3 {
    mean(img, |i| {
        let (x, y) = ((i as u32 % w) as i32 - 16, (i as u32 / w) as i32 - 16);
        x * x + y * y < 36
    })
}

fn std_with(f: impl Fn(&mut Standard)) -> Material {
    let mut m = Standard::default();
    f(&mut m);
    Material::Standard(Box::new(m))
}

/// A smooth white metal in a white environment reflects all of it.
#[test]
fn furnace_mirror() {
    let (w, img) = render(sphere_scene(std_with(|m| {
        m.base = Input::c(1.0);
        m.metalness = Input::c(1.0);
        m.specular_roughness = Input::c(0.0);
    }), 2));
    let c = middle(w, &img);
    assert!((c.x - 1.0).abs() < 0.01, "mirror: {c}");
}

/// Clear glass in a white environment: what isn't reflected goes through and comes out; nothing is lost.
#[test]
fn furnace_glass() {
    let (w, img) = render(sphere_scene(std_with(|m| {
        m.base = Input::c(0.0);
        m.transmission = Input::c(1.0);
        m.specular_roughness = Input::c(0.0);
    }), 3));
    let c = middle(w, &img);
    assert!((c.x - 1.0).abs() < 0.03, "glass: {c}");
}

/// Rough white metal: single scattering GGX loses energy at high roughness; the multiple scattering term returns most.
/// The figure printed is what's left of the environment (1 is perfect); at roughness 1 about a tenth is still lost.
#[test]
fn furnace_rough_metal() {
    for rough in [0.3f32, 0.6, 1.0] {
        let (w, img) = render(sphere_scene(std_with(|m| {
            m.base = Input::c(1.0);
            m.metalness = Input::c(1.0);
            m.specular_roughness = Input::c(rough);
        }), 4));
        let c = middle(w, &img);
        eprintln!("rough metal {rough}: {:.4}", c.x);
        // Measured: 1.001 at 0.3, 0.999 at 0.6, 0.90 at 1.0, where the compensation's table runs out.
        let floor = if rough < 0.9 { 0.97 } else { 0.88 };
        assert!(c.x > floor && c.x < 1.03, "rough metal {rough}: {c}");
    }
}

/// A 1 x 1 quad light of radiance L, 1 above a lambert plane, facing it: radiance off the plane is albedo * L * F, F
/// the point to rectangle form factor. Light and BSDF samples are combined by MIS; wrong weights would miss this.
#[test]
fn quad_light_form_factor() {
    let corner = |a: f32, b: f32, c: f32| {
        let (x, y) = (a / c, b / c);
        let (sx, sy) = ((1.0 + x * x).sqrt(), (1.0 + y * y).sqrt());
        (x / sx * (y / sx).atan() + y / sy * (x / sy).atan()) / (2.0 * std::f32::consts::PI)
    };
    let f = 4.0 * corner(0.5, 0.5, 1.0);
    let mut s = Scene::new(opts(8, 8, 8));
    s.options.diffuse_depth = 0;
    let mut cam = Camera::looking(Vec3::new(0.0, 0.0, 0.5), Vec3::ZERO, 50.0);
    cam.orthographic = true;
    cam.ortho_width = 0.01;
    s.camera = cam;
    let q = quad(Vec3::new(-10.0, -10.0, 0.0), Vec3::new(10.0, -10.0, 0.0), Vec3::new(10.0, 10.0, 0.0), Vec3::new(-10.0, 10.0, 0.0));
    s.geo.meshes.push(Arc::new(q));
    let m = s.add_material("grey", std_with(|m| {
        m.base = Input::c(1.0);
        m.base_color = Input::c(0.5);
        m.specular = Input::c(0.0);
    }));
    s.geo.instances.push(Instance::new("plane", 0, Mat4::IDENTITY, vec![m]));
    s.lights.push(Light::new("quad", Shape::Quad { corner: Vec3::new(-0.5, -0.5, 1.0), u: Vec3::X, v: Vec3::Y, n: -Vec3::Z, two_sided: false, spread: 1.0 }, Vec3::splat(4.0)));
    let (_, img) = render(s);
    let c = mean(&img, |_| true);
    let expect = 0.5 * 4.0 * f;
    assert!((c.x - expect).abs() / expect < 0.01, "{} vs {expect} (F = {f})", c.x);
}

/// With the sample clamp on, no camera sample's value passes it: a tiny, very bright light makes no fireflies.
#[test]
fn sample_clamp_holds() {
    let mut s = sphere_scene(white(1.0), 2);
    s.lights.clear();
    s.lights.push(Light::new("tiny", Shape::Point { pos: Vec3::new(3.0, 3.0, 3.0), radius: 0.01 }, Vec3::splat(1e5)));
    s.options.aa_clamp = Some(1.5);
    s.options.filter = aztek_render::scene::FilterKind::Box;
    let (_, img) = render(s);
    let max = img.iter().map(|p| p.truncate().max_element()).fold(0.0f32, f32::max);
    assert!(max <= 1.5 + 1e-4, "{max}");
}

fn cornell(aa: u32, seed: u32) -> Scene {
    let mut s = Scene::new(opts(16, 16, aa));
    s.options.seed = seed;
    s.options.diffuse_depth = 4;
    s.options.filter = aztek_render::scene::FilterKind::Box;
    s.camera = Camera::looking(Vec3::new(0.0, 1.0, 3.9), Vec3::new(0.0, 1.0, 0.0), 35.0);
    let wall = |s: &mut Scene, a: Vec3, b: Vec3, c: Vec3, d: Vec3, col: Vec3| {
        let mi = s.geo.meshes.len() as u32;
        s.geo.meshes.push(Arc::new(quad(a, b, c, d)));
        let m = s.add_material("wall", std_with(|m| {
            m.base = Input::c(1.0);
            m.base_color = Input::Const(col);
            m.specular = Input::c(0.0);
        }));
        s.geo.instances.push(Instance::new("wall", mi, Mat4::IDENTITY, vec![m]));
    };
    let white = Vec3::splat(0.73);
    let red = Vec3::new(0.63, 0.065, 0.05);
    let green = Vec3::new(0.14, 0.45, 0.091);
    let (l, r, f, b, t) = (-1.0, 1.0, 0.0, -1.0, 2.0);
    wall(&mut s, Vec3::new(l, f, 1.0), Vec3::new(r, f, 1.0), Vec3::new(r, f, b), Vec3::new(l, f, b), white);
    wall(&mut s, Vec3::new(l, t, b), Vec3::new(r, t, b), Vec3::new(r, t, 1.0), Vec3::new(l, t, 1.0), white);
    wall(&mut s, Vec3::new(l, f, b), Vec3::new(r, f, b), Vec3::new(r, t, b), Vec3::new(l, t, b), white);
    wall(&mut s, Vec3::new(l, f, 1.0), Vec3::new(l, f, b), Vec3::new(l, t, b), Vec3::new(l, t, 1.0), red);
    wall(&mut s, Vec3::new(r, f, b), Vec3::new(r, f, 1.0), Vec3::new(r, t, 1.0), Vec3::new(r, t, b), green);
    let mut light = Light::new("lamp", Shape::Quad { corner: Vec3::new(-0.25, 1.99, -0.25), u: Vec3::X * 0.5, v: Vec3::Z * 0.5, n: -Vec3::Y, two_sided: false, spread: 1.0 }, Vec3::new(17.0, 12.0, 4.0));
    light.samples = 1;
    s.lights.push(light);
    s
}

/// The Cornell box converges: the image mean at low samples agrees with a high sample reference, and the error per pixel
/// shrinks as samples grow, about as one over the square root of their count.
#[test]
fn cornell_box_converges() {
    let (_, reference) = render(cornell(16, 99));
    let rmse = |img: &[Vec4]| (img.iter().zip(&reference).map(|(a, b)| (a.truncate() - b.truncate()).length_squared()).sum::<f32>() / img.len() as f32).sqrt();
    let (_, low) = render(cornell(2, 1));
    let (_, mid) = render(cornell(8, 2));
    let m_ref = mean(&reference, |_| true);
    let m_low = mean(&low, |_| true);
    assert!((m_low - m_ref).abs().max_element() / m_ref.max_element() < 0.04, "{m_low} vs {m_ref}");
    let (e_low, e_mid) = (rmse(&low), rmse(&mid));
    eprintln!("cornell: mean {m_ref}, rmse 4 spp {e_low:.4}, 64 spp {e_mid:.4}");
    // 16 times the samples: a quarter of the error in theory; allow for the reference's own noise.
    assert!(e_mid < e_low * 0.45, "{e_low} {e_mid}");
    // The red wall tints the white beside it: indirect light is there.
    let left = mean(&reference, |i| i % 16 < 3);
    assert!(left.x > left.y * 1.5, "red bleed {left}");
}

/// The surface an indirect ray reaches is lit by the lights even when no depth is left to go further: with diffuse
/// depth 1, a floor the light doesn't reach (unlinked) still shows the light a ceiling throws back.
#[test]
fn last_bounce_is_lit() {
    let mut s = Scene::new(opts(8, 8, 2));
    s.options.diffuse_depth = 1;
    let mut cam = Camera::looking(Vec3::new(0.0, 0.0, 0.5), Vec3::ZERO, 50.0);
    cam.orthographic = true;
    cam.ortho_width = 0.1;
    s.camera = cam;
    s.geo.meshes.push(Arc::new(quad(Vec3::new(-10.0, -10.0, 0.0), Vec3::new(10.0, -10.0, 0.0), Vec3::new(10.0, 10.0, 0.0), Vec3::new(-10.0, 10.0, 0.0))));
    s.geo.meshes.push(Arc::new(quad(Vec3::new(-10.0, -10.0, 2.0), Vec3::new(-10.0, 10.0, 2.0), Vec3::new(10.0, 10.0, 2.0), Vec3::new(10.0, -10.0, 2.0))));
    let m = s.add_material("grey", white(0.0));
    let mut floor = Instance::new("floor", 0, Mat4::IDENTITY, vec![m]);
    floor.light_mask = 0;
    s.geo.instances.push(floor);
    let mut ceiling = Instance::new("ceiling", 1, Mat4::IDENTITY, vec![m]);
    ceiling.visibility &= !aztek_render::geom::vis::CAMERA;
    s.geo.instances.push(ceiling);
    s.lights.push(Light::new("pt", Shape::Point { pos: Vec3::new(0.0, 0.0, 1.0), radius: 0.0 }, Vec3::splat(10.0)));
    let (_, img) = render(s);
    let c = mean(&img, |_| true);
    assert!(c.x > 0.1, "the floor sees the lit ceiling: {c}");
}

/// A dome image with a small, very bright sun lights a plane evenly: sampling the sun from the image and from the
/// surface agree, so no pixel stands far above the rest.
#[test]
fn sun_in_dome_makes_no_fireflies() {
    let dir = std::env::temp_dir().join(format!("harold_sun_{}", std::process::id()));
    let path = dir.join("sun.exr");
    let (w, h) = (64u32, 32u32);
    let mut px = vec![Vec4::new(0.5, 0.5, 0.5, 1.0); (w * h) as usize];
    // The sun: one texel, high in the sky.
    px[(6 * w + 20) as usize] = Vec4::new(5000.0, 5000.0, 5000.0, 1.0);
    aztek_render::output::write_exr(&path, w, h, &[("RGBA".to_string(), px)], false).unwrap();
    let mut s = Scene::new(opts(12, 12, 4));
    s.options.diffuse_depth = 0;
    let mut cam = Camera::looking(Vec3::new(0.0, 1.0, 0.0), Vec3::ZERO, 50.0);
    cam.xforms = vec![Mat4::look_at_rh(Vec3::new(0.0, 1.0, 0.0), Vec3::ZERO, Vec3::Z).inverse()];
    cam.orthographic = true;
    cam.ortho_width = 1.0;
    s.camera = cam;
    s.geo.meshes.push(Arc::new(quad(Vec3::new(-10.0, 0.0, 10.0), Vec3::new(10.0, 0.0, 10.0), Vec3::new(10.0, 0.0, -10.0), Vec3::new(-10.0, 0.0, -10.0))));
    let m = s.add_material("white", white(0.0));
    s.geo.instances.push(Instance::new("floor", 0, Mat4::IDENTITY, vec![m]));
    let img = s.textures.image(path.to_str().unwrap(), aztek_render::texture::ColorSpace::Linear);
    s.lights.push(Light::new("sky", Shape::Dome { to_local: Mat4::IDENTITY, image: img, dist: None,
            physical_sky: None,
            physical_sky_params: None, source: None }, Vec3::ONE));
    let (_, out) = render(s);
    let mean_v = mean(&out, |_| true).x;
    let max = out.iter().map(|p| p.x).fold(0.0f32, f32::max);
    assert!(max < mean_v * 1.6, "max {max} mean {mean_v}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn batch_tiles_preserve_progressive_aovs_and_statistics() {
    use aztek_render::render::{render, JobOptions, Render};

    let mut scene = sphere_scene(white(0.4), 3);
    scene.options.region = Some([3, 4, 31, 29]);
    scene.options.bucket_size = 8;
    scene.options.aovs = ["direct", "indirect", "albedo", "Z", "N", "P", "ID", "material_id", "A"]
        .iter().map(|s| s.to_string()).collect();
    scene.prepare();
    let scene = Arc::new(scene);
    let mut progressive = Render::start_progressive(scene.clone(), JobOptions { preview: false, threads: 2 });
    progressive.wait();
    let reference = progressive.film();
    let (batch, _) = render(scene, 2);
    assert_eq!(batch.sums.len(), 10);
    assert_eq!(batch.sums, reference.sums);
    assert_eq!(batch.nearest, reference.nearest);
    assert_eq!(batch.weights, reference.weights);
    assert_eq!(batch.counts, reference.counts);
    assert_eq!(batch.mean, reference.mean);
    assert_eq!(batch.m2, reference.m2);
}

#[test]
fn requested_light_group_keeps_its_radiance_without_changing_beauty() {
    let mut scene = sphere_scene(white(0.4), 2);
    scene.prepare();
    let (plain, _) = aztek_render::render::render(Arc::new(scene), 2);
    let mut grouped = sphere_scene(white(0.4), 2);
    grouped.options.aovs.push("RGBA_default".into());
    grouped.prepare();
    let (film, _) = aztek_render::render::render(Arc::new(grouped), 2);
    let group = film.index_of("RGBA_default").unwrap();
    assert_eq!(film.sums[0], plain.sums[0]);
    assert!(film.sums[group].iter().any(|v| v.x > 0.0));
}

fn flat_plane(s: &mut Scene, size: f32) {
    s.geo.meshes.push(Arc::new(quad(Vec3::new(-size, -size, 0.0), Vec3::new(size, -size, 0.0), Vec3::new(size, size, 0.0), Vec3::new(-size, size, 0.0))));
    let m = s.add_material("grey", std_with(|m| {
        m.base = Input::c(1.0);
        m.base_color = Input::c(1.0);
        m.specular = Input::c(0.0);
    }));
    let mesh = s.geo.meshes.len() as u32 - 1;
    s.geo.instances.push(Instance::new("plane", mesh, Mat4::IDENTITY, vec![m]));
}

fn spot_on_plane(at: f32, shape: Shape, radiance: f32) -> f32 {
    let mut s = Scene::new(opts(8, 8, 8));
    s.options.diffuse_depth = 0;
    let mut cam = Camera::looking(Vec3::new(at, 0.0, 0.5), Vec3::new(at, 0.0, 0.0), 50.0);
    cam.orthographic = true;
    cam.ortho_width = 0.01;
    s.camera = cam;
    flat_plane(&mut s, 400.0);
    s.lights.push(Light::new("light", shape, Vec3::splat(radiance)));
    let (_, img) = render(s);
    mean(&img, |_| true).x
}

/// A lower spread lights more along the beam and less off it: the gains are the reference's renderer's, measured with a
/// 0.1 wide light 10 above a plane, at 0 and 20 degrees.
#[test]
fn a_lower_spread_is_brighter_along_the_beam() {
    for disk in [false, true] {
        let light = |spread| if disk {
            Shape::Disk { center: Vec3::Z * 10.0, frame: aztek_render::math::Frame::from_n(-Vec3::Z), radius: 0.05, two_sided: false, spread }
        } else {
            Shape::Quad { corner: Vec3::new(-0.05, -0.05, 10.0), u: Vec3::X * 0.1, v: Vec3::Y * 0.1, n: -Vec3::Z, two_sided: false, spread }
        };
        let off = 10.0 * 20f32.to_radians().tan();
        let (b0, b20) = (spot_on_plane(0.0, light(1.0), 1e4), spot_on_plane(off, light(1.0), 1e4));
        for (spread, at0, at20) in [(0.7, 1.091, 1.079), (0.5, 1.5, 1.408), (0.3, 3.72, 2.633), (0.18, 11.35, 3.051), (0.1, 41.1, 0.252)] {
            let (g0, g20) = (spot_on_plane(0.0, light(spread), 1e4) / b0, spot_on_plane(off, light(spread), 1e4) / b20);
            assert!((g0 / at0 - 1.0).abs() < 0.03, "disk {disk} spread {spread} on the axis: {g0} vs {at0}");
            assert!((g20 / at20 - 1.0).abs() < 0.08, "disk {disk} spread {spread} at 20 degrees: {g20} vs {at20}");
        }
    }
}

/// Under a light as wide as a ceiling every spread lights the same: the light given off doesn't change. Few samples are
/// enough at a low spread, where only the part straight above the point lights it.
#[test]
fn a_wide_light_gives_off_the_same_at_any_spread() {
    for spread in [1.0, 0.5, 0.18, 0.05, 0.01] {
        let v = spot_on_plane(0.0, Shape::Quad { corner: Vec3::new(-200.0, -200.0, 1.0), u: Vec3::X * 400.0, v: Vec3::Y * 400.0, n: -Vec3::Z, two_sided: false, spread }, 1.0);
        assert!((v - 1.0).abs() < 0.03, "spread {spread}: {v}");
    }
}

/// The camera sees a light as bright at any spread.
#[test]
fn a_light_looks_the_same_at_any_spread() {
    for spread in [1.0, 0.3, 0.01] {
        let mut s = Scene::new(opts(4, 4, 1));
        s.camera = Camera::looking(Vec3::new(3.0, 0.0, 5.0), Vec3::ZERO, 200.0);
        let mut l = Light::new("l", Shape::Quad { corner: Vec3::new(-2.0, -2.0, 0.0), u: Vec3::X * 4.0, v: Vec3::Y * 4.0, n: Vec3::Z, two_sided: false, spread }, Vec3::splat(0.5));
        l.camera = 1.0;
        s.lights.push(l);
        let (_, img) = render(s);
        assert!((mean(&img, |_| true).x - 0.5).abs() < 1e-4, "spread {spread}");
    }
}

/// The background is seen through glass; past the transmission depth only with exit to background on, and then through
/// whatever is behind. The values are the reference's renderer's for the same scene.
#[test]
fn glass_exits_to_the_background() {
    let sky = Vec3::new(0.2, 0.4, 0.8);
    let see = |depth: u32, exit: bool, behind: bool| {
        let mut s = sphere_scene(std_with(|m| {
            m.base = Input::c(0.0);
            m.transmission = Input::c(1.0);
            m.specular_roughness = Input::c(0.0);
            m.exit_to_background = exit;
        }), 3);
        s.lights.clear();
        s.options.background = sky;
        s.options.transmission_depth = depth;
        if behind {
            let back = -s.camera.ray(glam::Vec2::splat(0.5), 1.0, glam::Vec2::splat(0.5), 0.0).d;
            flat_plane(&mut s, 50.0);
            let (plane, mesh) = (s.geo.instances.pop().unwrap(), s.geo.meshes.len() as u32 - 1);
            drop(plane);
            let m = s.materials.len() as u32 - 1;
            s.geo.instances.push(Instance::new("behind", mesh, Mat4::from_rotation_translation(glam::Quat::from_rotation_arc(Vec3::Z, back), -back * 5.0), vec![m]));
        }
        let (w, img) = render(s);
        middle(w, &img)
    };
    let near = |a: Vec3, b: Vec3, what: &str| assert!((a - b).abs().max_element() < 0.02, "{what}: {a} vs {b}");
    near(see(8, false, false), sky, "rays that get out");
    near(see(0, true, false), sky, "past a depth of 0");
    near(see(1, true, false), sky, "past a depth of 1");
    near(see(1, true, true), sky, "through what is behind");
    assert!(see(1, false, false).z < 0.1, "no exit ends black");
}

/// A 30 degree wedge over a thin bright line: where red, green and blue land, and that no light is lost. The places are
/// the reference's renderer's at an Abbe number of 100, from the same wedge with its clamps off.
#[test]
fn a_prism_spreads_the_colours() {
    let tan = 30f32.to_radians().tan();
    let see = |abbe: f32, scale: f32, thin: bool| {
        let mut o = opts(100, 10, 8);
        o.specular_depth = 0;
        o.filter = aztek_render::scene::FilterKind::Box;
        let mut s = Scene::new(o);
        // The camera looks down z, x to the right; the wedge thickens towards -x, so the line is seen shifted there.
        let mut cam = Camera::looking(Vec3::new(0.0, 0.0, 20.0), Vec3::ZERO, 50.0);
        cam.orthographic = true;
        cam.ortho_width = 2.0;
        s.camera = cam;
        let low = -0.01 - 4.0 * tan;
        let p = [Vec3::new(2.0, -2.0, 0.0), Vec3::new(2.0, 2.0, 0.0), Vec3::new(-2.0, 2.0, 0.0), Vec3::new(-2.0, -2.0, 0.0), Vec3::new(2.0, -2.0, -0.01), Vec3::new(2.0, 2.0, -0.01), Vec3::new(-2.0, 2.0, low), Vec3::new(-2.0, -2.0, low)];
        let glass = s.add_material("glass", std_with(|m| {
            m.base = Input::c(0.0);
            m.transmission = Input::c(1.0);
            m.specular_roughness = Input::c(0.0);
            m.thin_walled = thin;
            m.dispersion_abbe = Input::c(abbe);
            m.dispersion_scale = Input::c(scale);
        }));
        let mut tris = Vec::new();
        for f in [[0, 1, 2, 3], [7, 6, 5, 4], [4, 5, 1, 0], [5, 6, 2, 1], [6, 7, 3, 2], [7, 4, 0, 3]] {
            tris.extend([[f[0], f[1], f[2]], [f[0], f[2], f[3]]]);
        }
        let n = tris.len();
        s.geo.meshes.push(Arc::new(aztek_render::geom::MeshData::new("wedge", p.to_vec(), Vec::new(), Vec::new(), tris, vec![0; n])));
        s.geo.instances.push(Instance::new("wedge", 0, Mat4::IDENTITY, vec![glass]));
        let bend = (1.5f32 * 0.5).asin() - 30f32.to_radians();
        let x = if thin { 0.0 } else { -(60.0 - 2.0 * tan) * bend.tan() };
        s.geo.meshes.push(Arc::new(quad(Vec3::new(x - 0.05, -9.0, -60.0), Vec3::new(x + 0.05, -9.0, -60.0), Vec3::new(x + 0.05, 9.0, -60.0), Vec3::new(x - 0.05, 9.0, -60.0))));
        let line = s.add_material("line", Material::Flat { color: Input::c(1.0), opacity: Input::c(1.0) });
        s.geo.instances.push(Instance::new("line", s.geo.meshes.len() as u32 - 1, Mat4::IDENTITY, vec![line]));
        let (w, img) = render(s);
        let (mut sum, mut at) = (Vec3::ZERO, Vec3::ZERO);
        for (i, p) in img.iter().enumerate() {
            let c = p.truncate();
            sum += c;
            at += c * (((i as u32 % w) as f32 + 0.5) / 50.0 - 1.0);
        }
        (sum / (50.0 * 10.0), at / sum)
    };
    let (sum, at) = see(0.0, 1.0, false);
    eprintln!("plain {sum} {at}");
    assert!((sum - Vec3::splat(0.114)).abs().max_element() < 0.003 && at.abs().max_element() < 0.02, "no dispersion: {sum} {at}");
    for (abbe, scale) in [(100.0, 1.0), (50.0, 0.5)] {
        let (sum, at) = see(abbe, scale, false);
        eprintln!("abbe {abbe} x {scale}: {sum} {at}");
        assert!((sum - Vec3::splat(0.114)).abs().max_element() < 0.003, "{sum}");
        assert!((at - Vec3::new(-0.003, 0.080, 0.321)).abs().max_element() < 0.008, "{at}");
    }
    let (_, at) = see(20.0, 1.0, true);
    assert!((at.z - at.x).abs() < 1e-3, "thin walls don't disperse: {at}");
}

/// A quad light's rounded corners and soft edge: the values are the reference's renderer's, of the light seen in a
/// mirror (at a point each way -1 to 1 from its middle) and of the share of its light left.
#[test]
fn a_quad_lights_outline() {
    use aztek_render::lights::Outline;
    for (roundness, soft_edge, mean) in [(0.0, 0.0, 1.0), (0.0, 0.5, 0.5625), (0.0, 1.0, 0.25), (1.0, 0.0, 0.7856), (0.5, 0.0, 0.927), (0.2, 0.0, 0.9854), (0.8, 0.0, 0.8452), (1.0, 0.5, 0.4516), (0.5, 0.5, 0.533), (1.0, 1.0, 0.2356)] {
        let o = Outline { roundness, soft_edge };
        assert!((o.mean() - mean).abs() < 2e-3, "{o:?}: {} vs {mean}", o.mean());
        // The mean is what sampling the light finds.
        let n = 400;
        let sum: f32 = (0..n * n).map(|i| o.at(((i % n) as f32 + 0.5) / n as f32, ((i / n) as f32 + 0.5) / n as f32)).sum();
        assert!((sum / (n * n) as f32 - mean).abs() < 3e-3, "{o:?}");
    }
    let soft = Outline { roundness: 0.0, soft_edge: 0.5 };
    for (x, want) in [(0.5, 1.0), (0.6, 0.896), (0.7, 0.648), (0.8, 0.352), (0.9, 0.104), (1.0, 0.0)] {
        assert!((soft.at(x, 0.0) - want).abs() < 2e-3 && (soft.at(0.0, -x) - want).abs() < 2e-3, "{x}");
    }
    // On a surface straight below a small light, the share left is what lights it; the camera sees all of the quad.
    let light = |outline| {
        let mut s = Scene::new(opts(8, 8, 8));
        s.options.diffuse_depth = 0;
        let mut cam = Camera::looking(Vec3::new(0.0, 0.0, 0.5), Vec3::ZERO, 50.0);
        cam.orthographic = true;
        cam.ortho_width = 0.01;
        s.camera = cam;
        flat_plane(&mut s, 40.0);
        let mut l = Light::new("l", Shape::Quad { corner: Vec3::new(-0.05, -0.05, 10.0), u: Vec3::X * 0.1, v: Vec3::Y * 0.1, n: -Vec3::Z, two_sided: false, spread: 1.0 }, Vec3::splat(1e4));
        l.outline = outline;
        l.samples = 3;
        s.lights.push(l);
        mean(&render(s).1, |_| true).x
    };
    let ratio = light(Outline { roundness: 1.0, soft_edge: 0.5 }) / light(Outline::default());
    assert!((ratio - 0.4516).abs() < 0.01, "{ratio}");
}
