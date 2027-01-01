//! An image behind the render: a file texture through an aiFlat into the render settings' Background, as it is set up by
//! hand. And letting go of what Harold keeps between renders.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use aztek_ops::{fail, ArgType, Args, CmdResult, CommandDef, Commands, FlagDef};
use serde_json::{json, Value};

use super::network::{attr, get_b, get_f};
use super::settings::OPTIONS;
use crate::graph::Graph;
use crate::plug::NodeId;
use crate::session::Session;

fn is(g: &Graph, id: NodeId, ty: &str) -> bool {
    g.node(id).is_some_and(|n| n.ty().name == ty)
}

fn source(g: &Graph, id: NodeId, name: &str) -> Option<NodeId> {
    attr(g, id, name).and_then(|p| g.source(&p)).map(|s| s.node)
}

/// The file node of the background there is, when it is set up this way.
fn file_behind(g: &Graph) -> Option<NodeId> {
    let options = g.find(OPTIONS).ok().flatten()?;
    let flat = source(g, options, "background").filter(|&n| is(g, n, "aiFlat"))?;
    source(g, flat, "color").filter(|&n| is(g, n, "file"))
}

fn set_up(s: &mut Session, path: &str) -> CmdResult<String> {
    let file = match file_behind(&s.graph) {
        Some(f) => s.graph.path(f),
        None => {
            let mut node = |ty: &str, kind: &str, name: &str| -> CmdResult<String> {
                let made = s.run("shadingNode", json!({"args": [ty], kind: true, "name": name}))?;
                Ok(made.as_str().unwrap_or_default().to_string())
            };
            let file = node("file", "asTexture", "haroldBackgroundFile")?;
            let place = node("place2dTexture", "asUtility", "haroldBackgroundPlace")?;
            let flat = node("aiFlat", "asShader", "haroldBackground")?;
            s.run("defaultNavigation", json!({"connectToExisting": true, "source": place, "destination": file}))?;
            s.run("connectAttr", json!({"args": [format!("{file}.outColor"), format!("{flat}.color")], "force": true}))?;
            s.run("connectAttr", json!({"args": [format!("{flat}.outColor"), format!("{OPTIONS}.background")], "force": true}))?;
            file
        }
    };
    s.run("setAttr", json!({"args": [format!("{file}.fileTextureName"), path], "type": "string"}))?;
    Ok(file)
}

/// Whether a sky dome the camera sees stands in front of the background.
fn dome_in_front(g: &mut Graph) -> bool {
    let domes: Vec<NodeId> = g.nodes().into_iter().filter(|&n| is(g, n, "aiSkyDomeLight") && super::visible(g, n)).collect();
    domes.into_iter().any(|n| get_f(g, n, "camera", 1.0) > 0.0)
}

fn background_cmd(s: &mut Session, a: &Args) -> CmdResult {
    if a.bool("query") {
        let Some(f) = file_behind(&s.graph) else { return Ok(json!("")) };
        return Ok(json!(super::network::get_s(&mut s.graph, f, "fileTextureName")));
    }
    let Some(path) = a.get("file").and_then(Value::as_str).filter(|p| !p.is_empty()) else { fail!("haroldBackground: -file is needed") };
    if !Path::new(path).is_file() {
        fail!("haroldBackground: no file {path}");
    }
    let path = path.replace('\\', "/");
    let selected: Vec<String> = s.graph.selection().to_vec().into_iter().map(|n| s.graph.path(n)).collect();
    s.graph.open_chunk("Load Background Image");
    let made = set_up(s, &path).and_then(|file| {
        // Making shading nodes selects them: what was selected stays so.
        s.run("select", if selected.is_empty() { json!({"clear": true}) } else { json!({"args": selected, "replace": true}) })?;
        Ok(file)
    });
    match made {
        Ok(file) => {
            s.graph.close_chunk();
            if dome_in_front(&mut s.graph) {
                log::warn!("haroldBackground: a sky dome the camera sees covers the background. Set the dome's Camera to 0 to see the image");
            }
            if s.graph.find(OPTIONS).ok().flatten().is_some_and(|o| get_b(&mut s.graph, o, "ignoreTextures", false)) {
                log::warn!("haroldBackground: Ignore Textures is on in the render settings, so the image doesn't show");
            }
            Ok(json!(file))
        }
        Err(e) => {
            s.graph.cancel_chunk();
            Err(e)
        }
    }
}

/// The swatches' pictures in the temporary folder: this process's, which the interface has read by now, and those over
/// a day old that earlier sessions left. The bytes freed.
fn remove_swatch_files() -> u64 {
    let own = format!("aztek_swatch_{}_", std::process::id());
    let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else { return 0 };
    let mut freed = 0;
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with("aztek_swatch_") || !name.ends_with(".ppm") {
            continue;
        }
        let Ok(m) = e.metadata() else { continue };
        let old = m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t > Duration::from_secs(86_400));
        if m.is_file() && (old || name.starts_with(&own)) && std::fs::remove_file(e.path()).is_ok() {
            freed += m.len();
        }
    }
    freed
}

fn clear_cache(s: &mut Session, _: &Args) -> CmdResult {
    let st = &mut s.extras.harold;
    let old = std::mem::take(&mut st.translator);
    let textures = old.textures.as_ref().map_or(0, |t| t.bytes.load(Ordering::Relaxed));
    let meshes = old.mesh_bytes();
    if let Some(t) = &old.textures {
        t.clear();
    }
    drop(old);
    // The interactive renders read everything again.
    st.cache_cleared += 1;
    let mb = |n: u64| n as f64 / 1048576.0;
    let files = remove_swatch_files();
    st.journal.note(super::journal::Level::Info, format!("cache cleared: {:.1} MB of textures, {:.1} MB of meshes, {:.1} MB of swatch files", mb(textures as u64), mb(meshes as u64), mb(files)));
    Ok(json!(mb(textures as u64 + meshes as u64 + files)))
}

pub(super) fn register(c: &mut Commands<Session>) {
    let f = |name: &str, short: &str, ty: ArgType, doc: &str| FlagDef::new(name, short, ty, Value::Null, doc);
    c.register(
        CommandDef::new("haroldBackground", "Puts an image behind the render: a file texture through an aiFlat into the render settings' Background. One set up this way before takes the new image. Returns the file node.", background_cmd)
            .flag(f("query", "q", ArgType::Bool, "The image's path, empty without one."))
            .flag(f("file", "f", ArgType::String, "The image.")),
    );
    c.register(
        CommandDef::new("haroldClearCache", "Lets go of the textures and meshes Harold keeps between renders, and the swatches' temporary files. An interactive render reads what it needs again, images changed on disk too. Returns the megabytes let go.", clear_cache)
            .undoable(false),
    );
}
