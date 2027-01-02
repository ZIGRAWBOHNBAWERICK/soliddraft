//! The articulation as an OpenUSD text layer for the SimReady Robot-Body profile:
//! metres, Z up, one rigid body per link with its mass, its meshes under `visuals` and its
//! collision shapes under `collisions`, and a UsdPhysics joint per joint, those that close
//! loops left out of the articulation. A joint with more than one freedom is a generic
//! joint with the others locked.

use std::fmt::Write as _;
use std::path::Path;

use glam::{DMat3, DMat4, DQuat, DVec3};

use super::{
    Articulation, EFFORT, ExportJoint, Files, Format, JointMotion, Link, LinkPart, Shape, carry, check, escape, num,
    safe,
};

/// Whether `j` and the joint it follows both have one freedom: newton's mimic ties every
/// freedom of one joint to the other's.
fn mimics(a: &Articulation, j: &ExportJoint) -> bool {
    let one = |j: &ExportJoint| j.motion != JointMotion::Cylindrical;
    j.mimic.as_ref().is_some_and(|(leader, _)| one(j) && a.joints.iter().any(|l| l.name == *leader && one(l)))
}

/// What OpenUSD cannot carry of `a`, and what it fills in.
pub(super) fn notes(a: &Articulation) -> Vec<String> {
    let mut notes: Vec<String> = a
        .joints
        .iter()
        .filter(|j| matches!(j.motion, JointMotion::Screw { .. }))
        .map(|j| {
            format!(
                "UsdPhysics has no screw joint: {} turns and the advance {} gives is left out",
                a.links[j.child].name,
                j.mates.join(", ")
            )
        })
        .collect();
    for j in a.joints.iter().filter(|j| j.mimic.is_some() && !mimics(a, j)) {
        notes.push(format!(
            "UsdPhysics cannot couple the turn alone of a joint that also slides: the coupling {} of {} is left out",
            j.mates.join(", "),
            a.links[j.child].name
        ));
    }
    for j in a.loops.iter().filter(|j| matches!(j.motion, JointMotion::Unnamed { .. })) {
        notes.push(format!(
            "no joint names what {} leaves free between {} and {}: the loop it closes is left open",
            j.mates.join(", "),
            a.links[j.parent].name,
            a.links[j.child].name
        ));
    }
    // A stored effort is of a joint's first freedom.
    let driven = |j: &ExportJoint| drives(j.motion).len() > usize::from(j.values.effort.is_some());
    if a.joints.iter().chain(&a.loops).any(driven) {
        notes.push(format!("a freedom with no stored effort limit gets a placeholder drive force: {EFFORT} N or N·m"));
    }
    notes
}

/// The files of `a` as OpenUSD at `path`.
pub(super) fn files(a: &Articulation, path: &Path) -> Files {
    crate::export_looks::usda_files(a, path, |textures| layer(a, textures))
}

/// The articulation as an OpenUSD text layer, texture files named in a `textures` folder
/// beside it.
pub fn usda_text(a: &Articulation) -> String {
    layer(a, "textures")
}

fn tuple(v: &[f64]) -> String {
    format!("({})", v.iter().map(|&v| num(v)).collect::<Vec<_>>().join(", "))
}

fn quat(q: DQuat) -> String {
    tuple(&[q.w, q.x, q.y, q.z])
}

/// A matrix with its translation in metres, as USD writes one: each row a column of ours.
fn matrix(m: &DMat4) -> String {
    let mut m = *m;
    m.w_axis = (m.w_axis.truncate() * 0.001).extend(1.0);
    let rows: Vec<String> = m.to_cols_array_2d().iter().map(|r| tuple(r)).collect();
    format!("( {} )", rows.join(", "))
}

fn transform(x: &mut String, pad: &str, m: &DMat4) {
    let _ = writeln!(x, "{pad}matrix4d xformOp:transform = {}", matrix(m));
    let _ = writeln!(x, "{pad}uniform token[] xformOpOrder = [\"xformOp:transform\"]");
}

fn points(x: &mut String, pad: &str, positions: &[DVec3], triangles: &[[u32; 3]]) {
    let counts = vec!["3"; triangles.len()].join(", ");
    let indices: Vec<String> = triangles.iter().flatten().map(u32::to_string).collect();
    let at: Vec<String> = positions.iter().map(|p| tuple(&(*p * 0.001).to_array())).collect();
    let (lo, hi) = positions.iter().fold((DVec3::MAX, DVec3::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
    let _ = writeln!(
        x,
        "{pad}float3[] extent = [{}, {}]",
        tuple(&(lo * 0.001).to_array()),
        tuple(&(hi * 0.001).to_array())
    );
    let _ = writeln!(x, "{pad}int[] faceVertexCounts = [{counts}]");
    let _ = writeln!(x, "{pad}int[] faceVertexIndices = [{}]", indices.join(", "));
    let _ = writeln!(x, "{pad}point3f[] points = [{}]", at.join(", "));
    let normals: Vec<String> = triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| positions[i as usize]);
            tuple(&(b - a).cross(c - a).normalize_or(DVec3::Z).to_array())
        })
        .collect();
    let _ = writeln!(x, "{pad}normal3f[] normals = [{}] (", normals.join(", "));
    let _ = writeln!(x, "{pad}    interpolation = \"uniform\"\n{pad})");
    let _ = writeln!(x, "{pad}uniform token subdivisionScheme = \"none\"");
}

fn visual(x: &mut String, a: &Articulation, looks: &str, n: usize, p: &LinkPart) {
    let pad = "            ";
    let mesh = &a.meshes[p.mesh];
    // One material binds to the mesh; several to a subset of faces each.
    let single = p.material.or_else(|| mesh.faces.first().and_then(|f| f.2).filter(|_| mesh.faces.len() == 1));
    let subsets = p.material.is_none() && mesh.faces.len() > 1;
    let bound = if single.is_some() || subsets {
        " (\n                prepend apiSchemas = [\"MaterialBindingAPI\"]\n            )"
    } else {
        ""
    };
    let _ = writeln!(x, "{pad}def Mesh \"part_{n}\"{bound}\n{pad}{{");
    let inner = "                ";
    if let Some(m) = single {
        let _ = writeln!(x, "{inner}rel material:binding = <{}>", crate::export_looks::material_path(a, looks, m));
    }
    transform(x, inner, &p.visual);
    points(x, inner, &mesh.positions, &mesh.triangles);
    if p.material.is_none() && !mesh.uvs.is_empty() {
        let uvs: Vec<String> = mesh.uvs.iter().map(|[u, v]| tuple(&[f64::from(*u), f64::from(*v)])).collect();
        let _ = writeln!(x, "{inner}texCoord2f[] primvars:st = [{}] (", uvs.join(", "));
        let _ = writeln!(x, "{inner}    interpolation = \"vertex\"\n{inner})");
    }
    if subsets {
        let _ = writeln!(x, "{inner}uniform token subsetFamily:materialBind:familyType = \"nonOverlapping\"");
        for (k, &(first, count, material)) in mesh.faces.iter().enumerate() {
            let Some(material) = material else { continue };
            let faces: Vec<String> = (first..first + count).map(|f| f.to_string()).collect();
            let _ = writeln!(
                x,
                "{inner}def GeomSubset \"faces_{k}\" (\n{inner}    prepend apiSchemas = [\"MaterialBindingAPI\"]\n\
                 {inner})\n{inner}{{\n{inner}    uniform token elementType = \"face\"\n{inner}    uniform token \
                 familyName = \"materialBind\"\n{inner}    int[] indices = [{}]\n{inner}    rel material:binding = \
                 <{}>\n{inner}}}",
                faces.join(", "),
                crate::export_looks::material_path(a, looks, material)
            );
        }
    }
    if let Some(c) = p.colour {
        let _ = writeln!(x, "{inner}color3f[] primvars:displayColor = [{}]", tuple(&c));
    }
    let _ = writeln!(x, "{pad}}}");
}

/// One collision shape: a guide prim, so viewers hide it and physics still reads it.
fn collider(x: &mut String, a: &Articulation, n: usize, p: &LinkPart, shape: &Shape, surface: Option<&str>) {
    let pad = "            ";
    let inner = "                ";
    let (kind, api, at) = match shape {
        Shape::Box { pose, size } => {
            ("Cube", "", p.visual * pose.matrix() * DMat4::from_scale(DVec3::from_array(*size) * 0.001))
        }
        Shape::Cylinder { pose, .. } => ("Cylinder", "", p.visual * pose.matrix()),
        Shape::Sphere { pose, .. } => ("Sphere", "", p.visual * pose.matrix()),
        Shape::Convex { .. } => ("Mesh", ", \"PhysicsMeshCollisionAPI\"", p.visual),
    };
    let bound = if surface.is_some() { ", \"MaterialBindingAPI\"" } else { "" };
    let _ = writeln!(
        x,
        "{pad}def {kind} \"collider_{n}\" (\n{inner}prepend apiSchemas = [\"PhysicsCollisionAPI\"{api}{bound}]\n{pad})\n{pad}{{"
    );
    let _ = writeln!(x, "{inner}uniform token purpose = \"guide\"");
    if let Some(surface) = surface {
        let _ = writeln!(x, "{inner}rel material:binding:physics = <{surface}>");
    }
    match shape {
        Shape::Box { .. } => {
            // A unit cube scaled to the box.
            let _ = writeln!(x, "{inner}double size = 1");
            let _ = writeln!(x, "{inner}float3[] extent = [(-0.5, -0.5, -0.5), (0.5, 0.5, 0.5)]");
        }
        Shape::Cylinder { radius, length, .. } => {
            let (r, h) = (radius * 0.001, length * 0.001);
            let _ = writeln!(x, "{inner}uniform token axis = \"Z\"");
            let _ = writeln!(x, "{inner}double height = {}\n{inner}double radius = {}", num(h), num(r));
            let _ =
                writeln!(x, "{inner}float3[] extent = [{}, {}]", tuple(&[-r, -r, -h / 2.0]), tuple(&[r, r, h / 2.0]));
        }
        Shape::Sphere { radius, .. } => {
            let r = radius * 0.001;
            let _ = writeln!(x, "{inner}double radius = {}", num(r));
            let _ = writeln!(x, "{inner}float3[] extent = [{}, {}]", tuple(&[-r, -r, -r]), tuple(&[r, r, r]));
        }
        Shape::Convex { mesh } => {
            let mesh = &a.hulls[*mesh];
            let _ = writeln!(x, "{inner}uniform token physics:approximation = \"convexHull\"");
            points(x, inner, &mesh.positions, &mesh.triangles);
        }
    }
    // Box and cylinder frames are written in millimetres; only the scale is already metres.
    transform(x, inner, &at);
    let _ = writeln!(x, "{pad}}}");
}

/// The scope of the links' surface materials.
const SURFACES: &str = "PhysicsMaterials";

/// The friction the file gives link `i`.
fn friction(a: &Articulation, i: usize, l: &Link) -> Option<f64> {
    l.values.friction.first().copied().filter(|_| carry::frictions(a, Format::Usd, i) > 0)
}

/// The friction of each link that has one, as physics materials.
fn surfaces(x: &mut String, a: &Articulation) {
    let rough: Vec<(&Link, f64)> =
        a.links.iter().enumerate().filter_map(|(i, l)| Some((l, friction(a, i, l)?))).collect();
    if rough.is_empty() {
        return;
    }
    let _ = writeln!(x, "    def Scope \"{SURFACES}\"\n    {{");
    for (l, f) in rough {
        let _ = writeln!(
            x,
            "        def Material \"{}\" (\n            prepend apiSchemas = [\"PhysicsMaterialAPI\"]\n        )\n        {{",
            l.name
        );
        let _ = writeln!(x, "            float physics:dynamicFriction = {}", num(f));
        let _ = writeln!(x, "            float physics:staticFriction = {}", num(f));
        let _ = writeln!(x, "        }}");
    }
    let _ = writeln!(x, "    }}");
}

fn rigid_body(x: &mut String, a: &Articulation, root: &str, looks: &str, i: usize) {
    let l = &a.links[i];
    let mass = if l.inertial.is_some() { ", \"PhysicsMassAPI\"" } else { "" };
    let _ = writeln!(
        x,
        "    def Xform \"{}\" (\n        prepend apiSchemas = [\"PhysicsRigidBodyAPI\"{mass}]\n    )\n    {{",
        l.name
    );
    let pad = "        ";
    let _ = writeln!(x, "{pad}custom string soliddraft:id = \"{}\"", l.id);
    if let Some(i) = &l.inertial {
        let (moments, axes) = check::principal(i.inertia_kg_mm2);
        let turn = DQuat::from_mat3(&DMat3::from_cols(axes[0], axes[1], axes[0].cross(axes[1]))).normalize();
        let _ = writeln!(x, "{pad}float physics:mass = {}", num(i.mass_kg.without_mark()));
        let _ = writeln!(x, "{pad}point3f physics:centerOfMass = {}", tuple(&i.centre_mm.map(|v| v * 0.001)));
        let _ = writeln!(x, "{pad}float3 physics:diagonalInertia = {}", tuple(&moments.map(|v| v * 1e-6)));
        let _ = writeln!(x, "{pad}quatf physics:principalAxes = {}", quat(turn));
    }
    transform(x, pad, &l.frame);
    let _ = writeln!(x, "{pad}def Xform \"visuals\"\n{pad}{{");
    for (n, p) in l.parts.iter().enumerate() {
        visual(x, a, looks, n, p);
    }
    let _ = writeln!(x, "{pad}}}");
    let _ = writeln!(x, "{pad}def Scope \"collisions\"\n{pad}{{");
    let shapes = l.parts.iter().flat_map(|p| p.collision.shapes.iter().map(move |s| (p, s)));
    let surface = friction(a, i, l).map(|_| format!("/{root}/{SURFACES}/{}", l.name));
    for (n, (p, shape)) in shapes.enumerate() {
        collider(x, a, n, p, shape, surface.as_deref());
    }
    let _ = writeln!(x, "{pad}}}");
    let _ = writeln!(x, "    }}");
}

/// The drives a joint takes: the freedoms a controller moves.
pub(super) fn drives(motion: JointMotion) -> &'static [&'static str] {
    match motion {
        JointMotion::Revolute | JointMotion::Screw { .. } => &["angular"],
        JointMotion::Prismatic => &["linear"],
        JointMotion::Cylindrical => &["rotX", "transX"],
        _ => &[],
    }
}

/// The freedoms a generic joint locks.
fn locked(motion: JointMotion) -> &'static [&'static str] {
    match motion {
        JointMotion::Planar => &["transX", "rotY", "rotZ"],
        JointMotion::Cylindrical => &["transY", "transZ", "rotY", "rotZ"],
        JointMotion::Universal { .. } => &["transX", "transY", "transZ", "rotZ"],
        _ => &[],
    }
}

fn joint(x: &mut String, a: &Articulation, root: &str, j: &ExportJoint, closes: bool) {
    let kind = match j.motion {
        JointMotion::Revolute | JointMotion::Screw { .. } => "PhysicsRevoluteJoint",
        JointMotion::Prismatic => "PhysicsPrismaticJoint",
        JointMotion::Ball => "PhysicsSphericalJoint",
        JointMotion::Planar | JointMotion::Cylindrical | JointMotion::Universal { .. } => "PhysicsJoint",
        JointMotion::Fixed | JointMotion::Unnamed { .. } => "PhysicsFixedJoint",
    };
    let driven = drives(j.motion);
    let places = carry::places(Format::Usd, j.motion, closes);
    let v = places.first().map(|p| j.values.only(p.holds)).unwrap_or_default();
    // PhysX's own limits are set for each axis: a joint's one speed would be of its slide too.
    let of_axis = driven.first().filter(|_| v.velocity.is_some() || v.friction.is_some());
    let schemas: Vec<String> = locked(j.motion)
        .iter()
        .map(|d| format!("\"PhysicsLimitAPI:{d}\""))
        .chain(
            driven.iter().flat_map(|d| [format!("\"PhysicsDriveAPI:{d}\""), format!("\"PhysicsJointStateAPI:{d}\"")]),
        )
        .chain(of_axis.map(|d| format!("\"PhysxJointAxisAPI:{d}\"")))
        .collect();
    let _ = write!(x, "        def {kind} \"{}\"", j.name);
    if !schemas.is_empty() {
        let _ = write!(x, " (\n            prepend apiSchemas = [{}]\n        )", schemas.join(", "));
    }
    let _ = writeln!(x, "\n        {{");
    let pad = "            ";
    let _ = writeln!(x, "{pad}custom string soliddraft:id = \"{}\"", j.id);
    // With no body0 a joint holds to the world, which is where base_link is.
    if j.parent != 0 {
        let _ = writeln!(x, "{pad}rel physics:body0 = </{root}/{}>", a.links[j.parent].name);
    }
    let _ = writeln!(x, "{pad}rel physics:body1 = </{root}/{}>", a.links[j.child].name);
    // The joint's frame in each body's.
    let child = a.links[j.child].frame.inverse() * a.links[j.parent].frame * j.frame;
    for (side, frame) in [("0", j.frame), ("1", child)] {
        let (_, turn, at) = frame.to_scale_rotation_translation();
        let _ = writeln!(x, "{pad}point3f physics:localPos{side} = {}", tuple(&(at * 0.001).to_array()));
        let _ = writeln!(x, "{pad}quatf physics:localRot{side} = {}", quat(turn.normalize()));
    }
    if closes {
        let _ = writeln!(x, "{pad}uniform bool physics:excludeFromArticulation = true");
    }
    let range = |limits: Option<[f64; 2]>, scale: f64| limits.map(|l| l.map(|v| v * scale));
    match j.motion {
        JointMotion::Revolute | JointMotion::Screw { .. } | JointMotion::Prismatic => {
            let _ = writeln!(x, "{pad}uniform token physics:axis = \"X\"");
            let scale = if j.motion == JointMotion::Prismatic { 0.001 } else { 1.0 };
            if let Some([lo, hi]) = range(j.limits, scale) {
                let _ = writeln!(x, "{pad}float physics:lowerLimit = {}", num(lo));
                let _ = writeln!(x, "{pad}float physics:upperLimit = {}", num(hi));
            }
        }
        JointMotion::Cylindrical => {
            for (dof, limits) in [("rotX", range(j.limits, 1.0)), ("transX", range(j.slide_limits, 0.001))] {
                if let Some([lo, hi]) = limits {
                    let _ = writeln!(x, "{pad}float limit:{dof}:physics:low = {}", num(lo));
                    let _ = writeln!(x, "{pad}float limit:{dof}:physics:high = {}", num(hi));
                }
            }
        }
        _ => {}
    }
    // A low limit above the high one locks a freedom in USD.
    for dof in locked(j.motion) {
        let _ = writeln!(x, "{pad}float limit:{dof}:physics:low = 1");
        let _ = writeln!(x, "{pad}float limit:{dof}:physics:high = -1");
    }
    // The stored values are of the joint's first freedom. USD counts angles in degrees.
    for (i, d) in driven.iter().enumerate() {
        let angular = matches!(*d, "angular" | "rotX");
        let (per_value, per_damping) = if angular { (1f64.to_degrees(), 1f64.to_radians()) } else { (1.0, 1.0) };
        let own = if i == 0 { v } else { Default::default() };
        let _ = writeln!(x, "{pad}uniform token drive:{d}:physics:type = \"force\"");
        let _ = writeln!(x, "{pad}float drive:{d}:physics:maxForce = {}", num(own.effort.unwrap_or(EFFORT)));
        let _ = writeln!(x, "{pad}float drive:{d}:physics:stiffness = 0");
        let _ =
            writeln!(x, "{pad}float drive:{d}:physics:damping = {}", num(own.damping.map_or(0.0, |c| c * per_damping)));
        if let Some(f) = own.friction {
            // Newtons or newton metres, like the stored value: the same at rest and moving.
            let _ = writeln!(x, "{pad}float physxJointAxis:{d}:staticFrictionEffort = {}", num(f));
            let _ = writeln!(x, "{pad}float physxJointAxis:{d}:dynamicFrictionEffort = {}", num(f));
        }
        if let Some(s) = own.velocity {
            let _ = writeln!(x, "{pad}float physxJointAxis:{d}:maxJointVelocity = {}", num(s * per_value));
        }
        let _ = writeln!(x, "{pad}float drive:{d}:physics:targetPosition = 0");
        let _ = writeln!(x, "{pad}float state:{d}:physics:position = 0");
        let _ = writeln!(x, "{pad}float state:{d}:physics:velocity = 0");
    }
    if let Some((leader, k)) = j.mimic.as_ref().filter(|_| mimics(a, j)) {
        let _ = writeln!(x, "{pad}rel newton:mimicJoint = </{root}/joints/{leader}>");
        let _ = writeln!(x, "{pad}float newton:mimicCoef0 = 0");
        let _ = writeln!(x, "{pad}float newton:mimicCoef1 = {}", num(*k));
    }
    let _ = writeln!(x, "        }}");
}

fn layer(a: &Articulation, textures: &str) -> String {
    let mut root = safe(&a.name);
    while a.links.iter().any(|l| l.name == root) {
        root.push('_');
    }
    let mut x = String::new();
    let _ = writeln!(x, "#usda 1.0\n(");
    let _ = writeln!(x, "    customLayerData = {{");
    let _ = writeln!(x, "        dictionary SimReady_Metadata = {{");
    let _ = writeln!(x, "            dictionary validation = {{");
    let _ = writeln!(x, "                string profile = \"Robot-Body\"");
    let _ = writeln!(x, "                string profile_version = \"2.0.0\"");
    let _ = writeln!(x, "            }}\n        }}\n    }}");
    let _ = writeln!(x, "    defaultPrim = \"{root}\"");
    let _ = writeln!(x, "    doc = \"Written by SolidDraft from the assembly {}\"", escape(&a.name));
    let _ = writeln!(x, "    kilogramsPerUnit = 1\n    metersPerUnit = 1\n    upAxis = \"Z\"\n)\n");
    let _ = writeln!(x, "def Xform \"{root}\" (\n    prepend apiSchemas = [\"PhysicsArticulationRootAPI\"]\n)\n{{");
    // The assembly the links' and joints' ids are of.
    let _ = writeln!(x, "    custom string soliddraft:robot = \"{}\"", escape(&a.document));
    let scope = "Looks";
    let looks = format!("/{root}/{scope}");
    for i in 1..a.links.len() {
        rigid_body(&mut x, a, &root, &looks, i);
    }
    x.push_str(&crate::export_looks::usd_looks(a, scope, &looks, textures));
    surfaces(&mut x, a);
    let _ = writeln!(x, "    def Scope \"joints\"\n    {{");
    for j in &a.joints {
        joint(&mut x, a, &root, j, false);
    }
    for j in a.loops.iter().filter(|j| !matches!(j.motion, JointMotion::Unnamed { .. })) {
        joint(&mut x, a, &root, j, true);
    }
    let _ = writeln!(x, "    }}");
    let _ = writeln!(x, "}}");
    x
}
