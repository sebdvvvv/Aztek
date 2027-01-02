//! Isolate Select for renders: what the viewport's and the render view's interactive renders leave out. It acts on the
//! renderer's scene as it is translated, so no node changes and nothing is saved. Files written by batch and script
//! renders, exported scenes and bakes always have everything.

use std::collections::HashSet;

use aztek_ops::{fail, ArgType, Args, CmdResult, CommandDef, Commands, FlagDef};
use aztek_render::geom::vis;
use aztek_render::lights::Shape;
use aztek_render::scene::Scene;
use serde_json::{json, Value};

use crate::graph::Graph;
use crate::plug::NodeId;
use crate::session::Session;

/// What becomes of the objects that aren't isolated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Out of the camera's sight, as with Primary Visibility off: they still bounce light, reflect and cast shadows.
    Bounce,
    /// Gone. Lights stay, glowing surfaces and mesh lights among them, unseen by the camera.
    Lights,
    /// Gone, the lights that aren't isolated too.
    All,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "bounce" => Some(Mode::Bounce),
            "lights" => Some(Mode::Lights),
            "all" => Some(Mode::All),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Mode::Bounce => "bounce",
            Mode::Lights => "lights",
            Mode::All => "all",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Isolation {
    /// None when nothing is isolated.
    pub mode: Option<Mode>,
    /// What stays: the objects isolated and all below them.
    nodes: HashSet<NodeId>,
    /// New and unique across the process on every change, for the renders to compare.
    pub version: u64,
}

/// The selection with all below it, an object whole when components of it are selected.
fn selected(g: &mut Graph) -> HashSet<NodeId> {
    crate::isolation::from_selection(g).nodes
}

impl Isolation {
    fn touch(&mut self) {
        let mut stamp = crate::isolation::Set::default();
        stamp.touch();
        self.version = stamp.version;
    }

    pub fn clear(&mut self) {
        if self.mode.is_some() {
            self.mode = None;
            self.nodes.clear();
            self.touch();
        }
    }

    pub fn shows(&self, id: NodeId) -> bool {
        self.mode.is_none() || self.nodes.contains(&id)
    }

    /// Whether a light still lights.
    pub(super) fn keeps_light(&self, id: NodeId) -> bool {
        self.mode != Some(Mode::All) || self.shows(id)
    }

    /// Leaves out of a scene what isn't isolated. `shapes`: each instance's shape. For `Lights` the glowing surfaces have
    /// to be lights already; for `All` they must not be, and `lights::emissive` passes over what is gone.
    pub(super) fn apply(&self, scene: &mut Scene, shapes: &[NodeId]) {
        let Some(mode) = self.mode else { return };
        let lit: HashSet<u32> = scene.lights.iter().filter_map(|l| if let Shape::Mesh { inst, .. } = &l.shape { Some(*inst) } else { None }).collect();
        for (k, (inst, &shape)) in scene.geo.instances.iter_mut().zip(shapes).enumerate() {
            if self.shows(shape) {
                continue;
            }
            inst.visibility = match mode {
                Mode::Bounce => inst.visibility & !vis::CAMERA,
                // A surface that lights has to be there for the rays that find it, or some of its light is lost.
                _ if lit.contains(&(k as u32)) => inst.visibility & !(vis::CAMERA | vis::SHADOW),
                _ => 0,
            };
        }
    }
}

fn harold_isolate(s: &mut Session, a: &Args) -> CmdResult {
    let st = &s.extras.harold;
    if a.bool("query") {
        return Ok(json!(st.isolation.mode.map_or("off", Mode::name)));
    }
    if a.bool("hideSelected") || a.bool("addSelected") {
        if st.isolation.mode.is_none() {
            fail!("haroldIsolate: nothing is isolated in the render");
        }
        let picked = selected(&mut s.graph);
        if picked.is_empty() {
            fail!("haroldIsolate: nothing is selected");
        }
        let iso = &mut s.extras.harold.isolation;
        if a.bool("hideSelected") {
            iso.nodes.retain(|n| !picked.contains(n));
        } else {
            iso.nodes.extend(picked);
        }
        iso.touch();
        return Ok(json!(true));
    }
    match a.get("mode").and_then(Value::as_str) {
        Some("off") => s.extras.harold.isolation.clear(),
        Some(name) => {
            let Some(mode) = Mode::parse(name) else { fail!("haroldIsolate: -mode takes bounce, lights, all or off, not {name}") };
            // Another mode while isolating keeps what is isolated.
            if st.isolation.mode.is_none() {
                let nodes = selected(&mut s.graph);
                if nodes.is_empty() {
                    fail!("haroldIsolate: select what to isolate");
                }
                s.extras.harold.isolation.nodes = nodes;
            }
            let iso = &mut s.extras.harold.isolation;
            if iso.mode != Some(mode) {
                iso.mode = Some(mode);
                iso.touch();
            }
        }
        None => fail!("haroldIsolate: give -mode, -hideSelected or -addSelected"),
    }
    Ok(json!(true))
}

pub(super) fn register(c: &mut Commands<Session>) {
    let f = |name: &str, short: &str, ty: ArgType, doc: &str| FlagDef::new(name, short, ty, Value::Null, doc);
    c.register(
        CommandDef::new("haroldIsolate", "Isolate Select for the viewport's and the Render View's renders: keeps the selected objects and leaves the rest out, without changing the scene. Files written by batch and script renders have everything.", harold_isolate)
            .flag(f("query", "q", ArgType::Bool, "The mode: off, bounce, lights or all."))
            .flag(f("mode", "m", ArgType::String, "bounce: the rest is out of the camera's sight but still bounces light and casts shadows. lights: the rest is gone, lights stay. all: the rest is gone, lights too. off: show everything. Changing the mode keeps what is isolated."))
            .flag(f("hideSelected", "hs", ArgType::Bool, "Leave the selected objects out too."))
            .flag(f("addSelected", "as", ArgType::Bool, "Bring the selected objects back in."))
            .undoable(false),
    );
}
