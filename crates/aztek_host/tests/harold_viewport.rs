//! Harold drawing a view (the panel's Renderer menu), on the machine's own graphics device through a hidden window: his
//! picture takes the surfaces' place, the guides lie over it, and one view at a time has him. Windows and Linux, and only
//! where a Vulkan device can draw to a window; elsewhere there is nothing to check here, and with AZTEK_NEED_VIEW set
//! that is a failure. On Linux without a display or a graphics card, Xvfb and Mesa's software device do:
//! `AZTEK_NEED_VIEW=1 xvfb-run -a -s "-screen 0 1280x800x24" cargo test -p aztek_host --test harold_viewport`.
#![cfg(any(windows, target_os = "linux"))]

use std::ffi::{c_char, c_void, CStr, CString};
use std::time::{Duration, Instant};

use aztek_host::*;

const W: i32 = 320;
const H: i32 = 200;

/// A window that is never shown, as aztek_view_create takes it: platform, display, window, instance.
type Window = (i32, *mut c_void, u64, *mut c_void);

#[cfg(windows)]
mod native {
    use super::{c_void, Window, H, W};

    #[link(name = "user32")]
    extern "system" {
        #[allow(clippy::too_many_arguments)]
        fn CreateWindowExW(ex: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: *mut c_void, menu: *mut c_void, instance: *mut c_void, param: *mut c_void) -> *mut c_void;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    }

    pub fn window() -> Option<Window> {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let none = std::ptr::null_mut();
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            // WS_POPUP, never shown.
            let window = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0x8000_0000, 0, 0, W, H, none, none, instance, none);
            assert!(!window.is_null());
            Some((aztek_host::PLATFORM_WIN32, none, window as u64, instance))
        }
    }
}

/// X11, through the libxcb the shell's Qt draws with. It is loaded when the test runs, so building needs nothing more.
#[cfg(target_os = "linux")]
mod native {
    use super::{c_void, Window, H, W};
    use std::ffi::{c_char, c_int};

    #[repr(C)]
    struct Screens {
        /// xcb_screen_t, whose first field is the root window.
        screen: *const u32,
        rem: c_int,
        index: c_int,
    }
    #[repr(C)]
    struct Cookie(u32);

    type Connect = unsafe extern "C" fn(*const c_char, *mut c_int) -> *mut c_void;
    type HasError = unsafe extern "C" fn(*mut c_void) -> c_int;
    type GetSetup = unsafe extern "C" fn(*mut c_void) -> *const c_void;
    type Roots = unsafe extern "C" fn(*const c_void) -> Screens;
    type GenerateId = unsafe extern "C" fn(*mut c_void) -> u32;
    type CreateWindow = unsafe extern "C" fn(*mut c_void, u8, u32, u32, i16, i16, u16, u16, u16, u16, u32, u32, *const c_void) -> Cookie;
    type Flush = unsafe extern "C" fn(*mut c_void) -> c_int;

    /// None where there is no X server. The connection and the library stay open: the views draw through them.
    pub fn window() -> Option<Window> {
        unsafe {
            let xcb: &'static libloading::Library = Box::leak(Box::new(libloading::Library::new("libxcb.so.1").ok()?));
            let connection = xcb.get::<Connect>(b"xcb_connect\0").ok()?(std::ptr::null(), std::ptr::null_mut());
            if xcb.get::<HasError>(b"xcb_connection_has_error\0").ok()?(connection) != 0 {
                return None;
            }
            let setup = xcb.get::<GetSetup>(b"xcb_get_setup\0").ok()?(connection);
            let root = *xcb.get::<Roots>(b"xcb_setup_roots_iterator\0").ok()?(setup).screen;
            let id = xcb.get::<GenerateId>(b"xcb_generate_id\0").ok()?(connection);
            // The root's depth, class and visual (0 copies them), never mapped.
            xcb.get::<CreateWindow>(b"xcb_create_window\0").ok()?(connection, 0, id, root, 0, 0, W as u16, H as u16, 0, 0, 0, 0, std::ptr::null());
            xcb.get::<Flush>(b"xcb_flush\0").ok()?(connection);
            Some((aztek_host::PLATFORM_XCB, connection, id as u64, std::ptr::null_mut()))
        }
    }
}

fn mel(text: &str) {
    let c = CString::new(text).unwrap();
    take(aztek_mel(c.as_ptr()));
}

fn take(p: *mut c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    aztek_free(p);
    s
}

/// 0 where no view can be made.
fn view(dpr: f64) -> i32 {
    let Some((platform, display, window, instance)) = native::window() else { return 0 };
    let camera = CString::new("persp").unwrap();
    aztek_view_create(platform, display, window, instance, W, H, dpr, camera.as_ptr())
}

fn set(id: i32, key: &str, json: &str) {
    let (k, v) = (CString::new(key).unwrap(), CString::new(json).unwrap());
    aztek_view_set(id, k.as_ptr(), v.as_ptr());
}

fn get(id: i32, key: &str) -> String {
    let k = CString::new(key).unwrap();
    take(aztek_view_get(id, k.as_ptr()))
}

/// The view's picture as RGB rows.
fn capture(id: i32, name: &str) -> Vec<[u8; 3]> {
    let path = std::env::temp_dir().join(format!("aztek_harold_view_{}_{name}.ppm", std::process::id()));
    let c = CString::new(path.to_str().unwrap()).unwrap();
    assert_eq!(aztek_view_capture(id, c.as_ptr()), 1, "{name}: no capture");
    let data = std::fs::read(&path).unwrap();
    match std::env::var_os("AZTEK_KEEP_CAPTURES") {
        Some(dir) => drop(std::fs::copy(&path, std::path::Path::new(&dir).join(format!("{name}.ppm")))),
        None => {}
    }
    let _ = std::fs::remove_file(&path);
    data[data.len() - (W * H * 3) as usize..].chunks(3).map(|p| [p[0], p[1], p[2]]).collect()
}

/// Draws the view as the shell does, until its render has nothing more to show.
fn settle(id: i32) {
    let end = Instant::now() + Duration::from_secs(300);
    let mut quiet = Instant::now();
    aztek_view_render(id);
    while quiet.elapsed() < Duration::from_millis(1500) {
        assert!(Instant::now() < end, "the render does not end");
        if aztek_view_harold(id) == 1 {
            aztek_view_render(id);
            quiet = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn at(px: &[[u8; 3]], x: i32, y: i32) -> [u8; 3] {
    px[(y * W + x) as usize]
}

#[test]
fn harold_draws_a_view_under_its_guides() {
    aztek_init();
    let id = view(1.0);
    if id == 0 {
        assert!(std::env::var_os("AZTEK_NEED_VIEW").is_none(), "no view: {}", take(aztek_view_error()));
        eprintln!("no Vulkan device draws to a window here: nothing checked");
        return;
    }
    set(id, "grid", "false");
    mel("polySphere -r 4; pointLight; move 12 14 12; setAttr pointLightShape1.intensity 3000; select -cl; setAttr defaultHaroldRenderOptions.AASamples 2;");
    let default = capture(id, "default");
    assert_eq!(aztek_view_harold(id), -1);

    // Render Region starts nothing until its box is drawn; a click, or putting it away, leaves the view as it was.
    let before = get(id, "renderer");
    let drag = |x: f64, y: f64| {
        aztek_view_mouse(id, 0, 1, 100.0, 50.0, 0, 1);
        aztek_view_mouse(id, 1, 0, x, y, 0, 1);
        aztek_view_mouse(id, 2, 1, x, y, 0, 0);
    };
    set(id, "haroldRegion", "\"draw\"");
    aztek_view_render(id);
    assert_eq!((get(id, "renderer"), aztek_view_harold(id)), (before.clone(), -1), "only asked for");
    drag(101.0, 51.0);
    assert_eq!((get(id, "renderer"), get(id, "haroldRegion")), (before.clone(), "null".into()), "a click");
    set(id, "haroldRegion", "\"draw\"");
    set(id, "haroldRegion", "\"stop\"");
    drag(160.0, 150.0);
    assert_eq!(get(id, "renderer"), before, "put away");
    set(id, "haroldRegion", "\"draw\"");
    drag(160.0, 150.0);
    assert_eq!(get(id, "renderer"), "\"harold\"");
    let region = get(id, "haroldRegion");
    assert_ne!(region, "null");
    assert_eq!(aztek_view_harold(id), 1, "it renders at once");
    // Asked for again with a region there: that one stays, not the whole view, until another is drawn.
    set(id, "haroldRegion", "\"draw\"");
    assert_eq!(get(id, "haroldRegion"), region);
    drag(101.0, 51.0);
    assert_eq!(get(id, "haroldRegion"), region, "nor does a click clear it");
    // Render Region stays on. A drag from inside the region moves it, kept whole in the view; one from outside draws another.
    let pixels = |id| -> Vec<f64> { serde_json::from_str::<Vec<f64>>(&get(id, "haroldRegion")).unwrap().iter().zip([W, H, W, H]).map(|(x, s)| (x * s as f64).round()).collect() };
    let pull = |a: (f64, f64), b: (f64, f64)| {
        aztek_view_mouse(id, 0, 1, a.0, a.1, 0, 1);
        aztek_view_mouse(id, 1, 0, b.0, b.1, 0, 1);
        aztek_view_mouse(id, 2, 1, b.0, b.1, 0, 0);
    };
    assert_eq!(pixels(id), [100.0, 50.0, 160.0, 150.0]);
    pull((120.0, 80.0), (140.0, 70.0));
    assert_eq!(pixels(id), [120.0, 40.0, 180.0, 140.0]);
    pull((130.0, 80.0), (0.0, 0.0));
    assert_eq!(pixels(id), [0.0, 0.0, 60.0, 100.0]);
    pull((100.0, 60.0), (200.0, 160.0));
    assert_eq!(pixels(id), [100.0, 60.0, 200.0, 160.0], "another");
    // 32 pixels a side, as far as the view goes.
    set(id, "haroldRegion", "\"expand\"");
    assert_eq!(pixels(id), [68.0, 28.0, 232.0, 192.0]);
    set(id, "haroldRegion", "\"expand\"");
    assert_eq!(pixels(id), [36.0, 0.0, 264.0, 200.0]);
    for _ in 0..3 {
        set(id, "haroldRegion", "\"shrink\"");
    }
    assert_eq!(pixels(id), [132.0, 96.0, 168.0, 104.0]);
    assert_eq!(get(id, "renderer"), "\"harold\"");
    // Nothing would be left: it is cleared, and he waits for another rather than render the whole view.
    set(id, "haroldRegion", "\"shrink\"");
    assert_eq!((get(id, "haroldRegion"), get(id, "renderer")), ("null".into(), before.clone()));
    pull((100.0, 50.0), (160.0, 150.0));
    assert_eq!((pixels(id), get(id, "renderer")), (vec![100.0, 50.0, 160.0, 150.0], "\"harold\"".into()));
    // With Render Region off, clearing it gives the whole view.
    set(id, "haroldRegion", "\"stop\"");
    set(id, "haroldRegion", "\"clear\"");
    assert_eq!((get(id, "haroldRegion"), get(id, "renderer")), ("null".into(), "\"harold\"".into()));
    // So does turning Render Region off.
    set(id, "haroldRegion", "\"draw\"");
    drag(160.0, 150.0);
    assert_ne!(get(id, "haroldRegion"), "null");
    set(id, "haroldRegion", "\"off\"");
    assert_eq!((get(id, "haroldRegion"), get(id, "renderer")), ("null".into(), "\"harold\"".into()));
    set(id, "haroldRegion", "null");
    set(id, "renderer", &before);
    aztek_view_render(id);
    mel("select -cl;");

    set(id, "renderer", "\"harold\"");
    assert_eq!(get(id, "renderer"), "\"harold\"");
    settle(id);
    let harold = capture(id, "harold");
    let differ = harold.iter().zip(&default).filter(|(a, b)| a != b).count();
    assert!(differ > harold.len() / 2, "Harold's picture shows: {differ} pixels differ");
    let centre = at(&harold, W / 2, H / 2);
    assert!(centre.iter().all(|&c| c > 20), "the sphere is lit: {centre:?}");
    // Where nothing is, Harold's background: black, not the view's grey.
    assert_eq!(at(&harold, W / 2 + 90, 12), [0, 0, 0]);
    // The grid, icons and manipulators lie over his picture, unless his option hides them.
    let hide = |on: bool| set(id, "haroldOptions", &format!("{{\"hideGizmos\": {on}}}"));
    hide(true);
    let bare = capture(id, "bare");
    assert!(bare != harold, "the light's icon is hidden");
    set(id, "grid", "true");
    set(id, "disp", "{\"highlight\": false}");
    mel("select -r pSphere1; setToolTo moveSuperContext;");
    assert!(capture(id, "bare_all") == bare, "and so are the grid and the manipulator");
    hide(false);
    let shown = capture(id, "gizmos");
    assert!(shown.iter().zip(&harold).filter(|(a, b)| a != b).count() > 200);
    set(id, "grid", "false");
    set(id, "disp", "{\"highlight\": true}");
    mel("select -cl; setToolTo selectSuperContext;");
    assert!(capture(id, "gizmos_off") == harold);

    // What is selected shows by its wireframe over his picture, as in the other renderers.
    let inside = |a: &[[u8; 3]], b: &[[u8; 3]]| (H / 2 - 17..H / 2 + 17).flat_map(|y| (W / 2 - 17..W / 2 + 17).map(move |x| (x, y))).filter(|&(x, y)| at(a, x, y) != at(b, x, y)).count();
    mel("select -r pSphere1; setToolTo selectSuperContext;");
    settle(id);
    let wired = capture(id, "selected_wire");
    assert!(inside(&wired, &harold) > 60, "the wireframe by default");
    // Outline Selection Highlighting: the sphere's outline, with nothing inside it, and nothing is rendered again.
    set(id, "disp", "{\"outlineHighlight\": true}");
    let selected = capture(id, "selected");
    let mut over = 0;
    for y in 0..H {
        for x in 0..W {
            let (a, b) = (at(&harold, x, y), at(&selected, x, y));
            if a != b {
                over += 1;
                assert!((x - W / 2).abs() < 110 && (y - H / 2).abs() < 95, "a guide away from the sphere at {x}, {y}");
            }
        }
    }
    assert!(over > 200, "the outline shows: {over} pixels");
    assert_eq!(inside(&selected, &harold), 0, "no wireframe");
    // Shown as a box it keeps its outline here, round the shape he renders; the other renderers show the box's lines.
    set(id, "disp", "{\"boundingBox\": true}");
    let boxed = capture(id, "selected_box");
    let rim: Vec<usize> = (0..harold.len()).filter(|&i| selected[i] != harold[i]).collect();
    let kept = rim.iter().filter(|&&i| boxed[i] == selected[i]).count();
    assert!(kept * 10 > rim.len() * 9, "the outline of a boxed shape: {kept} of {}", rim.len());
    set(id, "disp", "{\"boundingBox\": false}");
    assert!(capture(id, "selected_unboxed") == selected);
    // A group's child as well; components still show their mesh's wire.
    mel("group -n grp pSphere1; select -r grp;");
    settle(id);
    let grouped = capture(id, "grouped");
    let count = |a: &[[u8; 3]], b: &[[u8; 3]]| a.iter().zip(b).filter(|(a, b)| a != b).count();
    assert!(count(&grouped, &harold) > 200 && inside(&grouped, &harold) == 0, "{} {}", count(&grouped, &harold), inside(&grouped, &harold));
    mel("ungroup grp; select -r pSphere1.vtx[0:5];");
    settle(id);
    assert!(inside(&capture(id, "components"), &harold) > 60);
    // Off again, the wireframe is back, here and in Default.
    mel("selectMode -object; select -r pSphere1;");
    set(id, "disp", "{\"outlineHighlight\": false}");
    // (Compared on the sphere: his status line tells of another render.)
    assert_eq!(inside(&capture(id, "selected_wire_again"), &wired), 0);
    set(id, "renderer", "\"realtime\"");
    assert!(inside(&capture(id, "default_selected"), &default) > 60);
    set(id, "renderer", "\"harold\"");
    settle(id);

    // Render Region: a drag with Shift gives him a part of the view, and the rest is drawn as Default draws it.
    mel("select -cl;");
    let drawing = |id| serde_json::from_str::<serde_json::Value>(&get(id, "haroldState")).unwrap()["drawing"] == true;
    set(id, "haroldRegion", "\"draw\"");
    assert!(drawing(id));
    // While the whole view is rendering.
    set(id, "haroldAgain", "true");
    aztek_view_render(id);
    let draw = |mods| {
        aztek_view_mouse(id, 0, 1, 100.0, 50.0, mods, 1);
        aztek_view_mouse(id, 1, 0, 130.0, 100.0, mods, 1);
        aztek_view_mouse(id, 2, 1, 160.0, 150.0, mods, 0);
    };
    draw(1);
    let begun = capture(id, "region_begun");
    for (x, y) in [(175, 100), (180, 110), (40, 40), (250, 150)] {
        let (a, b) = (at(&begun, x, y), at(&default, x, y));
        assert!(a.iter().zip(b).all(|(p, q)| p.abs_diff(q) <= 2), "the old picture is gone at once, at {x}, {y}: {a:?} {b:?}");
    }
    assert!(drawing(id), "on until it is turned off");
    set(id, "haroldRegion", "\"stop\"");
    assert!(!drawing(id));
    let region: Vec<f64> = serde_json::from_str(&get(id, "haroldRegion")).unwrap();
    assert!(region.iter().zip([100.0 / 320.0, 0.25, 0.5, 0.75]).all(|(a, b)| (a - b).abs() < 1e-9), "{region:?}");
    settle(id);
    let part = capture(id, "region");
    let same = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 2);
    for (x, y) in [(150, 100), (140, 110), (110, 60)] {
        assert!(same(at(&part, x, y), at(&harold, x, y)), "Harold's inside, at {x}, {y}");
    }
    for (x, y) in [(175, 100), (180, 110), (40, 40), (250, 150)] {
        assert!(same(at(&part, x, y), at(&default, x, y)), "Default's outside, at {x}, {y}");
    }
    assert!(!same(at(&harold, 175, 100), at(&default, 175, 100)), "the two tell apart");
    // Turned off, the whole view is rendered again.
    set(id, "haroldRegion", "\"draw\"");
    set(id, "haroldRegion", "\"off\"");
    assert!(!drawing(id));
    settle(id);
    let whole = capture(id, "region_off");
    for (x, y) in [(150, 100), (175, 100), (180, 110)] {
        assert!(same(at(&whole, x, y), at(&harold, x, y)), "Harold's everywhere, at {x}, {y}");
    }
    // Drawn without Shift, his picture stays round it, from the start to the end.
    set(id, "haroldRegion", "\"draw\"");
    draw(0);
    let over = [capture(id, "over_begun"), { settle(id); capture(id, "over") }];
    for (x, y) in [(175, 100), (180, 110), (40, 40), (250, 150)] {
        assert!(over.iter().all(|o| same(at(o, x, y), at(&harold, x, y))), "the picture stays, at {x}, {y}");
    }
    assert!(same(at(&over[1], 150, 100), at(&harold, 150, 100)), "and the box is rendered");
    // Selection Mode: a click selects, as without Render Region, and the box stays.
    let kept = get(id, "haroldRegion");
    let click = || {
        for (kind, buttons) in [(1, 0), (0, 1), (2, 0)] {
            aztek_view_mouse(id, kind, (kind != 1) as i32, W as f64 / 2.0, H as f64 / 2.0, 0, buttons);
        }
    };
    let selected = || take(aztek_mel(c"ls -sl;".as_ptr()));
    click();
    assert!(!selected().contains("pSphere1"), "a click is the region's");
    set(id, "haroldRegion", "\"select\"");
    click();
    assert!(selected().contains("pSphere1"), "{}", selected());
    assert!(drawing(id) && get(id, "haroldRegion") == kept);
    mel("select -cl;");
    set(id, "haroldRegion", "\"draw\"");
    click();
    assert!(!selected().contains("pSphere1") && get(id, "haroldRegion") == kept, "the region's again");
    // Shift over the box draws another from nothing.
    draw(1);
    settle(id);
    let again = capture(id, "over_shift");
    assert!(same(at(&again, 175, 100), at(&default, 175, 100)) && same(at(&again, 150, 100), at(&harold, 150, 100)));
    // Started from a box, each one drawn after it is added to those before. Only the last one shows its frame.
    let add = |x0: f64, y0: f64, x1: f64, y1: f64| {
        aztek_view_mouse(id, 0, 1, x0, y0, 0, 1);
        aztek_view_mouse(id, 1, 0, x1, y1, 0, 1);
        aztek_view_mouse(id, 2, 1, x1, y1, 0, 0);
        settle(id);
    };
    add(170.0, 90.0, 190.0, 120.0);
    add(230.0, 130.0, 270.0, 170.0);
    let sum = capture(id, "added");
    for (x, y) in [(150, 100), (140, 110), (175, 100), (180, 110), (250, 150)] {
        assert!(same(at(&sum, x, y), at(&harold, x, y)), "each box stays, at {x}, {y}");
    }
    for (x, y) in [(40, 40), (205, 100), (250, 60)] {
        assert!(same(at(&sum, x, y), at(&default, x, y)), "Default's round them, at {x}, {y}");
    }
    assert!(!same(at(&harold, 250, 150), at(&default, 250, 150)) && !same(at(&harold, 205, 100), at(&default, 205, 100)));
    // Moved, the last one leaves its first place as it was.
    add(250.0, 150.0, 250.0, 60.0);
    let moved = capture(id, "added_moved");
    assert!(same(at(&moved, 250, 60), at(&harold, 250, 60)) && same(at(&moved, 250, 155), at(&default, 250, 155)) && same(at(&moved, 175, 100), at(&harold, 175, 100)));
    // Shrunk and expanded, what he rendered stays round the box, and Default's round that.
    aztek_view_mouse(id, 0, 1, 60.0, 20.0, 1, 1);
    aztek_view_mouse(id, 1, 0, 260.0, 180.0, 1, 1);
    aztek_view_mouse(id, 2, 1, 260.0, 180.0, 1, 0);
    settle(id);
    set(id, "haroldRegion", "\"shrink\"");
    assert_eq!(pixels(id), [92.0, 52.0, 228.0, 148.0]);
    for name in ["shrunk_begun", "shrunk"] {
        let px = capture(id, name);
        assert!(same(at(&px, 250, 150), at(&harold, 250, 150)) && same(at(&px, 40, 40), at(&default, 40, 40)), "{name}");
        settle(id);
    }
    assert!(same(at(&capture(id, "shrunk_over"), 150, 100), at(&harold, 150, 100)));
    for _ in 0..2 {
        set(id, "haroldRegion", "\"expand\"");
    }
    assert_eq!(pixels(id), [28.0, 0.0, 292.0, 200.0]);
    settle(id);
    let grown = capture(id, "grown");
    for (x, y) in [(40, 40), (150, 100), (250, 150)] {
        assert!(same(at(&grown, x, y), at(&harold, x, y)), "rendered where it grew, at {x}, {y}");
    }
    // A picture kept round a box goes with what it was of.
    set(id, "haroldRegion", "\"off\"");
    settle(id);
    set(id, "haroldRegion", "\"draw\"");
    draw(0);
    settle(id);
    assert!(same(at(&capture(id, "over_again"), 175, 100), at(&harold, 175, 100)));
    mel("move -r 0 0.01 0 pSphere1;");
    settle(id);
    assert!(same(at(&capture(id, "over_edited"), 40, 40), at(&default, 40, 40)) && !same(at(&harold, 40, 40), at(&default, 40, 40)));
    mel("undo;");
    set(id, "haroldRegion", "\"off\"");
    settle(id);
    // Test Resolution: the same place, a softer image.
    set(id, "haroldResolution", "50");
    settle(id);
    let half = capture(id, "half");
    assert!(half != harold && at(&half, W / 2, H / 2).iter().zip(at(&harold, W / 2, H / 2)).all(|(a, b)| a.abs_diff(b) < 25));
    set(id, "haroldResolution", "100");

    // Pause holds the picture whatever changes, going on takes the change up, and an option is this view's alone.
    let state = |id| serde_json::from_str::<serde_json::Value>(&get(id, "haroldState")).unwrap();
    settle(id);
    assert_eq!(state(id)["state"], "done");
    set(id, "haroldPause", "true");
    mel("setAttr pSphere1.visibility 0;");
    settle(id);
    assert!(at(&capture(id, "paused"), W / 2, H / 2)[0] > 20, "the picture stays");
    mel("setAttr pSphere1.visibility 1;");
    set(id, "haroldPause", "false");
    set(id, "haroldOptions", "{\"samples\": 1, \"displacement\": false}");
    settle(id);
    let st = state(id);
    assert_eq!((st["samples"].as_u64(), st["displacement"].as_bool(), st["subdivision"].as_bool()), (Some(1), Some(false), Some(true)));
    assert_eq!(st["before"], "realtime");

    // An edit shows.
    mel("select -cl; setAttr pSphere1.visibility 0;");
    settle(id);
    assert_eq!(at(&capture(id, "hidden"), W / 2, H / 2), [0, 0, 0]);

    // The red line a refused Render View render leaves, gone as Harold stops.
    let red = |px: &[[u8; 3]]| (0..H / 2).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| { let p = at(px, x, y); p[0] > 150 && p[1] < 90 && p[2] < 90 }).count();
    assert_eq!(red(&capture(id, "no_notice")), 0);
    set(id, "notice", "\"Viewport render needs to be stopped before rendering in RenderView\"");
    assert!(red(&capture(id, "notice")) > 100);
    set(id, "renderer", "\"viewport2\"");
    assert_eq!(red(&capture(id, "stopped")), 0);

    // Selection Highlighting off: a mesh, a curve, a joint, a light and a surface selected look as they do unselected.
    set(id, "disp", "{\"manipulators\": false}");
    mel("setAttr pSphere1.visibility 1; curve -d 1 -p -6 0 5 -p 6 1 5 -n crv; select -cl; joint -p 0 5 0 -n jnt; sphere -r 1 -n srf; move 6 0 0; select -cl;");
    let plain = capture(id, "unselected");
    for name in ["pSphere1", "crv", "jnt", "pointLight1", "srf"] {
        mel(&format!("select -r {name};"));
        assert!(capture(id, "lit") != plain, "{name} is highlighted");
        set(id, "disp", "{\"highlight\": false}");
        assert!(capture(id, "unlit") == plain, "{name} is not");
        set(id, "disp", "{\"highlight\": true}");
    }
    mel("select -cl;");

    // Outline Selection Highlighting off and on: on, Default and Legacy show what is selected by its rim, with no
    // wireframe. Components, and a shape drawn as a box, keep their lines.
    let disp = |id| serde_json::from_str::<serde_json::Value>(&get(id, "disp")).unwrap();
    assert_eq!(disp(id)["outlineHighlight"], false);
    for renderer in ["viewport2", "realtime"] {
        set(id, "renderer", &format!("\"{renderer}\""));
        mel("select -cl;");
        let plain = capture(id, "outline_none");
        mel("select -r pSphere1;");
        let wired = capture(id, "outline_off");
        assert!(inside(&wired, &plain) > 60, "{renderer}: the wireframe by default");
        set(id, "disp", "{\"outlineHighlight\": true}");
        let rim = capture(id, "outline_on");
        assert!(count(&rim, &plain) > 200 && inside(&rim, &plain) == 0, "{renderer}: {} {}", count(&rim, &plain), inside(&rim, &plain));
        mel("select -r srf;");
        assert!(count(&capture(id, "outline_surface"), &plain) > 20, "{renderer}: a surface too");
        set(id, "disp", "{\"highlight\": false}");
        assert!(capture(id, "outline_unlit") == plain, "{renderer}: nothing with Selection Highlighting off");
        set(id, "disp", "{\"highlight\": true}");
        mel("select -r pSphere1.vtx[0:5];");
        assert!(inside(&capture(id, "outline_components"), &plain) > 60, "{renderer}: components");
        mel("selectMode -object; select -r pSphere1;");
        set(id, "disp", "{\"boundingBox\": true}");
        let boxed = capture(id, "outline_box");
        set(id, "disp", "{\"outlineHighlight\": false}");
        assert!(capture(id, "box") == boxed, "{renderer}: a box is lit as before");
        set(id, "disp", "{\"boundingBox\": false}");
        assert!(capture(id, "outline_off_again") == wired, "{renderer}");
    }
    set(id, "renderer", "\"viewport2\"");
    mel("select -cl;");

    // Anti-aliasing off: the grid's lines, which smooth themselves, have hard edges as well.
    let shades = |id, name: &str| {
        mel("hide -all;");
        set(id, "grid", "false");
        let bare = capture(id, "no_grid");
        set(id, "grid", "true");
        let grid = capture(id, name);
        set(id, "grid", "false");
        mel("showHidden -all;");
        grid.iter().zip(&bare).filter(|(a, b)| a != b).map(|(a, _)| *a).collect::<std::collections::HashSet<_>>().len()
    };
    let started = disp(id)["samples"].clone();
    set(id, "samples", "1");
    assert_eq!(disp(id)["samples"], 1);
    let hard = shades(id, "grid_hard");
    set(id, "samples", "4");
    if disp(id)["samples"] != 1 {
        let soft = shades(id, "grid_soft");
        assert!(soft > 5 * hard, "{hard} shades with anti-aliasing off, {soft} with it on");
    }
    set(id, "samples", &started.to_string());

    // The Lighting menu while he renders: lights and shadows of his own, apart from those the view is drawn with.
    let drawn = get(id, "disp");
    set(id, "renderer", "\"harold\"");
    let lighting = |id| ["defaultLight", "selectedLights", "shadows"].map(|k| state(id)[k].as_bool().unwrap());
    assert_eq!(lighting(id), [true, false, true]);
    settle(id);
    assert!(at(&capture(id, "all_lights"), W / 2, H / 2) != [0, 0, 0]);
    // Saved with nothing behind the sphere, the picture is clear there; with a sky dome in sight it is opaque.
    let saved = |id, name: &str| {
        let path = std::env::temp_dir().join(format!("aztek_saved_{}_{name}.png", std::process::id()));
        let file = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        let said = aztek_view_harold_save(id, file.as_ptr(), c"{}".as_ptr());
        assert!(!said.is_null());
        aztek_free(said);
        let image = image::open(&path).unwrap().to_rgba8();
        std::fs::remove_file(&path).unwrap();
        (image.get_pixel(1, 1).0, image.get_pixel(image.width() / 2, image.height() / 2).0[3])
    };
    assert_eq!(saved(id, "open"), ([0; 4], 255));
    mel("shadingNode -asLight -n sky aiSkyDomeLight; select -cl;");
    settle(id);
    assert_eq!(saved(id, "dome").0[3], 255);
    mel("delete sky; select -cl;");
    settle(id);
    set(id, "haroldOptions", r#"{"selectedLights": true, "shadows": false}"#);
    assert_eq!(lighting(id), [true, true, false]);
    settle(id);
    assert_eq!(at(&capture(id, "no_light_selected"), W / 2, H / 2), [0, 0, 0]);
    mel("select -r pointLight1;");
    settle(id);
    assert!(at(&capture(id, "light_selected"), W / 2, H / 2) != [0, 0, 0]);
    mel("select -cl;");
    set(id, "haroldOptions", r#"{"selectedLights": false, "shadows": true}"#);
    assert_eq!(get(id, "disp"), drawn);

    // Another view takes him, and the first goes back to the renderer it had.
    let other = view(1.0);
    assert_ne!(other, 0);
    set(other, "renderer", "\"harold\"");
    assert_eq!((get(id, "renderer").as_str(), get(other, "renderer").as_str()), ("\"viewport2\"", "\"harold\""));
    assert_eq!(aztek_view_harold(id), -1);
    settle(other);
    aztek_view_render(id);
    // On a screen of two pixels to one, 32 of the window's are 64 of the view's.
    let dense = view(2.0);
    assert_ne!(dense, 0);
    aztek_view_render(dense);
    set(dense, "haroldRegion", "[0.4, 0.4, 0.6, 0.6]");
    set(dense, "haroldRegion", "\"expand\"");
    assert_eq!(pixels(dense), [64.0, 16.0, 256.0, 184.0]);
    aztek_view_destroy(dense);
    aztek_view_destroy(other);
    displacement_preview(id);
    aztek_view_destroy(id);
}

/// Displacement Preview: the surface displaced in the view alone, finer with more cuts, and as it was when off.
fn displacement_preview(id: i32) {
    mel("file -f -new; polySphere -r 4 -sx 24 -sy 16; sets -renderable true -noSurfaceShader true -empty -name sg; sets -e -forceElement sg pSphere1; shadingNode -asTexture -name map checker;");
    // An even grid of UVs smooths to itself: a band of them is moved about, across the checker's squares.
    mel("for ($i = 100; $i < 300; $i++) polyEditUV -relative true -u (0.03 * sin($i * 2.3)) -v (0.03 * cos($i * 3.7)) (\"pSphere1.map[\" + $i + \"]\");");
    mel("aztekConnectDisplacement -source map.outColorR -destination \"sg.displacementShader\"; setAttr displacementShader1.scale 1.5; select -cl; file -modified 0;");
    let asked = |text: &str| {
        let c = CString::new(text).unwrap();
        take(aztek_mel(c.as_ptr()))
    };
    let (changed, faces) = (asked("file -q -modified;"), asked("polyEvaluate -f pSphere1;"));
    let differ = |a: &[[u8; 3]], b: &[[u8; 3]]| a.iter().zip(b).filter(|(p, q)| p != q).count();
    // Legacy doesn't show it.
    set(id, "renderer", "\"viewport2\"");
    let legacy = capture(id, "displace_legacy");
    set(id, "disp", r#"{"displacement": true}"#);
    assert!(capture(id, "displace_legacy_on") == legacy);
    set(id, "disp", r#"{"displacement": false}"#);
    set(id, "renderer", "\"realtime\"");
    let flat = capture(id, "displace_off");
    set(id, "disp", r#"{"displacement": true, "displacementCuts": 0}"#);
    let coarse = capture(id, "displace_0");
    set(id, "disp", r#"{"displacementCuts": 6}"#);
    let fine = capture(id, "displace_6");
    assert!(differ(&flat, &coarse) > 500, "{}", differ(&flat, &coarse));
    assert!(differ(&coarse, &fine) > 500, "{}", differ(&coarse, &fine));
    assert!(get(id, "disp").contains("\"displacementCuts\":6"));
    // Display Wireframe: over the displaced mesh alone, whatever is selected.
    set(id, "disp", r#"{"displacementWire": true}"#);
    assert!(differ(&fine, &capture(id, "displace_wire")) > 500);
    set(id, "disp", r#"{"displacement": false}"#);
    assert!(capture(id, "displace_wire_no_displacement") == flat);
    set(id, "disp", r#"{"displacement": true, "displacementWire": false}"#);
    assert!(capture(id, "displace_wire_hidden") == fine);
    // A smoothed surface, and its UVs smoothed with it.
    set(id, "disp", r#"{"displacementSmooth": true}"#);
    let smooth = capture(id, "displace_smooth");
    assert!(differ(&fine, &smooth) > 100, "{}", differ(&fine, &smooth));
    set(id, "disp", r#"{"displacementSmoothUvs": true}"#);
    assert!(capture(id, "displace_smooth_uvs") != smooth);
    set(id, "disp", r#"{"displacementSmooth": false, "displacementSmoothUvs": false}"#);
    assert!(capture(id, "displace_flat_again") == fine);
    // Lifted off itself by one height everywhere, nothing of the mesh is left where it was: not its surface, its wire or
    // its points. What a selection draws inside the lifted outline is hidden behind it.
    mel("disconnectAttr map.outColorR displacementShader1.displacement;");
    mel("setAttr displacementShader1.displacement 1; setAttr displacementShader1.scale -3.5; select -r pSphere1;");
    set(id, "disp", r#"{"displacement": false}"#);
    let there = capture(id, "displace_wire_off");
    set(id, "disp", r#"{"displacement": true}"#);
    let gone = capture(id, "displace_wire_on");
    // The sphere is an eighth of its size: round its old outline there is only the background, as in a corner.
    let corner = at(&gone, 4, 4);
    // Counted round the sphere, clear of the view cube, the axes and the camera's name.
    let lit = |px: &[[u8; 3]]| (40..160).flat_map(|y| (90..210).map(move |x| (x, y))).filter(|&(x, y)| at(px, x, y) != corner).count();
    assert!(lit(&gone) * 4 < lit(&there), "{} of {}", lit(&gone), lit(&there));
    mel("undo; undo; undo; undo;");
    mel("select -cl;");
    assert!(capture(id, "displace_wire_undone") == fine);
    // A change of scale shows at once, and the wire, a selection and the other passes draw over it.
    mel("setAttr displacementShader1.scale 0.5;");
    assert!(differ(&fine, &capture(id, "displace_scaled")) > 500);
    mel("setAttr displacementShader1.scale 1.5; select -r pSphere1.f[20:60];");
    capture(id, "displace_faces");
    mel("select -cl; file -modified 0;");
    assert!(capture(id, "displace_again") == fine);
    // The mesh deforms under it.
    mel("move -r 0 1 0 pSphere1.vtx[100:200];");
    assert!(capture(id, "displace_deformed") != fine);
    mel("undo; select -cl; file -modified 0;");
    assert!(capture(id, "displace_undone") == fine);
    set(id, "disp", r#"{"displacement": false}"#);
    assert!(capture(id, "displace_back") == flat);
    assert_eq!((asked("file -q -modified;"), asked("polyEvaluate -f pSphere1;")), (changed, faces), "the scene is not changed");
}
