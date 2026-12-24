//! In-context references: geometry a part takes from another component of an assembly
//! while it is edited in that assembly.
//!
//! A part has no assembly of its own, so it keeps a copy of what it took: the plane of
//! the referenced face in the part's own frame, with the names that say where the plane
//! came from. The part rebuilds from that copy anywhere, with or without the assembly.
//! While the part is edited in the assembly again, the application reads the face afresh
//! and updates the copy through an ordinary feature edit, or marks the reference broken
//! when the face cannot be found; a broken reference keeps its last plane.
//!
//! A sketch takes two things in context: the plane it is drawn on ([`ContextFace`]), and
//! curves projected from edges and outlines ([`LinkContext`] on the sketch's links). Both
//! may also come from the assembly's own planes and axes ([`AssemblyDatum`]). The source
//! is named as features name faces and edges, with a query beside the name that says what
//! it is ([`crate::query`]), for when a rebuilt part no longer has the name.

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_kernel_api::{Plane, Vec3};
use soliddraft_sketch::{LinkContext, ModelLink, Sketch};

use crate::feature::{DatumAxis, DatumPlane, Feature, FeatureId, FeatureKind, SketchPlane};
use crate::query::FaceQuery;

/// Half the length, in millimetres, of the line an assembly axis gives a sketch.
const AXIS_REACH: f64 = 50.0;

/// Geometry every assembly has: its planes, axes and origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssemblyDatum {
    /// One of its three planes.
    Plane(DatumPlane),
    /// One of its three axes.
    Axis(DatumAxis),
    /// Its origin.
    Origin,
}

impl AssemblyDatum {
    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            AssemblyDatum::Plane(plane) => plane.label(),
            AssemblyDatum::Axis(DatumAxis::X) => "X axis",
            AssemblyDatum::Axis(DatumAxis::Y) => "Y axis",
            AssemblyDatum::Axis(DatumAxis::Z) => "Z axis",
            AssemblyDatum::Origin => "Origin",
        }
    }

    /// The name a reference stores.
    pub fn name(self) -> String {
        serde_json::to_string(&self).expect("a datum serialises")
    }

    /// The datum a stored name means, if it is one.
    pub fn read(name: &str) -> Option<AssemblyDatum> {
        serde_json::from_str(name).ok()
    }

    /// The line an axis gives a sketch, in the assembly's frame: a stretch of it about the
    /// origin. Relations treat a sketch line as endless, so its length is only what shows.
    pub fn curve(self) -> Option<Curve3> {
        let AssemblyDatum::Axis(axis) = self else { return None };
        let reach = axis.direction() * AXIS_REACH;
        Some(Curve3::Line { a: -reach, b: reach })
    }

    /// The point the origin gives a sketch, in the assembly's frame.
    pub fn point(self) -> Option<Vec3> {
        (self == AssemblyDatum::Origin).then_some(Vec3::ZERO)
    }
}

/// How far a stored plane may stray from unit length or square axes before it is
/// refused: the planes are made from unit vectors in double precision.
const SQUARE: f64 = 1e-9;

/// A planar face of another component, as the part last read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContextFace {
    /// The assembly's document id, as text.
    pub assembly: String,
    /// The assembly's name when the face was last read.
    pub assembly_name: String,
    /// This part's own occurrence in the assembly, whose frame the plane is in.
    pub own: String,
    /// The component, by its occurrence path in the assembly.
    pub component: String,
    /// The component's name in the assembly tree when the face was last read.
    pub component_name: String,
    /// The face's persistent name on that component's part, as its display mesh names it.
    pub face: String,
    /// The face's label, such as "Boss-Extrude1 · End cap", for the tree and messages.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub face_label: String,
    /// A point of the face's plane, in this part's frame, in millimetres.
    pub origin: [f64; 3],
    /// The plane's unit normal, out of the other part's material.
    pub normal: [f64; 3],
    /// The plane's unit X axis.
    pub x_dir: [f64; 3],
    /// Why the last update could not follow the face. The plane stays as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken: Option<String>,
    /// The component's document id, as text. Empty for the assembly's own planes and in
    /// parts saved before it was kept.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub document: String,
    /// What finds the face by what it is when its name no longer does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub find: Option<FaceQuery>,
    /// The user cut the link: the plane stays where it is and follows nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delinked: bool,
}

fn array(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

fn vector(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

impl ContextFace {
    /// The reference to `face` of `component` in `assembly`, lying in `plane` in the frame
    /// of the part's own occurrence `own`. `assembly` and `component` pair an id or path
    /// with a name.
    pub fn new(
        assembly: (impl Into<String>, impl Into<String>),
        own: impl Into<String>,
        component: (impl Into<String>, impl Into<String>),
        face: (impl Into<String>, impl Into<String>),
        plane: Plane,
    ) -> ContextFace {
        ContextFace {
            assembly: assembly.0.into(),
            assembly_name: assembly.1.into(),
            own: own.into(),
            component: component.0.into(),
            component_name: component.1.into(),
            face: face.0.into(),
            face_label: face.1.into(),
            origin: array(plane.origin),
            normal: array(plane.normal),
            x_dir: array(plane.x_dir),
            broken: None,
            document: String::new(),
            find: None,
            delinked: false,
        }
    }

    /// The plane the part builds on. Refused when the stored numbers are not a plane:
    /// not finite, a normal or axis not of unit length, or axes not square.
    pub fn plane(&self) -> Result<Plane, String> {
        let finite = self.origin.iter().chain(&self.normal).chain(&self.x_dir).all(|v| v.is_finite());
        if !finite {
            return Err("the stored plane is not finite".into());
        }
        let (origin, normal, x_dir) = (vector(self.origin), vector(self.normal), vector(self.x_dir));
        if (normal.length() - 1.0).abs() > SQUARE || (x_dir.length() - 1.0).abs() > SQUARE {
            return Err("the stored plane's axes are not of unit length".into());
        }
        if normal.dot(x_dir).abs() > SQUARE {
            return Err("the stored plane's axes are not square".into());
        }
        Ok(Plane { origin, normal, x_dir })
    }

    /// "Bracket<1> · End cap": the component and the face, for the tree and messages.
    pub fn label(&self) -> String {
        let face = if self.face_label.is_empty() { &self.face } else { &self.face_label };
        let label = format!("{} · {face}", self.component_name);
        if self.delinked { format!("fixed plane, from {label}") } else { label }
    }

    /// This reference read afresh: the same names with the plane and names now found.
    pub fn followed(&self, assembly_name: &str, component_name: &str, plane: Plane) -> ContextFace {
        ContextFace {
            assembly_name: assembly_name.to_owned(),
            component_name: component_name.to_owned(),
            origin: array(plane.origin),
            normal: array(plane.normal),
            x_dir: array(plane.x_dir),
            broken: None,
            ..self.clone()
        }
    }

    /// This reference marked broken for `why`, its plane kept.
    pub fn broken(&self, why: impl Into<String>) -> ContextFace {
        ContextFace { broken: Some(why.into()), ..self.clone() }
    }
}

/// The in-context plane of a feature: a sketch on another component's face, unless it was
/// delinked. A reference plane never takes one (see [`crate::Command`]).
pub fn of_feature(kind: &FeatureKind) -> Option<&ContextFace> {
    match kind {
        FeatureKind::Sketch(s) => match &s.plane {
            SketchPlane::Context { context, .. } if !context.delinked => Some(context),
            _ => None,
        },
        _ => None,
    }
}

/// One in-context reference, for lists and messages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reference<'a> {
    /// The assembly's document id.
    pub assembly: &'a str,
    /// The assembly's name.
    pub assembly_name: &'a str,
    /// This part's own occurrence in it.
    pub own: &'a str,
    /// The component's occurrence path.
    pub component: &'a str,
    /// The component's name in the assembly tree.
    pub component_name: &'a str,
    /// The component's document id; empty when it was not kept.
    pub document: &'a str,
    /// True for a projected curve, false for the sketch's plane.
    pub curve: bool,
    /// Why it could not be followed.
    pub broken: Option<&'a str>,
}

/// The in-context references of a sketch on `plane`, the plane's first.
pub fn of_sketch<'a>(plane: Option<&'a ContextFace>, sketch: &'a Sketch) -> Vec<Reference<'a>> {
    let plane = plane.filter(|c| !c.delinked).map(|c| Reference {
        assembly: &c.assembly,
        assembly_name: &c.assembly_name,
        own: &c.own,
        component: &c.component,
        component_name: &c.component_name,
        document: &c.document,
        curve: false,
        broken: c.broken.as_deref(),
    });
    let curves = sketch.links.iter().filter_map(|l| l.context.as_deref()).map(|c| Reference {
        assembly: &c.assembly,
        assembly_name: &c.assembly_name,
        own: &c.own,
        component: &c.component,
        component_name: &c.component_name,
        document: &c.document,
        curve: true,
        broken: c.broken.as_deref(),
    });
    plane.into_iter().chain(curves).collect()
}

/// Every in-context reference of the part, planes and curves, with its feature.
pub fn all(features: &[Feature]) -> Vec<(FeatureId, Reference<'_>)> {
    features
        .iter()
        .filter_map(|f| match &f.kind {
            FeatureKind::Sketch(s) => Some((f.id, of_sketch(of_feature(&f.kind), &s.sketch))),
            _ => None,
        })
        .flat_map(|(id, found)| found.into_iter().map(move |r| (id, r)))
        .collect()
}

/// `kind` with its references to `source`, an assembly's id and a component's path in it, or
/// to every component, cut: the plane stays where it is and the curves become ordinary
/// geometry where they are shown (see [`Sketch::release`]). The saved sketch says where that
/// is, so it holds for a suppressed or rolled back sketch too. `None` when there is nothing
/// to cut.
pub fn delinked(kind: &FeatureKind, source: Option<(&str, &str)>) -> Option<FeatureKind> {
    let FeatureKind::Sketch(s) = kind else { return None };
    let chosen = |assembly: &str, path: &str| source.is_none_or(|of| of == (assembly, path));
    let mut out = s.clone();
    let mut cut = false;
    if let SketchPlane::Context { context, .. } = &mut out.plane
        && !context.delinked
        && chosen(&context.assembly, &context.component)
    {
        (context.delinked, context.broken) = (true, None);
        cut = true;
    }
    let goes = |l: &ModelLink| l.context.as_deref().is_some_and(|c: &LinkContext| chosen(&c.assembly, &c.component));
    if out.sketch.links.iter().any(goes) {
        let mut shown = out.sketch.clone();
        soliddraft_sketch::solve::solve(&mut shown, None, true);
        out.sketch.release(&shown, |sketch| sketch.links.retain(|l| !goes(l)));
        cut = true;
    }
    cut.then_some(FeatureKind::Sketch(out))
}

/// True when a feature holds what only [`crate::file::IN_CONTEXT_FORMAT`] carries. A plane
/// saved before then had neither a document id nor a query and could not be delinked.
pub(crate) fn needs_format(features: &[Feature]) -> bool {
    features.iter().any(|f| match &f.kind {
        FeatureKind::Sketch(s) => {
            s.sketch.links.iter().any(|l| l.context.is_some())
                || matches!(&s.plane, SketchPlane::Context { context: c, .. }
                    if c.delinked || c.find.is_some() || !c.document.is_empty() || AssemblyDatum::read(&c.face).is_some())
        }
        _ => false,
    })
}

/// Every in-context plane of the part, with its feature, in tree order.
pub fn references(features: &[Feature]) -> Vec<(FeatureId, &ContextFace)> {
    features.iter().filter_map(|f| of_feature(&f.kind).map(|c| (f.id, c))).collect()
}

/// `kind` with its in-context reference replaced by `context`; `None` when it has none.
pub fn with_reference(kind: &FeatureKind, context: ContextFace) -> Option<FeatureKind> {
    let mut kind = kind.clone();
    let slot = match &mut kind {
        FeatureKind::Sketch(s) => match &mut s.plane {
            SketchPlane::Context { context, .. } => context,
            _ => return None,
        },
        _ => return None,
    };
    *slot = context;
    Some(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face() -> ContextFace {
        ContextFace::new(
            ("asm-id", "Rig"),
            "1",
            ("2", "Plate<1>"),
            ("base-end-cap", "Base · End cap"),
            Plane { origin: Vec3::new(0.0, 0.0, 10.0), normal: Vec3::Z, x_dir: Vec3::X },
        )
    }

    #[test]
    fn a_stored_plane_reads_back_and_bad_numbers_are_refused() {
        let c = face();
        let p = c.plane().unwrap();
        assert_eq!((p.origin, p.normal, p.x_dir), (Vec3::new(0.0, 0.0, 10.0), Vec3::Z, Vec3::X));
        assert_eq!(c.label(), "Plate<1> · Base · End cap");
        let tilted = ContextFace { x_dir: [0.0, 0.6, 0.8], ..face() };
        assert!(tilted.plane().unwrap_err().contains("square"));
        let long = ContextFace { normal: [0.0, 0.0, 2.0], ..face() };
        assert!(long.plane().unwrap_err().contains("unit"));
        let lost = ContextFace { origin: [f64::NAN, 0.0, 0.0], ..face() };
        assert!(lost.plane().is_err());
    }

    #[test]
    fn following_keeps_the_names_and_breaking_keeps_the_plane() {
        let c = face();
        let moved = c.followed(
            "Rig 2",
            "Plate<2>",
            Plane { origin: Vec3::new(1.0, 2.0, 3.0), normal: Vec3::X, x_dir: Vec3::Y },
        );
        assert_eq!(
            (moved.assembly.as_str(), moved.own.as_str(), moved.component.as_str(), moved.face.as_str()),
            ("asm-id", "1", "2", "base-end-cap")
        );
        assert_eq!((moved.assembly_name.as_str(), moved.component_name.as_str()), ("Rig 2", "Plate<2>"));
        assert_eq!(moved.origin, [1.0, 2.0, 3.0]);
        let broken = moved.broken("the face is gone");
        assert_eq!(broken.broken.as_deref(), Some("the face is gone"));
        assert_eq!(broken.plane().unwrap(), moved.plane().unwrap());
        assert_eq!(broken.followed("Rig 2", "Plate<2>", moved.plane().unwrap()).broken, None);
    }

    #[test]
    fn a_reference_round_trips_through_its_file_text() {
        let c = face().broken("gone");
        let text = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<ContextFace>(&text).unwrap(), c);
        let kept = serde_json::to_string(&face()).unwrap();
        assert!(!kept.contains("broken"), "{kept}");
    }
}
