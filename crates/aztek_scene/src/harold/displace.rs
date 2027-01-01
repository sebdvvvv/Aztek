//! Displacement at render: each vertex of the render mesh, after subdivision, moved along its normal by the height its
//! shading group's displacement gives at its UV, and by its vector displacement, then normals made again from the moved
//! surface. Autobump is not done.

use aztek_render::geom::MeshData;
use aztek_render::shader::{Input, Network, ShadeCtx};
use aztek_render::texture::TextureCache;
use glam::{Mat3, Mat4, Vec2, Vec3};

use super::network::{attr, get_f, NetBuilder};
use crate::plug::NodeId;

/// What the three channels of a vector map are directions of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    World,
    Object,
    /// Red along the tangent, green along the normal, blue along the binormal.
    Tangent,
}

/// A vector displacement map.
#[derive(Clone, Copy, Debug)]
pub struct Vector {
    pub map: Input,
    /// Stored from 0 to 1, with 0.5 for no movement.
    pub signed: bool,
    pub space: Space,
    /// The surface's tangent, where a map gives it.
    pub tangent: Option<Input>,
}

/// One shading group's displacement: a height input, scale and the height that means no movement, and a vector map. With
/// both, a point moves by their sum.
#[derive(Clone, Copy, Debug)]
pub struct Disp {
    pub height: Input,
    pub vector: Option<Vector>,
    pub scale: f32,
    pub zero: f32,
}

/// What a shading group's displacementShader plug is fed by, as a height.
pub fn of_group(nb: &mut NetBuilder, sg: NodeId) -> Option<Disp> {
    let p = attr(nb.g, sg, "displacementShader")?;
    let src = nb.g.source(&p)?;
    let ty = nb.g.node(src.node)?.ty().name.clone();
    if ty == "displacementShader" {
        let d = src.node;
        let height = nb.input(d, "displacement");
        let map = nb.input(d, "vectorDisplacement");
        let vector = (map != Input::Const(Vec3::ZERO)).then(|| {
            let space = match get_f(nb.g, d, "vectorSpace", 1.0) as i64 {
                0 => Space::World,
                2 => Space::Tangent,
                _ => Space::Object,
            };
            let tangent = Some(nb.input(d, "tangent")).filter(|t| matches!(t, Input::Link(..)));
            Vector { map, signed: get_f(nb.g, d, "vectorEncoding", 0.0) as i64 == 1, space, tangent }
        });
        // The zero value is a height map's: none, no height.
        let zero = if vector.is_some() && height == Input::c(0.0) { 0.0 } else { get_f(nb.g, d, "aiDisplacementZeroValue", 0.0) as f32 };
        return Some(Disp { height, vector, scale: get_f(nb.g, d, "scale", 1.0) as f32, zero });
    }
    // A texture straight into the group.
    let n = nb.node(src.node)?;
    let out = if nb.g.attr(&src).name.contains("Alpha") { aztek_render::shader::Out::A } else { aztek_render::shader::Out::Mean };
    Some(Disp { height: Input::Link(n, out), vector: None, scale: 1.0, zero: 0.0 })
}

/// Moves the mesh's points; per triangle the shader index picks which displacement. `height` is the shape's
/// aiDispHeight, `world` its matrix, for maps in world space.
pub fn displace(mesh: &mut MeshData, disp: &[Option<Disp>], height: f32, world: &Mat4, net: &Network, tex: &TextureCache) {
    if mesh.uvs.is_empty() || mesh.normals.is_empty() {
        return;
    }
    let n = mesh.keys[0].len();
    // Each vertex's displacement: that of the first triangle that uses it.
    let mut which: Vec<Option<Disp>> = vec![None; n];
    for (t, tri) in mesh.tris.iter().enumerate() {
        let d = disp.get(mesh.tri_shader[t] as usize).copied().flatten();
        for &v in tri {
            if which[v as usize].is_none() {
                which[v as usize] = d;
            }
        }
    }
    let normals = mesh.normals[0].clone();
    // A direction of the world in the object's space. A shape scaled flat has none.
    let world = Mat3::from_mat4(*world);
    let from_world = if world.determinant().abs() > 1e-20 { world.inverse() } else { Mat3::ZERO };
    // A remapped bake's displacement follows the source UV layout, with any explicitly linked UV layers.
    let uvs = if mesh.source_uvs.len() == mesh.uvs.len() { &mesh.source_uvs } else { &mesh.uvs };
    let tangents = if mesh.source_tangents.len() == n { &mesh.source_tangents } else { &mesh.tangents };
    let extra_count = mesh.uv_layers.len().min(4) as u8;
    for key in &mut mesh.keys {
        for v in 0..n {
            let Some(d) = which[v] else { continue };
            let mut uv_extra = [Vec2::ZERO; 4];
            for k in 0..extra_count as usize {
                if let Some(&uv) = mesh.uv_layers[k].1.get(v) {
                    uv_extra[k] = uv;
                }
            }
            let ctx = ShadeCtx {
                p: key[v],
                p_obj: key[v],
                n: normals[v],
                ng: normals[v],
                uv: uvs[v],
                tangent: tangents.get(v).copied().unwrap_or_default(),
                uv_extra,
                uv_extra_count: extra_count,
                footprint: 0.0,
                ..Default::default()
            };
            let h = (net.eval_f(d.height, &ctx, tex) - d.zero) * d.scale * height;
            let mut by = normals[v] * h;
            if let Some(m) = d.vector {
                let c = net.eval(m.map, &ctx, tex);
                let c = if m.signed { c * 2.0 - Vec3::ONE } else { c } * d.scale * height;
                let moved = match m.space {
                    Space::Object => c,
                    Space::World => from_world * c,
                    Space::Tangent => {
                        let n = normals[v];
                        let given = m.tangent.map(|t| net.eval(t, &ctx, tex)).map(|t| (t - n * n.dot(t)).normalize_or_zero()).filter(|t| *t != Vec3::ZERO);
                        let t = given.unwrap_or(ctx.tangent.truncate());
                        let side = if ctx.tangent.w < 0.0 { -1.0 } else { 1.0 };
                        t * c.x + n * c.y + n.cross(t) * side * c.z
                    }
                };
                if moved.is_finite() {
                    by += moved;
                }
            }
            key[v] += by;
        }
    }
    // Normals of the moved surface, area weighted; vertices split at seams are joined by position.
    let pts = &mesh.keys[0];
    let mut acc = vec![Vec3::ZERO; n];
    for tri in &mesh.tris {
        let (a, b, c) = (pts[tri[0] as usize], pts[tri[1] as usize], pts[tri[2] as usize]);
        let nn = (b - a).cross(c - a);
        for &v in tri {
            acc[v as usize] += nn;
        }
    }
    let mut by_pos: std::collections::HashMap<[u32; 3], Vec3> = std::collections::HashMap::new();
    for v in 0..n {
        *by_pos.entry(pts[v].to_array().map(f32::to_bits)).or_default() += acc[v];
    }
    let fresh: Vec<Vec3> = (0..n)
        .map(|v| {
            let s = by_pos[&pts[v].to_array().map(f32::to_bits)];
            // Keep hard edges hard: only join where the old normals agreed.
            let joined = s.normalize_or_zero();
            let own = acc[v].normalize_or_zero();
            if joined.dot(normals[v]) > 0.7 { joined } else if own.length_squared() > 0.5 { own } else { normals[v] }
        })
        .collect();
    mesh.normals = vec![fresh];
    mesh.build();
}
