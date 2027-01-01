//! System, query and reference commands: flags, modes and return values from the reference's documentation.

use aztek_scene::Session;
use serde_json::{json, Value};

fn run(s: &mut Session, name: &str, call: Value) -> Value {
    s.run(name, call).unwrap_or_else(|e| panic!("{name}: {e}"))
}
fn get(s: &mut Session, plug: &str) -> Value {
    run(s, "getAttr", json!({"args": [plug]}))
}
fn close(v: &Value, want: f64) {
    assert!((v.as_f64().unwrap_or_else(|| panic!("{v}")) - want).abs() < 1e-6, "got {v}, wanted {want}");
}
fn close3(v: &Value, want: [f64; 3]) {
    for i in 0..3 {
        assert!((v[i].as_f64().unwrap() - want[i]).abs() < 1e-5, "got {v}, wanted {want:?}");
    }
}
fn temp(name: &str) -> String {
    let d = std::env::temp_dir().join(format!("aztek_audit_{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    // Forward slashes, as the reference writes a reference's path on every system.
    d.join(name).to_string_lossy().replace('\\', "/")
}

#[test]
fn up_axis() {
    let mut s = Session::new();
    aztek_scene::cameras::make_defaults(&mut s.graph);
    assert_eq!(run(&mut s, "upAxis", json!({"q": true, "ax": true})), "y");
    // Without -rv the cameras stay where they are.
    run(&mut s, "upAxis", json!({"ax": "z"}));
    assert_eq!(run(&mut s, "upAxis", json!({"q": true, "ax": true})), "z");
    close3(&get(&mut s, "persp.translate"), [28.0, 21.0, 28.0]);
    run(&mut s, "upAxis", json!({"ax": "y"}));
    // -rv turns them with the world: persp's Y height becomes Z, the side camera stays on X.
    run(&mut s, "upAxis", json!({"ax": "z", "rv": true}));
    close3(&get(&mut s, "persp.translate"), [28.0, -28.0, 21.0]);
    close3(&get(&mut s, "top.translate"), [0.0, 0.0, 1000.1]);
    close3(&get(&mut s, "top.rotate"), [0.0, 0.0, 0.0]);
    close3(&get(&mut s, "front.translate"), [0.0, -1000.1, 0.0]);
    close3(&get(&mut s, "front.rotate"), [90.0, 0.0, 0.0]);
    close3(&get(&mut s, "side.rotate"), [90.0, 0.0, 90.0]);
    run(&mut s, "upAxis", json!({"ax": "y", "rv": true}));
    close3(&get(&mut s, "persp.translate"), [28.0, 21.0, 28.0]);
    close3(&get(&mut s, "top.rotate"), [-90.0, 0.0, 0.0]);
    assert!(s.run("upAxis", json!({"ax": "x"})).is_err());
}

#[test]
fn up_axis_saves() {
    let mut s = Session::new();
    aztek_scene::cameras::make_defaults(&mut s.graph);
    run(&mut s, "upAxis", json!({"ax": "z", "rv": true}));
    run(&mut s, "polyCube", json!({}));
    let path = temp("zup.ma");
    run(&mut s, "file", json!({"args": [path.clone()], "save": true}));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("upAxisScriptNode"));
    // Opened in a Y up session, the file switches it to Z up, as its script node does, and the default cameras are
    // the Z up ones. The script node isn't kept as a node: saving writes it again.
    run(&mut s, "upAxis", json!({"ax": "y", "rv": true}));
    let mut t = Session::new();
    aztek_scene::cameras::make_defaults(&mut t.graph);
    run(&mut t, "file", json!({"args": [path.clone()], "open": true, "force": true}));
    assert_eq!(run(&mut t, "upAxis", json!({"q": true, "ax": true})), "z");
    close3(&get(&mut t, "top.translate"), [0.0, 0.0, 1000.1]);
    close3(&get(&mut t, "top.rotate"), [0.0, 0.0, 0.0]);
    close3(&get(&mut t, "persp.translate"), [28.0, -28.0, 21.0]);
    assert!(run(&mut t, "ls", json!({"type": "script"})).as_array().unwrap().is_empty());
    run(&mut t, "file", json!({"args": [path.clone()], "save": true}));
    assert_eq!(std::fs::read_to_string(&path).unwrap().matches("upAxisScriptNode").count(), 1);
    // A new scene keeps the preference, with Z up cameras.
    run(&mut t, "newScene", json!({}));
    aztek_scene::cameras::make_defaults(&mut t.graph);
    assert_eq!(run(&mut t, "upAxis", json!({"q": true, "ax": true})), "z");
    close3(&get(&mut t, "front.rotate"), [90.0, 0.0, 0.0]);
    // A Y up scene saved now has no script node and leaves a Z up session as it is.
    run(&mut t, "upAxis", json!({"ax": "y", "rv": true}));
    let flat = temp("yup.ma");
    run(&mut t, "file", json!({"args": [flat.clone()], "save": true}));
    assert!(!std::fs::read_to_string(&flat).unwrap().contains("upAxisScriptNode"));
    run(&mut t, "upAxis", json!({"ax": "z", "rv": true}));
    run(&mut t, "file", json!({"args": [flat], "open": true, "force": true}));
    assert_eq!(run(&mut t, "upAxis", json!({"q": true, "ax": true})), "z");
    run(&mut t, "upAxis", json!({"ax": "y"}));
}

#[test]
fn convert_unit() {
    let mut s = Session::new();
    assert_eq!(run(&mut s, "convertUnit", json!({"args": ["1"], "fromUnit": "inch", "toUnit": "cm"})), "2.54cm");
    assert_eq!(run(&mut s, "convertUnit", json!({"args": ["2m"], "toUnit": "cm"})), "200cm");
    assert_eq!(run(&mut s, "convertUnit", json!({"args": ["180"], "f": "deg", "t": "rad"})), "3.141593rad");
    assert!(s.run("convertUnit", json!({"args": ["1"], "f": "cm", "t": "deg"})).is_err());
}

#[test]
fn copy_attr() {
    let mut s = Session::new();
    run(&mut s, "polyCube", json!({"name": "a"}));
    run(&mut s, "polyCube", json!({"name": "b"}));
    run(&mut s, "setAttr", json!({"args": ["a.tx", 3.0]}));
    run(&mut s, "setAttr", json!({"args": ["a.ty", 4.0]}));
    run(&mut s, "copyAttr", json!({"args": ["a", "b"], "v": true, "at": ["translate"]}));
    close(&get(&mut s, "b.tx"), 3.0);
    close(&get(&mut s, "b.ty"), 4.0);
    run(&mut s, "undo", json!({}));
    close(&get(&mut s, "b.tx"), 0.0);
    // In-connections move unless told to stay.
    run(&mut s, "polyCube", json!({"name": "c"}));
    run(&mut s, "connectAttr", json!({"args": ["c.rx", "a.sx"]}));
    run(&mut s, "copyAttr", json!({"args": ["a", "b"], "ic": true, "at": ["scale"]}));
    // An angle driving a plain number goes through a conversion node, as in the reference.
    assert_eq!(run(&mut s, "connectionInfo", json!({"args": ["b.sx"], "sfd": true})), "unitConversion1.output");
    assert_eq!(run(&mut s, "connectionInfo", json!({"args": ["a.sx"], "sfd": true})), "");
}

#[test]
fn cycle_check() {
    let mut s = Session::new();
    assert_eq!(run(&mut s, "cycleCheck", json!({"q": true})), false);
    run(&mut s, "cycleCheck", json!({"evaluation": true}));
    assert_eq!(run(&mut s, "cycleCheck", json!({"q": true})), true);
    run(&mut s, "polyCube", json!({"name": "a"}));
    run(&mut s, "createNode", json!({"args": ["multiplyDivide"], "name": "m"}));
    run(&mut s, "connectAttr", json!({"args": ["a.tx", "m.input1X"]}));
    assert_eq!(run(&mut s, "cycleCheck", json!({"all": true})), false);
    // tx -> md -> ty is no cycle: a plug's dependency, not the node's.
    run(&mut s, "connectAttr", json!({"args": ["m.outputX", "a.ty"]}));
    assert_eq!(run(&mut s, "cycleCheck", json!({"all": true})), false);
}

#[test]
fn evaluation_settings() {
    let mut s = Session::new();
    assert_eq!(run(&mut s, "evaluationManager", json!({"q": true, "mode": true, "queried": ["mode"]})), json!(["off"]));
    run(&mut s, "evaluationManager", json!({"mode": "parallel"}));
    assert_eq!(run(&mut s, "evaluationManager", json!({"q": true, "queried": ["mode"]})), json!(["parallel"]));
    run(&mut s, "threadCount", json!({"n": 3}));
    assert_eq!(run(&mut s, "threadCount", json!({"q": true, "queried": ["numberOfThreads"]})), 3);
    close(&run(&mut s, "dgtimer", json!({"q": true})), 0.0);
}

#[test]
fn display_colors_and_prefs() {
    let mut s = Session::new();
    assert_eq!(run(&mut s, "displayColor", json!({"args": ["lead", 4]})), Value::Null);
    assert_eq!(run(&mut s, "displayColor", json!({"args": ["lead"], "q": true})), 4);
    run(&mut s, "displayColor", json!({"args": ["lead", 6], "active": true}));
    assert_eq!(run(&mut s, "displayColor", json!({"args": ["lead"], "q": true, "active": true})), 6);
    assert_eq!(run(&mut s, "displayColor", json!({"args": ["lead"], "q": true})), 4);
    assert!(s.run("displayColor", json!({"args": ["noSuch", 1]})).is_err());
    run(&mut s, "displayRGBColor", json!({"args": ["background", 0.1, 0.2, 0.3]}));
    close3(&run(&mut s, "displayRGBColor", json!({"args": ["background"], "q": true})), [0.1, 0.2, 0.3]);
    close3(&run(&mut s, "colorIndex", json!({"args": [13], "q": true})), [1.0, 0.0, 0.0]);
    run(&mut s, "colorIndex", json!({"args": [13, 0.5, 0.5, 0.5]}));
    close3(&run(&mut s, "colorIndex", json!({"args": [13], "q": true})), [0.5, 0.5, 0.5]);
    assert_eq!(run(&mut s, "displayPref", json!({"q": true, "queried": ["materialLoadingMode"]})), "immediate");
    run(&mut s, "displayPref", json!({"wsa": "reduced"}));
    assert_eq!(run(&mut s, "displayPref", json!({"q": true, "queried": ["wireframeOnShadedActive"]})), "reduced");
    assert_eq!(run(&mut s, "selectPriority", json!({"q": true, "queried": ["controlVertex"]})), 5);
    run(&mut s, "selectPriority", json!({"cv": 7}));
    assert_eq!(run(&mut s, "selectPriority", json!({"q": true, "queried": ["controlVertex"]})), 7);
    run(&mut s, "polyCube", json!({"name": "a"}));
    run(&mut s, "displaySurface", json!({"args": ["a"], "x": true}));
    assert_eq!(run(&mut s, "displaySurface", json!({"args": ["a"], "q": true, "queried": ["xRay"]})), json!([true]));
    
}

#[test]
fn attribute_names() {
    let mut s = Session::new();
    run(&mut s, "polyCube", json!({"name": "a"}));
    assert_eq!(run(&mut s, "attributeName", json!({"args": ["a.tx"], "n": true})), "Translate X");
    assert_eq!(run(&mut s, "attributeName", json!({"args": ["a.tx"], "l": true})), "translateX");
    assert_eq!(run(&mut s, "attributeName", json!({"args": ["a.translateX"], "s": true})), "tx");
    let all = run(&mut s, "attributeInfo", json!({"args": ["a"], "bool": true}));
    assert!(all.as_array().unwrap().iter().any(|x| x == "visibility"));
    assert!(!all.as_array().unwrap().iter().any(|x| x == "translate"));
    assert_eq!(run(&mut s, "encodeString", json!({"args": ["a\"b\\c\nd"]})), "a\\\"b\\\\c\\nd");
    assert_eq!(run(&mut s, "isTrue", json!({"args": ["SomethingSelected"]})), true);
    assert_eq!(run(&mut s, "isDirty", json!({"args": ["a.tx"]})).is_boolean(), true);
    assert_eq!(run(&mut s, "selectedNodes", json!({})), json!(["|a"]));
    let u = run(&mut s, "listNodeTypes", json!({"args": ["utility/general"]}));
    assert!(u.as_array().unwrap().iter().any(|x| x == "multiplyDivide"));
}

#[test]
fn object_center_and_compare() {
    let mut s = Session::new();
    run(&mut s, "polyCube", json!({"name": "a", "w": 2.0}));
    run(&mut s, "setAttr", json!({"args": ["a.tx", 5.0]}));
    close3(&run(&mut s, "objectCenter", json!({"args": ["a"]})), [5.0, 0.0, 0.0]);
    close(&run(&mut s, "objectCenter", json!({"args": ["a"], "x": true})), 5.0);
    close3(&run(&mut s, "objectCenter", json!({"args": ["a"], "l": true})), [0.0, 0.0, 0.0]);
    run(&mut s, "polyCube", json!({"name": "b"}));
    assert_eq!(run(&mut s, "transformCompare", json!({"args": ["a", "b"]})), 1);
    run(&mut s, "setAttr", json!({"args": ["b.tx", 5.0]}));
    assert_eq!(run(&mut s, "transformCompare", json!({"args": ["a", "b"]})), 0);
}

#[test]
fn closest_point_uv() {
    let mut s = Session::new();
    run(&mut s, "polyPlane", json!({"name": "p", "w": 2.0, "h": 2.0, "sx": 1, "sy": 1}));
    let n = run(&mut s, "closestPointOnMesh", json!({"args": ["p"], "ip": [0.5, 3.0, 0.5]}));
    let n = n.as_str().unwrap().to_string();
    close3(&get(&mut s, &format!("{n}.position")), [0.5, 0.0, 0.5]);
    // A plane's UVs run 0 to 1 across it.
    close(&get(&mut s, &format!("{n}.parameterU")), 0.75);
    let v = get(&mut s, &format!("{n}.parameterV")).as_f64().unwrap();
    assert!((v - 0.25).abs() < 1e-6 || (v - 0.75).abs() < 1e-6, "{v}");
}

#[test]
fn locked_nodes() {
    let mut s = Session::new();
    run(&mut s, "polyCube", json!({"name": "a"}));
    assert_eq!(run(&mut s, "lockNode", json!({"args": ["a"], "q": true, "queried": ["lock"]})), json!([false]));
    run(&mut s, "lockNode", json!({"args": ["a"], "l": true}));
    assert_eq!(run(&mut s, "lockNode", json!({"args": ["a"], "q": true})), json!([true]));
    assert!(s.run("delete", json!({"args": ["a"]})).is_err());
    assert!(s.run("rename", json!({"args": ["a", "b"]})).is_err());
    // Saved as .ma. A .mb file leaves node locks out, with a warning: see PARITY.md.
    for ext in ["ma"] {
        let path = temp(&format!("locked.{ext}"));
        run(&mut s, "file", json!({"args": [path.clone()], "save": true}));
        let mut t = Session::new();
        run(&mut t, "file", json!({"args": [path], "open": true}));
        assert_eq!(run(&mut t, "lockNode", json!({"args": ["a"], "q": true})), json!([true]), "{ext}");
    }
    run(&mut s, "undo", json!({}));
    run(&mut s, "lockNode", json!({"args": ["a"], "l": false}));
    run(&mut s, "rename", json!({"args": ["a", "b"]}));
}

fn cube_file(ext: &str) -> String {
    let mut s = Session::new();
    run(&mut s, "polyCube", json!({"name": "box"}));
    run(&mut s, "spaceLocator", json!({"name": "loc"}));
    // Tests run in parallel: each its own file, or one reads what another is rewriting.
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = temp(&format!("ref_source_{n}.{ext}"));
    run(&mut s, "file", json!({"args": [path.clone()], "save": true}));
    path
}

#[test]
fn reference_in_and_out() {
    for ext in ["ma", "mb"] {
        let path = cube_file(ext);
        let mut s = Session::new();
        assert_eq!(run(&mut s, "file", json!({"args": [path.clone()], "r": true, "ns": "x"})), json!(path));
        assert_eq!(run(&mut s, "objExists", json!({"args": ["x:box"]})), true);
        assert_eq!(run(&mut s, "referenceQuery", json!({"args": ["x:box"], "inr": true})), true);
        assert_eq!(run(&mut s, "referenceQuery", json!({"args": ["x:box"], "f": true})), json!(path));
        assert_eq!(run(&mut s, "referenceQuery", json!({"args": ["x:box"], "ns": true})), ":x");
        assert_eq!(run(&mut s, "referenceQuery", json!({"args": ["x:box"], "rfn": true})), "xRN");
        let nodes = run(&mut s, "referenceQuery", json!({"args": ["xRN"], "n": true}));
        assert!(nodes.as_array().unwrap().iter().any(|x| x == "x:box"), "{nodes}");
        assert_eq!(run(&mut s, "file", json!({"q": true, "r": true, "queried": ["reference"]})), json!([path.clone()]));
        // Referenced nodes can't go by themselves.
        assert!(s.run("delete", json!({"args": ["x:box"]})).is_err());
        assert!(s.run("rename", json!({"args": ["x:box", "y"]})).is_err());
        run(&mut s, "polyCube", json!({"name": "own"}));
        assert_eq!(run(&mut s, "referenceQuery", json!({"args": ["own"], "inr": true})), false);

        // Unload takes it away and keeps the edit; load puts both back.
        run(&mut s, "setAttr", json!({"args": ["x:box.tx", 7.0]}));
        run(&mut s, "file", json!({"ur": "xRN"}));
        assert_eq!(run(&mut s, "objExists", json!({"args": ["x:box"]})), false);
        assert_eq!(run(&mut s, "referenceQuery", json!({"args": ["xRN"], "il": true})), false);
        run(&mut s, "file", json!({"lr": "xRN"}));
        close(&get(&mut s, "x:box.tx"), 7.0);
        assert_eq!(run(&mut s, "referenceQuery", json!({"args": ["xRN"], "il": true})), true);

        run(&mut s, "file", json!({"args": [path.clone()], "rr": true}));
        assert_eq!(run(&mut s, "objExists", json!({"args": ["x:box"]})), false);
        assert_eq!(run(&mut s, "objExists", json!({"args": ["xRN"]})), false);
        assert_eq!(run(&mut s, "file", json!({"q": true, "r": true, "queried": ["reference"]})), json!([]));
    }
}

#[test]
fn second_reference_gets_a_copy_number() {
    let path = cube_file("ma");
    let mut s = Session::new();
    run(&mut s, "file", json!({"args": [path.clone()], "r": true, "ns": "a"}));
    let second = run(&mut s, "file", json!({"args": [path.clone()], "r": true, "ns": "a"}));
    assert_eq!(second, json!(format!("{path}{{1}}")));
    assert_eq!(run(&mut s, "objExists", json!({"args": ["a1:box"]})), true);
    assert_eq!(run(&mut s, "referenceQuery", json!({"args": ["a1:box"], "f": true})), second);
    assert_eq!(run(&mut s, "referenceQuery", json!({"args": ["a1:box"], "f": true, "wcn": true})), json!(path));
}

#[test]
fn saved_as_the_reference_with_its_edits() {
    for (src, dst) in [("ma", "ma"), ("mb", "mb"), ("ma", "mb")] {
        let path = cube_file(src);
        let mut s = Session::new();
        run(&mut s, "file", json!({"args": [path.clone()], "r": true, "ns": "x"}));
        run(&mut s, "polyCube", json!({"name": "own"}));
        run(&mut s, "setAttr", json!({"args": ["x:box.tx", 2.5]}));
        run(&mut s, "connectAttr", json!({"args": ["x:box.ry", "own.ty"]}));
        let scene = temp(&format!("main_{src}_{dst}.{dst}"));
        run(&mut s, "file", json!({"args": [scene.clone()], "save": true}));
        let text = String::from_utf8_lossy(&std::fs::read(&scene).unwrap()).into_owned();
        assert!(!text.contains("createNode transform -n \"x:box\""), "the contents stay out");
        assert!(text.contains(&path));
        let mut t = Session::new();
        run(&mut t, "file", json!({"args": [scene], "open": true}));
        assert_eq!(run(&mut t, "referenceQuery", json!({"args": ["x:box"], "inr": true})), true, "{src} {dst}");
        close(&get(&mut t, "x:box.tx"), 2.5);
        run(&mut t, "setAttr", json!({"args": ["x:box.ry", 11.0]}));
        close(&get(&mut t, "own.ty"), 11.0);
        assert_eq!(run(&mut t, "objExists", json!({"args": ["own"]})), true);
    }
}

#[test]
fn instances_survive_ma() {
    let mut s = Session::new();
    run(&mut s, "polyCube", json!({"name": "a"}));
    let made = run(&mut s, "instance", json!({"args": ["a"], "name": "b"}));
    assert_eq!(made, json!(["b"]));
    run(&mut s, "setAttr", json!({"args": ["b.tx", 4.0]}));
    let path = temp("instance.ma");
    run(&mut s, "file", json!({"args": [path.clone()], "save": true}));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("parent -s -nc -r -add"), "{text}");
    let mut t = Session::new();
    run(&mut t, "file", json!({"args": [path], "open": true}));
    assert_eq!(run(&mut t, "instanceInfo", json!({"args": ["b"]}))["kind"], "instance");
    close(&get(&mut t, "b.tx"), 4.0);
    assert_eq!(run(&mut t, "polyEvaluate", json!({"args": ["b"], "v": true})), 8);
}

/// Every mesh's shading groups by path: the group, and the faces when it holds only some.
fn shading_of(s: &mut Session, path: &str) -> Vec<(String, Option<Vec<u32>>)> {
    let id = s.graph.find(path).unwrap().unwrap_or_else(|| panic!("no {path}"));
    let mut v: Vec<_> = aztek_scene::shading::membership_of(&s.graph, id).into_iter().map(|(sg, f)| (s.graph.path(sg), f)).collect();
    v.sort();
    v
}

/// A cube and three instances: one with the cube's group, one with another, one with two by face.
fn shaded_instances() -> Session {
    let mut s = Session::new();
    run(&mut s, "polyCube", json!({"name": "a"}));
    for sg in ["redSG", "blueSG"] {
        run(&mut s, "sets", json!({"name": sg, "renderable": true, "noSurfaceShader": true, "empty": true}));
    }
    run(&mut s, "sets", json!({"args": ["a"], "edit": true, "forceElement": "redSG"}));
    for name in ["b", "c", "d"] {
        run(&mut s, "instance", json!({"args": ["a"], "name": name}));
    }
    run(&mut s, "sets", json!({"args": ["b"], "edit": true, "forceElement": "redSG"}));
    run(&mut s, "sets", json!({"args": ["c"], "edit": true, "forceElement": "blueSG"}));
    run(&mut s, "sets", json!({"args": ["d"], "edit": true, "forceElement": "redSG"}));
    run(&mut s, "sets", json!({"args": ["d.f[1:2]"], "edit": true, "forceElement": "blueSG"}));
    s
}

#[test]
fn instances_keep_their_own_shading() {
    let mut s = shaded_instances();
    let names = ["a", "b", "c", "d"];
    let shape = |s: &mut Session, n: &str| {
        let t = s.graph.find(n).unwrap().unwrap();
        let c = s.graph.children(t)[0];
        s.graph.full_path(c)
    };
    let want: Vec<_> = names.iter().map(|n| { let p = shape(&mut s, n); shading_of(&mut s, &p) }).collect();
    assert_eq!(want[2], [("blueSG".to_string(), None)]);
    assert_eq!(want[3].len(), 2, "{:?}", want[3]);
    let path = temp("instance_shading.ma");
    run(&mut s, "file", json!({"args": [path.clone()], "save": true}));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(".iog[3].og[0].gcl\" -type \"componentList\""), "{text}");
    // Twice, so that what was read is written as well.
    for round in 0..2 {
        let mut t = Session::new();
        run(&mut t, "file", json!({"args": [path.clone()], "open": true}));
        for (n, want) in names.iter().zip(&want) {
            let p = shape(&mut t, n);
            assert_eq!(shading_of(&mut t, &p), *want, "{n}, round {round}\n{text}");
        }
        run(&mut t, "file", json!({"args": [path.clone()], "save": true}));
    }
}

#[test]
fn instances_in_older_files_take_their_sources_shading() {
    let mut s = shaded_instances();
    let path = temp("instance_old.ma");
    run(&mut s, "file", json!({"args": [path.clone()], "save": true}));
    // As Aztek wrote it before: nothing about the instances but the line that makes them.
    let old: String = std::fs::read_to_string(&path).unwrap().lines().filter(|l| !["|b|", "|c|", "|d|", ".iog["].iter().any(|x| l.contains(x))).map(|l| format!("{l}\n")).collect();
    assert!(old.contains("parent -s -nc -r -add"));
    std::fs::write(&path, old).unwrap();
    let mut t = Session::new();
    run(&mut t, "file", json!({"args": [path], "open": true}));
    for n in ["a", "b", "c", "d"] {
        let id = t.graph.find(n).unwrap().unwrap();
        let p = t.graph.full_path(t.graph.children(id)[0]);
        assert_eq!(shading_of(&mut t, &p), [("redSG".to_string(), None)], "{n}");
    }
}

#[test]
fn faces_of_an_instance_from_the_reference() {
    // The reference keeps every instance's faces on the one shape, by the instance's index.
    let mut s = shaded_instances();
    let path = temp("instance_ref.ma");
    run(&mut s, "file", json!({"args": [path.clone()], "save": true}));
    let text = std::fs::read_to_string(&path).unwrap().replace("fileInfo \"application\" \"aztek\";", "fileInfo \"application\" \"maya\";");
    // A list under the source's own index for the same group number must not be taken for the instance's.
    let at = text.find("parent -s -nc -r -add").unwrap();
    let text = format!("{}setAttr \"|a|aShape.iog[0].og[0].gcl\" -type \"componentList\" 1 \"f[5]\";\nsetAttr \"|a|aShape.iog[0].og[1].gcl\" -type \"componentList\" 1 \"f[5]\";\n{}", &text[..at], &text[at..]);
    std::fs::write(&path, &text).unwrap();
    let mut t = Session::new();
    run(&mut t, "file", json!({"args": [path], "open": true}));
    let id = t.graph.find("d").unwrap().unwrap();
    let p = t.graph.full_path(t.graph.children(id)[0]);
    assert!(shading_of(&mut t, &p).contains(&("blueSG".to_string(), Some(vec![1, 2]))), "{:?}\n{text}", shading_of(&mut t, &p));
}

/// The shading groups of the shape under each transform.
fn shading_under(t: &mut Session, names: &[&str]) -> Vec<Vec<(String, Option<Vec<u32>>)>> {
    names
        .iter()
        .map(|n| {
            let id = t.graph.find(n).unwrap().unwrap();
            let p = t.graph.full_path(t.graph.children(id)[0]);
            shading_of(t, &p)
        })
        .collect()
}

#[test]
fn instances_named_by_their_index() {
    // `|a|aShape.iog[2]` is the instance under c, as `|c|aShape.iog` is.
    let mut s = shaded_instances();
    let names = ["a", "b", "c", "d"];
    let want = shading_under(&mut s, &names);
    let path = temp("instance_index.ma");
    run(&mut s, "file", json!({"args": [path.clone()], "save": true}));
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("\"|c|aShape.iog\"") && saved.contains("\"|d|aShape.iog.og["), "{saved}");
    let indexed = saved.replace("|b|aShape.iog\"", "|a|aShape.iog[1]\"").replace("|c|aShape.iog\"", "|a|aShape.iog[2]\"").replace("|d|aShape.iog.og[", "|a|aShape.iog[3].og[");
    // The source by its index 0, on its own path and on an instance's: the index goes before the path.
    assert!(saved.contains("\"a|aShape.iog\""), "{saved}");
    let zero = saved.replace("\"a|aShape.iog\"", "\"|a|aShape.iog[0]\"");
    let elsewhere = saved.replace("\"a|aShape.iog\"", "\"|c|aShape.iog[0]\"");
    let all = indexed.replace("\"a|aShape.iog\"", "\"|c|aShape.iog[0]\"");
    for text in [&saved, &indexed, &zero, &elsewhere, &all] {
        for from in ["aztek", "maya"] {
            let text = text.replace("fileInfo \"application\" \"aztek\";", &format!("fileInfo \"application\" \"{from}\";"));
            std::fs::write(&path, &text).unwrap();
            let mut t = Session::new();
            run(&mut t, "file", json!({"args": [path.clone()], "open": true}));
            assert_eq!(shading_under(&mut t, &names), want, "{from}\n{text}");
        }
    }
    // An index nothing has is nobody's, on a shape with instances and on one without.
    let text = saved.replace("\"|c|aShape.iog\"", "\"a|aShape.iog[7]\"").replace("fileInfo \"application\" \"aztek\";", "fileInfo \"application\" \"maya\";");
    std::fs::write(&path, &text).unwrap();
    let mut t = Session::new();
    run(&mut t, "file", json!({"args": [path.clone()], "open": true}));
    let got = shading_under(&mut t, &names);
    assert!(got[2].is_empty() && got[0] == want[0] && got[1] == want[1] && got[3] == want[3], "{got:?}");
    for (index, held) in [(0, 1), (1, 0)] {
        let text = format!("//Maya ASCII 2024 scene\nrequires maya \"2024\";\nfileInfo \"application\" \"maya\";\ncreateNode transform -n \"solo\";\ncreateNode mesh -n \"soloShape\" -p \"solo\";\n\tsetAttr -s 3 \".vt[0:2]\" 0 0 0 1 0 0 0 1 0;\n\tsetAttr -s 3 \".ed[0:2]\" 0 1 0 1 2 0 2 0 0;\n\tsetAttr \".fc[0]\" -type \"polyFaces\" f 3 0 1 2;\ncreateNode shadingEngine -n \"redSG\";\nconnectAttr \"soloShape.iog[{index}]\" \"redSG.dsm\" -na;\n");
        std::fs::write(&path, &text).unwrap();
        let mut t = Session::new();
        run(&mut t, "file", json!({"args": [path.clone()], "open": true}));
        assert_eq!(shading_under(&mut t, &["solo"])[0].len(), held, "iog[{index}] of a shape without instances");
    }
    // An instance the reference's file leaves out of every group has none there; the source's is not its own.
    let text: String = saved.replace("fileInfo \"application\" \"aztek\";", "fileInfo \"application\" \"maya\";").lines().filter(|l| !l.contains("|b|aShape.iog")).map(|l| format!("{l}\n")).collect();
    std::fs::write(&path, &text).unwrap();
    let mut t = Session::new();
    run(&mut t, "file", json!({"args": [path], "open": true}));
    let got = shading_under(&mut t, &names);
    assert!(got[1].is_empty() && got[0] == want[0] && got[2] == want[2], "{got:?}");
}

#[test]
fn instances_of_a_deformed_mesh_keep_their_faces() {
    // The deformers' object groups come first, on the instances as on the source.
    let mut s = Session::new();
    run(&mut s, "polyCube", json!({"name": "a"}));
    for sg in ["redSG", "blueSG"] {
        run(&mut s, "sets", json!({"name": sg, "renderable": true, "noSurfaceShader": true, "empty": true}));
    }
    run(&mut s, "cluster", json!({"args": ["a"]}));
    run(&mut s, "joint", json!({"name": "j0"}));
    run(&mut s, "skinCluster", json!({"args": ["j0", "a"]}));
    run(&mut s, "instance", json!({"args": ["a"], "name": "b"}));
    for (name, faces) in [("a", "a.f[0]"), ("b", "b.f[3:4]")] {
        run(&mut s, "sets", json!({"args": [name], "edit": true, "forceElement": "redSG"}));
        run(&mut s, "sets", json!({"args": [faces], "edit": true, "forceElement": "blueSG"}));
    }
    let want = shading_under(&mut s, &["a", "b"]);
    assert!(want[1].contains(&("blueSG".to_string(), Some(vec![3, 4]))), "{want:?}");
    let path = temp("instance_deformed.ma");
    for round in 0..2 {
        run(&mut s, "file", json!({"args": [path.clone()], "save": true}));
        let text = std::fs::read_to_string(&path).unwrap();
        let indices = |iog: &str| -> Vec<u32> { text.lines().filter_map(|l| l.split_once(&format!(".iog[{iog}].og["))).filter(|x| x.1.contains(".gcl")).filter_map(|x| x.1.split(']').next()?.parse().ok()).collect() };
        assert!(!indices("0").contains(&0) && !indices("0").is_empty(), "round {round}\n{text}");
        assert_eq!(indices("0"), indices("1"), "round {round}\n{text}");
        s = Session::new();
        run(&mut s, "file", json!({"args": [path.clone()], "open": true}));
        assert_eq!(shading_under(&mut s, &["a", "b"]), want, "round {round}\n{text}");
    }
}

#[test]
fn an_instance_reads_its_own_group_parts_before_another_list() {
    // One of the two has its faces on a groupParts fed by its groupId, the other on the shape: each keeps its own.
    let mut s = Session::new();
    run(&mut s, "polyCube", json!({"name": "a"}));
    for sg in ["redSG", "blueSG"] {
        run(&mut s, "sets", json!({"name": sg, "renderable": true, "noSurfaceShader": true, "empty": true}));
    }
    run(&mut s, "instance", json!({"args": ["a"], "name": "b"}));
    for (name, faces) in [("a", "a.f[0]"), ("b", "b.f[3:4]")] {
        run(&mut s, "sets", json!({"args": [name], "edit": true, "forceElement": "redSG"}));
        run(&mut s, "sets", json!({"args": [faces], "edit": true, "forceElement": "blueSG"}));
    }
    let want = shading_under(&mut s, &["a", "b"]);
    let path = temp("instance_group_parts.ma");
    run(&mut s, "file", json!({"args": [path.clone()], "save": true}));
    let saved = std::fs::read_to_string(&path).unwrap();
    // The instance's groupId by its index, then by its path.
    for (instance, faces, on) in [(0, "f[0]", "a|aShape.iog"), (0, "f[0]", "|a|aShape.iog[0]"), (1, "f[3:4]", "|a|aShape.iog[1]"), (1, "f[3:4]", "|b|aShape.iog")] {
        // The blue group's list on that instance goes to a groupParts.
        let list = format!(".iog[{instance}].og[");
        let line = saved.lines().find(|l| l.contains(&list) && l.contains(".gcl\"") && l.ends_with(&format!("\"{faces}\";"))).unwrap_or_else(|| panic!("no list of {instance}\n{saved}"));
        let k = line.split_once(&list).unwrap().1.split(']').next().unwrap();
        let other = format!(".iog[{}].og[{k}].gcl\"", 1 - instance);
        assert!(saved.contains(&other), "the other list is under the same group\n{saved}");
        let parts = format!("createNode groupId -n \"ownId\";\ncreateNode groupParts -n \"ownParts\";\n\tsetAttr \".ic\" -type \"componentList\" 1 \"{faces}\";\nconnectAttr \"ownId.id\" \"ownParts.gi\";\nconnectAttr \"ownId.id\" \"{on}.og[{k}].gid\";\n");
        let gid = format!("{}|aShape.iog.og[{k}].gid\"", ["\"a", "\"|b"][instance]);
        assert!(saved.contains(&gid), "{saved}");
        let mut text: String = saved.lines().filter(|l| *l != line && !l.contains(&gid)).map(|l| format!("{l}\n")).collect();
        let at = text.find("connectAttr ").unwrap();
        text.insert_str(at, &parts);
        // As Aztek writes it, and marked as the reference's own.
        for from in ["aztek", "maya"] {
            let mark = "fileInfo \"application\" \"aztek\";";
            assert!(text.contains(mark), "{text}");
            let text = text.replace(mark, &format!("fileInfo \"application\" \"{from}\";"));
            std::fs::write(&path, &text).unwrap();
            let mut t = Session::new();
            run(&mut t, "file", json!({"args": [path.clone()], "open": true}));
            assert_eq!(shading_under(&mut t, &["a", "b"]), want, "{from}: {on}\n{text}");
        }
    }
}
