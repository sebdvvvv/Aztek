//! Materials in .ma, as the reference lays them out. A shape in a shading group: shape.iog to SG.dsm -na. Some of its faces:
//! shape.iog.og[k] to SG.dsm -na, a groupId tying them together (.id to .iog.og[k].gid, .msg to SG.gn), SG.mwc to
//! .iog.og[k].gco, and the faces in .iog[0].og[k].gcl or a groupParts' .ic. Materials, textures and placements are plain
//! nodes written and read attribute by attribute; here are what sets them apart: default nodes, shading groups, and the
//! list nodes the reference's Hypershade reads, which Aztek has no node for and writes as connections alone.

use super::*;
use crate::components::ComponentMode;
use crate::object_sets::{self as os, Member};
use crate::shading::{self, SG_TYPE};

/// A plug as a .ma connection names it: default nodes rooted, short attribute names.
pub(super) fn short_plug(g: &Graph, p: &PlugRef) -> String {
    let n = g.node(p.node).unwrap();
    let a = g.attr(p);
    let attr = if p.component >= 0 && p.element < 0 {
        a.child_short[p.component as usize].clone()
    } else {
        crate::graph::short_attr_part(a, p)
    };
    format!("{}.{attr}", node_ref(g, n.id()))
}

/// Whether a node's setAttr lines use short names, as the reference's do for these.
pub(super) fn writes_short(g: &Graph, id: NodeId) -> bool {
    g.node(id).is_some_and(|n| n.ty().is_a(SG_TYPE) || crate::defaults::is_scene_node(n.name()) || n.ty().is_a("light") || shading::classification(&n.ty().name).is_some() || crate::utility_nodes::classification(&n.ty().name).is_some() || n.ty().name == "animLayer" || n.ty().name.starts_with("animBlendNode") || !n.ty().owner.is_empty() || crate::harold_nodes::is_file_settings_type(&n.ty().name))
}

fn node_ref(g: &Graph, id: NodeId) -> String {
    let n = g.node(id).unwrap();
    if shading::is_default_node(n.name()) {
        format!(":{}", n.name())
    } else {
        g.path(id)
    }
}

/// `2 "f[0:3]" "f[7]"`.
fn face_text(ids: &[u32]) -> String {
    let mut parts = Vec::new();
    let mut k = 0;
    while k < ids.len() {
        let mut end = k;
        while end + 1 < ids.len() && ids[end + 1] == ids[end] + 1 {
            end += 1;
        }
        parts.push(if end == k { format!("\"f[{}]\"", ids[k]) } else { format!("\"f[{}:{}]\"", ids[k], ids[end]) });
        k = end + 1;
    }
    format!("{} {}", parts.len(), parts.join(" "))
}

/// The faces a componentList names. `count` answers f[*].
fn face_ids(values: &[Tok], count: u32) -> Vec<u32> {
    let mut out = Vec::new();
    for t in values {
        let Some(inner) = t.text().and_then(|x| x.strip_prefix("f[")).and_then(|x| x.strip_suffix(']')) else { continue };
        if inner == "*" {
            out.extend(0..count);
        } else if let Some((a, b)) = inner.split_once(':') {
            if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
                out.extend(a..=b.min(count.saturating_sub(1)));
            }
        } else if let Ok(a) = inner.parse() {
            out.push(a);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn is_group_plug(attr: &str) -> bool {
    matches!(attr, "iog.og" | "instObjGroups.objectGroups" | "iog.objectGroups" | "instObjGroups.og")
}

// ---------------------------------------------------------------------------------------------------------------------
// Reading

impl Build<'_> {
    /// The defaults the file names, and its shading groups. Before the plain nodes, which would take a default's name.
    pub(super) fn create_shading_groups(&mut self, import: bool) {
        shading::make_defaults(&mut self.s.graph);
        crate::defaults::make(&mut self.s.graph);
        let doc = self.doc;
        for i in 0..doc.nodes.len() {
            let n = &doc.nodes[i];
            if shading::is_default_node(&n.name) {
                let Ok(Some(id)) = self.s.graph.find(&n.name) else { continue };
                self.ids[i] = Some(id);
                self.used[i] = true;
                // What another scene changed on its own lambert1 stays there when it is imported.
                if !import {
                    self.add_user_attrs(i);
                    self.create_plain(i);
                }
            } else if n.ty == SG_TYPE {
                self.create_plain(i);
            }
        }
    }

    /// Who each shading group holds. After the meshes are built, since `f[*]` asks how many faces there are.
    pub(super) fn read_shading_members(&mut self) {
        let doc = self.doc;
        let mut held: BTreeMap<NodeId, Vec<Member>> = BTreeMap::new();
        // From an instance's path, the member is the mesh made for that instance.
        let numbers = instance_numbers(doc);
        let from_instances = doc.instance_conns.iter().map(|(k, c)| (c, self.instance_ids.get(*k).copied().flatten(), numbers[*k]));
        let all: Vec<(&Conn, Option<NodeId>, i64)> = doc.conns.iter().map(|c| (c, self.id(c.src), 0)).chain(from_instances).collect();
        // Which instance each shape's numbers stand for: an index in the plug (`iog[2]`) names one whatever the path.
        let mut numbered: HashMap<usize, HashMap<i64, Option<NodeId>>> = HashMap::new();
        for (k, (shape, _)) in doc.instances.iter().enumerate() {
            if let Some(i) = doc.find(shape) {
                numbered.entry(i).or_default().insert(numbers[k], self.instance_ids.get(k).copied().flatten());
            }
        }
        for (c, shape, instance) in all {
            if !matches!(plain_attr(&c.dst_attr).as_str(), "dsm" | "dagSetMembers") {
                continue;
            }
            let (shape, instance) = match explicit_instance(&c.src_attr) {
                // 0 is the shape itself, even on an instance's path; only a plug without an index goes by its path.
                Some(0) => (self.id(c.src), 0),
                // One that isn't there, or of a shape without instances, is nothing.
                Some(n) => (numbered.get(&c.src).and_then(|made| made.get(&n)).copied().flatten(), n),
                None => (shape, instance),
            };
            let (Some(sg), Some(shape)) = (self.id(c.dst), shape) else { continue };
            let g = &mut self.s.graph;
            // An intermediate shape's place in a group is never drawn, and isn't written back.
            let drawn = g.node(shape).is_some_and(|n| (n.ty().is_a("mesh") || n.ty().is_a("nurbsSurface")) && !n.bool(DagNode::INTERMEDIATE_OBJECT));
            if !shading::is_shading_group(g, sg) || !drawn {
                continue;
            }
            let member = if is_group_plug(&plain_attr(&c.src_attr)) {
                let k = parse_path(&c.src_attr).last().and_then(|s| s.range).map_or(0, |r| r.0);
                let count = crate::components::mesh_of(g, shape).map_or(0, |m| m.face_capacity());
                match file_group_faces(doc, c.src, instance, k, count, &numbers) {
                    Some(ids) if !ids.is_empty() => Member { node: shape, kind: ComponentMode::Face, ids, plug: None },
                    _ => Member::object(shape),
                }
            } else {
                Member::object(shape)
            };
            let list = held.entry(sg).or_default();
            match list.iter_mut().find(|m| m.node == member.node && m.kind == member.kind) {
                Some(m) => {
                    m.ids.extend(member.ids);
                    m.ids.sort_unstable();
                    m.ids.dedup();
                }
                None => list.push(member),
            }
        }
        self.shade_old_instances(&mut held);
        for (sg, list) in held {
            let g = &mut self.s.graph;
            // A file adds to a group: lambert1's holds what the scene and every other file already put there.
            let mut all = os::members(g, sg);
            for m in list {
                if !all.iter().any(|x| x.node == m.node && x.kind == m.kind) {
                    all.push(m);
                }
            }
            let done = os::set_members_raw(g, sg, &all).and_then(|_| shading::wire(g, sg));
            if let Err(e) = done {
                self.warnings.push(format!("{}: {e}", self.s.graph.path(sg)));
            }
        }
    }
}

impl Build<'_> {
    /// Files Aztek saved before 01/01/2027 hold no shading for instances. Those take their source's, the nearest thing
    /// the file still has.
    fn shade_old_instances(&self, held: &mut BTreeMap<NodeId, Vec<Member>>) {
        if self.doc.from_the_reference() {
            return;
        }
        let shaded: HashSet<NodeId> = held.values().flatten().map(|m| m.node).collect();
        let mut of_source: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
        for (k, (shape, _)) in self.doc.instances.iter().enumerate() {
            let Some(id) = self.instance_ids.get(k).copied().flatten() else { continue };
            let Some(source) = self.doc.find(shape).and_then(|i| self.id(i)) else { continue };
            if !shaded.contains(&id) {
                of_source.entry(source).or_default().push(id);
            }
        }
        for list in held.values_mut() {
            let taken: Vec<Member> = list.iter().flat_map(|m| of_source.get(&m.node).into_iter().flatten().map(|&id| Member { node: id, ..m.clone() })).collect();
            list.extend(taken);
        }
    }
}

/// For each of the file's `parent -add` lines, which of its shape's instances it makes: the index in the shape's
/// instObjGroups, where 0 is the shape under the transform it was created in.
fn instance_numbers(doc: &Doc) -> Vec<i64> {
    let mut made: HashMap<Option<usize>, i64> = HashMap::new();
    let mut next = |(shape, _): &(String, String)| {
        let n = made.entry(doc.find(shape)).or_insert(0);
        *n += 1;
        *n
    };
    doc.instances.iter().map(&mut next).collect()
}

/// The instance a plug under instObjGroups names by its index: 2 in `iog[2].og[0]`, nothing in `iog.og[0]`.
fn explicit_instance(attr: &str) -> Option<i64> {
    parse_path(attr).first().filter(|s| matches!(s.name.as_str(), "iog" | "instObjGroups")).and_then(|s| s.range).map(|r| r.0)
}

/// Whether a plug takes an object group's groupId.
pub(super) fn is_group_id(attr: &str) -> bool {
    matches!(plain_attr(attr).as_str(), "iog.og.gid" | "instObjGroups.objectGroups.objectGroupId")
}

/// An object group's faces. First the given instance's own: its list on the shape, or the groupParts its groupId feeds.
/// Only where it has neither, another instance's, for a file that numbers them another way. `numbers` are instance_numbers.
fn file_group_faces(doc: &Doc, shape: usize, instance: i64, k: i64, count: u32, numbers: &[i64]) -> Option<Vec<u32>> {
    let (mut own, mut other) = (None, None);
    for s in doc.nodes[shape].sets.iter().rev() {
        let [a, b, c] = s.path.as_slice() else { continue };
        if matches!(a.name.as_str(), "iog" | "instObjGroups") && matches!(b.name.as_str(), "og" | "objectGroups") && matches!(c.name.as_str(), "gcl" | "groupingComponentList" | "objectGrpCompList") && b.range.map(|r| r.0) == Some(k) && !s.values.is_empty() {
            let list = if a.range.map_or(0, |r| r.0) == instance { &mut own } else { &mut other };
            list.get_or_insert(s);
        }
    }
    if let Some(s) = own {
        return Some(face_ids(&s.values, count));
    }
    // The groupIds into this group, each with the instance it is for: by its index, or else by the path.
    let ids = || {
        let by_path = doc.instance_group_ids.iter().map(|(n, c)| (c, numbers[*n]));
        doc.conns_in(shape).map(|c| (c, 0)).chain(by_path)
            .filter(|(c, _)| c.dst == shape && is_group_id(&c.dst_attr) && parse_path(&c.dst_attr).get(1).and_then(|s| s.range).map(|r| r.0) == Some(k))
            .map(|(c, n)| (c.src, explicit_instance(&c.dst_attr).unwrap_or(n)))
    };
    let parts = |id: usize| {
        let parts = doc.conns_out(id).find(|c| c.src == id && doc.nodes[c.dst].ty == "groupParts" && matches!(plain_attr(&c.dst_attr).as_str(), "gi" | "groupId"))?;
        let set = doc.nodes[parts.dst].set_of(&["ic", "inputComponents"])?;
        Some(face_ids(&set.values, count))
    };
    ids().filter(|x| x.1 == instance).find_map(|x| parts(x.0))
        .or_else(|| other.map(|s| face_ids(&s.values, count)))
        .or_else(|| ids().find_map(|x| parts(x.0)))
}

/// What the reference's file names without creating, so a reader that hasn't seen `select -ne` still connects to it.
pub(super) fn is_named_default(path: &str) -> bool {
    path.strip_prefix(':').is_some_and(shading::is_default_node)
}

// ---------------------------------------------------------------------------------------------------------------------
// Writing

impl Writer<'_> {
    /// A shape's place in its shading groups: its connections, and for faces their group ids. `first_group` is the first
    /// object group index its deformers leave free. The shape's createNode is the current node in the file.
    pub(super) fn write_membership(&mut self, shape: NodeId, path: &str, first_group: usize) {
        let g = &self.s.graph;
        let held = shading::membership_of(g, shape);
        if held.is_empty() {
            // An instance with no group of its own reads back with its source's.
            if crate::instancing::source(g, shape) != NO_NODE {
                return;
            }
            // A scene with no shading group of the shape's: the default one, as a bare mesh has.
            self.shading.push(format!("connectAttr {} \":initialShadingGroup.dsm\" -na;", quoted(&format!("{path}.iog"))));
            return;
        }
        let text = self.membership_text(shape, path, held, "", 0, first_group);
        self.out.push_str(&text);
    }

    /// An instance's own shading groups, which need not be its source's: the same connections from the shape's path
    /// under the instance's transform, and the faces under the instance's index on the one shape.
    pub(super) fn write_instance_membership(&mut self, id: NodeId, source: NodeId, parent: NodeId) {
        let number = self.instances_written.entry(source).or_insert(0);
        *number += 1;
        let number = *number;
        let g = &self.s.graph;
        let held = shading::membership_of(g, id);
        if held.is_empty() {
            return;
        }
        let path = format!("{}|{}", g.full_path(parent), g.node(source).unwrap().name());
        let on = g.full_path(source);
        // The groups of the source's deformers come first on every instance, as on the source.
        let first_group = self.deformer_chain(source).len();
        let text = self.membership_text(id, &path, held, &on, number, first_group);
        if !text.is_empty() {
            self.pending.push(text);
        }
    }

    /// Queues the connections of a shape's groups and gives the setAttr lines for its faces, on `on` (the current node
    /// when empty) under instance `number`.
    fn membership_text(&mut self, shape: NodeId, path: &str, mut held: shading::Groups, on: &str, number: usize, first_group: usize) -> String {
        let mut text = String::new();
        // Ids in the file count the faces it writes.
        let g = &mut self.s.graph;
        let mesh = crate::components::mesh_of(g, shape);
        let rank: Vec<u32> = mesh.as_ref().map_or(Vec::new(), |m| {
            let mut next = 0;
            (0..m.face_capacity())
                .map(|f| {
                    let r = next;
                    if m.face_valid(f) {
                        next += 1;
                    }
                    r
                })
                .collect()
        });
        let groups = held.iter().filter(|h| h.1.is_some()).count();
        if groups > 0 {
            let _ = writeln!(text, "\tsetAttr -s {} {};", first_group + groups, quoted(&format!("{on}.iog[{number}].og")));
        }
        let mut k = first_group;
        for (sg, faces) in held.iter_mut() {
            let sg_ref = node_ref(&self.s.graph, *sg);
            let Some(faces) = faces else {
                self.shading.push(format!("connectAttr {} {} -na;", quoted(&format!("{path}.iog")), quoted(&format!("{sg_ref}.dsm"))));
                continue;
            };
            let ids: Vec<u32> = faces.iter().filter_map(|&f| rank.get(f as usize).copied()).collect();
            let _ = writeln!(text, "\tsetAttr {} -type \"componentList\" {};", quoted(&format!("{on}.iog[{number}].og[{k}].gcl")), face_text(&ids));
            let id = self.fresh("groupId");
            self.pending.push(format!("createNode groupId -n {};\n\tsetAttr \".ihi\" 0;\n", quoted(&id)));
            self.conn(&format!("{id}.id"), &format!("{path}.iog.og[{k}].gid"));
            self.conn(&format!("{sg_ref}.mwc"), &format!("{path}.iog.og[{k}].gco"));
            self.shading.push(format!("connectAttr {} {} -na;", quoted(&format!("{path}.iog.og[{k}]")), quoted(&format!("{sg_ref}.dsm"))));
            self.shading.push(format!("connectAttr {} {} -na;", quoted(&format!("{id}.msg")), quoted(&format!("{sg_ref}.gn"))));
            k += 1;
        }
        text
    }

    /// The renderer's shared settings nodes, in a fixed order, as `createNode type -s -n name`.
    pub(super) fn write_render_settings(&mut self) {
        for (name, ty) in crate::harold_nodes::DEFAULT_NODES {
            if !crate::harold_nodes::is_shared_node(name) {
                continue;
            }
            // A scene that never made them still gets them, as a scene from the reference has them.
            let lines = self.s.graph.find(name).ok().flatten().map(|id| self.plain_attr_lines(id)).unwrap_or_default();
            let _ = write!(self.out, "createNode {ty} -s -n {};\n{lines}", quoted(name));
        }
    }

    /// A shading group or a default node, in the scene's list of nodes. False for anything else.
    pub(super) fn write_shading_node(&mut self, id: NodeId) -> bool {
        let g = &self.s.graph;
        let n = g.node(id).unwrap();
        let (name, ty) = (n.name().to_string(), n.ty().name.clone());
        if crate::harold_nodes::is_shared_node(&name) {
            // Written together by write_render_settings, in a fixed order.
            return true;
        }
        if shading::is_default_node(&name) {
            let lines = self.plain_attr_lines(id);
            if !lines.is_empty() && !shading::is_shading_group(&self.s.graph, id) {
                let _ = write!(self.out, "select -ne :{name};\n{lines}");
            }
            return true;
        }
        if ty == SG_TYPE {
            // isHistoricallyInteresting is written as 0 above, as the reference writes every shading group.
            let lines = self.attr_lines(id, |_, a| a.name != "renderableOnlySet" && a.name != "isHistoricallyInteresting");
            let _ = write!(self.out, "createNode shadingEngine -n {};\n\tsetAttr \".ihi\" 0;\n\tsetAttr \".ro\" yes;\n{lines}", quoted(&self.s.graph.path(id)));
            let p = self.s.graph.path(id);
            self.shading.push(format!("connectAttr {} \":renderPartition.st\" -na;", quoted(&format!("{p}.pa"))));
            self.needs_links.push(p);
            return true;
        }
        let list = match ty.as_str() {
            "file" | "psdFileTex" => Some(":defaultTextureList1.tx"),
            "place2dTexture" | "bump2d" => Some(":defaultRenderUtilityList1.u"),
            _ if shading::is_material_type(self.s.graph.node(id).unwrap().ty()) => Some(":defaultShaderList1.s"),
            _ => None,
        };
        if let Some(list) = list {
            let p = self.s.graph.path(id);
            self.shading.push(format!("connectAttr {} {} -na;", quoted(&format!("{p}.msg")), quoted(list)));
        }
        false
    }

    /// A connection with a shading node at either end, in the reference's short names. True when it is dealt with.
    pub(super) fn shading_connection(&mut self, src: PlugRef, dst: PlugRef) -> bool {
        let g = &self.s.graph;
        let (st, dt) = (g.node(src.node).unwrap().ty(), g.node(dst.node).unwrap().ty());
        // Membership is written with the shape.
        if dt.is_a(SG_TYPE) && g.attr(&dst).name == "dagSetMembers" {
            return true;
        }
        // Between defaults: every scene starts with these.
        if shading::is_default_node(g.node(src.node).unwrap().name()) && shading::is_default_node(g.node(dst.node).unwrap().name()) && g.attr(&dst).name != "surfaceShader" {
            return true;
        }
        if g.attr(&dst).name == "surfaceShader" && g.node(src.node).unwrap().name() == shading::DEFAULT_MATERIAL && g.node(dst.node).unwrap().name() == shading::INITIAL_SG {
            return true;
        }
        let ours = |t: &NodeType| t.is_a(SG_TYPE) || shading::classification(&t.name).is_some();
        if !ours(st) && !ours(dt) {
            return false;
        }
        let (a, b) = (short_plug(g, &src), short_plug(g, &dst));
        self.conn(&a, &b);
        true
    }

    /// The lines that make the shading groups render, as every file from the reference has them.
    pub(super) fn write_light_links(&mut self) {
        let mut lines = String::new();
        for kind in ["link", "shadowLink"] {
            let _ = writeln!(lines, "relationship \"{kind}\" \":lightLinker1\" \":initialShadingGroup.message\" \":defaultLightSet.message\";");
            let _ = writeln!(lines, "relationship \"{kind}\" \":lightLinker1\" \":initialParticleSE.message\" \":defaultLightSet.message\";");
            for p in &self.needs_links {
                let _ = writeln!(lines, "relationship \"{kind}\" \":lightLinker1\" {} \":defaultLightSet.message\";", quoted(&format!("{p}.message")));
            }
        }
        self.links_text = lines;
    }
}

/// What exporting a shape takes with it: its shading groups and what feeds them.
pub(super) fn keep_shading(g: &Graph, keep: &mut HashSet<NodeId>) {
    let shapes: Vec<NodeId> = keep.iter().copied().filter(|&n| g.node(n).is_some_and(|x| x.ty().is_a("mesh") || x.ty().is_a("nurbsSurface"))).collect();
    let conns = g.connections();
    for sh in shapes {
        for sg in shading::groups_of(g, sh) {
            let mut stack = vec![sg];
            while let Some(at) = stack.pop() {
                if keep.insert(at) {
                    for (d, s) in &conns {
                        if d.node == at && g.node(s.node).is_some_and(|n| !n.ty().dag) {
                            stack.push(s.node);
                        }
                    }
                }
            }
        }
    }
}
