//! Freeform solids from a control cage.
//!
//! A stand-in for the kernel's smooth build. The solid has the cage's own flat faces (a bent
//! face as its two triangles), written as STEP and read exactly, and the surface is the same
//! faces as flat bicubic patches. Faces already carry their cage face's number, so putting the
//! smooth build here changes nothing outside this file.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use soliddraft_kernel_api::*;

use crate::CatallaxKernel;

/// Each cage face as a bicubic patch.
pub(super) fn surface(cage: &Cage) -> KernelResult<Vec<FormPatch>> {
    let points = places(cage);
    if true {
        return drawn(cage, &points);
    }
    let knots = vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    let patch = |(face, corners): (&u32, &[u32; 4])| {
        let [a, b, c, d] = corners.map(|p| points[p as usize]);
        let row = |i: i32| {
            let u = f64::from(i) / 3.0;
            let (from, to) = (a + (b - a) * u, d + (c - d) * u);
            (0..4).map(|j| from + (to - from) * (f64::from(j) / 3.0)).collect()
        };
        let points = (0..4).map(row).collect();
        FormPatch { face: *face, knots_u: knots.clone(), knots_v: knots.clone(), points }
    };
    Ok(cage.face_ids().iter().zip(cage.faces()).map(patch).collect())
}

fn drawn(cage: &Cage, points: &[Vec3]) -> KernelResult<Vec<FormPatch>> {
    use crate::form_draw::{FormCage, FormLayout};
    let own = FormCage::new(
        cage.points()
            .iter()
            .map(|p| p.each_ref().map(|v| catallax_numbers::Rational::parse(&v.to_string()).expect("a number")))
            .collect(),
        cage.point_ids().iter().copied().map(u64::from).collect(),
        cage.faces().iter().map(|f| f.map(|p| p as usize)).collect(),
        cage.face_ids().iter().copied().map(u64::from).collect(),
        &[],
    )
    .map_err(|fault| KernelError::InvalidInput(fault.detail))?;
    let places: Vec<[f64; 3]> = points.iter().map(|p| [p.x, p.y, p.z]).collect();
    let faces = FormLayout::new(&own).surface(&places).faces;
    let patch = |(f, face): (crate::form_draw::FormFace, &u32)| FormPatch {
        face: *face,
        knots_u: f.knots.clone(),
        knots_v: f.knots,
        points: f
            .controls
            .chunks(f.count)
            .map(|row| row.iter().map(|p| Vec3::new(p[0], p[1], p[2])).collect())
            .collect(),
    };
    Ok(faces.into_iter().zip(cage.face_ids()).map(patch).collect())
}

/// The cage's solid.
pub(super) fn solid(kernel: &CatallaxKernel, tag: &OpTag, cage: &Cage) -> KernelResult<OpResult> {
    let (file, faces) = step(cage, &places(cage));
    kernel.build_form_file(tag, &file, &faces).map_err(|error| match error {
        KernelError::InvalidInput(_) => KernelError::InvalidInput(
            "This shape could not be built. Check that its cage does not pass through itself.".into(),
        ),
        other => other,
    })
}

fn places(cage: &Cage) -> Vec<Vec3> {
    let place = |p: &[soliddraft_form::Num; 3]| Vec3::new(p[0].to_f64(), p[1].to_f64(), p[2].to_f64());
    cage.points().iter().map(place).collect()
}

/// The STEP statements written so far; statement `n` is entity `#n+1`.
#[derive(Default)]
struct Step(Vec<String>);

impl Step {
    fn add(&mut self, statement: String) -> usize {
        self.0.push(statement);
        self.0.len()
    }

    fn triple(&mut self, kind: &str, v: Vec3) -> usize {
        self.add(format!("{kind}('',({:?},{:?},{:?}))", v.x, v.y, v.z))
    }

    fn list(ids: &[usize]) -> String {
        ids.iter().map(|id| format!("#{id}")).collect::<Vec<_>>().join(",")
    }
}

/// The cage as a STEP file of one solid, and the cage face of each of the file's faces.
fn step(cage: &Cage, points: &[Vec3]) -> (Vec<u8>, BTreeMap<String, u32>) {
    let mut text = Step::default();
    let vertices: Vec<usize> = points
        .iter()
        .map(|p| {
            let point = text.triple("CARTESIAN_POINT", *p);
            text.add(format!("VERTEX_POINT('',#{point})"))
        })
        .collect();
    let mut edges: BTreeMap<(u32, u32), usize> = BTreeMap::new();
    let mut faces = Vec::new();
    let mut names = BTreeMap::new();
    for (id, face) in cage.face_ids().iter().zip(cage.faces()) {
        for loop_ in flat_loops(face, points) {
            let normal = loop_normal(&loop_, points);
            let uses: Vec<usize> = (0..loop_.len())
                .map(|k| {
                    let (a, b) = (loop_[k], loop_[(k + 1) % loop_.len()]);
                    let key = (a.min(b), a.max(b));
                    let edge = *edges.entry(key).or_insert_with(|| {
                        let from = points[key.0 as usize];
                        let run = points[key.1 as usize] - from;
                        let (point, run) = (text.triple("CARTESIAN_POINT", from), text.triple("DIRECTION", run));
                        let vector = text.add(format!("VECTOR('',#{run},1.)"));
                        let line = text.add(format!("LINE('',#{point},#{vector})"));
                        let (start, end) = (vertices[key.0 as usize], vertices[key.1 as usize]);
                        text.add(format!("EDGE_CURVE('',#{start},#{end},#{line},.T.)"))
                    });
                    let along = if a == key.0 { ".T." } else { ".F." };
                    text.add(format!("ORIENTED_EDGE('',*,*,#{edge},{along})"))
                })
                .collect();
            let at = points[loop_[0] as usize];
            let along = points[loop_[1] as usize] - at;
            let across = along - normal * along.dot(normal);
            let (at, normal) = (text.triple("CARTESIAN_POINT", at), text.triple("DIRECTION", normal));
            let across = text.triple("DIRECTION", across);
            let placed = text.add(format!("AXIS2_PLACEMENT_3D('',#{at},#{normal},#{across})"));
            let plane = text.add(format!("PLANE('',#{placed})"));
            let around = text.add(format!("EDGE_LOOP('',({}))", Step::list(&uses)));
            let bound = text.add(format!("FACE_OUTER_BOUND('',#{around},.T.)"));
            let made = text.add(format!("ADVANCED_FACE('',(#{bound}),#{plane},.T.)"));
            names.insert(format!("#{made}"), *id);
            faces.push(made);
        }
    }
    let shell = text.add(format!("CLOSED_SHELL('',({}))", Step::list(&faces)));
    let solid = text.add(format!("MANIFOLD_SOLID_BREP('',#{shell})"));
    let length = text.add("( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) )".into());
    let angle = text.add("( NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.) )".into());
    let context = text.add(format!(
        "( GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#{length},#{angle})) \
         REPRESENTATION_CONTEXT('','') )"
    ));
    text.add(format!("ADVANCED_BREP_SHAPE_REPRESENTATION('',(#{solid}),#{context})"));
    let mut file = String::from(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('','',(''),(''),'','','');\n\
         FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n",
    );
    for (i, statement) in text.0.iter().enumerate() {
        let _ = writeln!(file, "#{}={statement};", i + 1);
    }
    file.push_str("ENDSEC;\nEND-ISO-10303-21;\n");
    (file.into_bytes(), names)
}

/// The face's outline when its four points lie on one plane, else its two triangles.
fn flat_loops(face: &[u32; 4], points: &[Vec3]) -> Vec<Vec<u32>> {
    let [a, b, c, d] = face.map(|p| points[p as usize]);
    let off = (b - a).cross(c - a).dot(d - a);
    if off.abs() <= 1e-9 * (b - a).cross(c - a).length() {
        vec![face.to_vec()]
    } else {
        vec![vec![face[0], face[1], face[2]], vec![face[0], face[2], face[3]]]
    }
}

/// The unit normal of a flat outline, by Newell's sum.
fn loop_normal(loop_: &[u32], points: &[Vec3]) -> Vec3 {
    let sum = (0..loop_.len()).fold(Vec3::ZERO, |sum, k| {
        let (a, b) = (points[loop_[k] as usize], points[loop_[(k + 1) % loop_.len()] as usize]);
        sum + a.cross(b)
    });
    sum.normalized().unwrap_or(Vec3::Z)
}
