//! What a STEP file itself says a face's surface is.
//!
//! The kind of a face, and which way a flat one faces, are read from the file's own
//! statement of its surface. That needs no construction of the body, so it answers for every
//! body that opens, one with hollows too.

use catallax_import::geometry_source::{Curve, EntityId, Geometry, ParsedStep, Surface};
use catallax_numbers::Decider;
use soliddraft_kernel_api::{SurfaceKind, Vec3};

/// The kind of the surface `entity`, and a plane's normal as the file writes it.
pub(super) fn surface(source: &ParsedStep, entity: EntityId, dec: &mut Decider) -> (SurfaceKind, Option<Vec3>) {
    read(source, entity, dec).unwrap_or((SurfaceKind::Other, None))
}

fn read(source: &ParsedStep, entity: EntityId, dec: &mut Decider) -> Option<(SurfaceKind, Option<Vec3>)> {
    let Geometry::Surface(surface) = source.geometry(entity, dec).ok()? else { return None };
    let kind = match surface {
        Surface::Plane(at) => return Some((SurfaceKind::Plane, axis(source, at, dec))),
        Surface::Extrusion(curve, along) => {
            let along = direction(source, along, dec)?;
            return swept(source, curve, along, dec);
        }
        // A trimmed surface is the surface it trims.
        Surface::RectangularTrim(basis, ..) | Surface::CurveBounded(basis, ..) => return read(source, basis, dec),
        Surface::Cylinder(..) => SurfaceKind::Cylinder,
        Surface::Cone(..) => SurfaceKind::Cone,
        Surface::Sphere(..) => SurfaceKind::Sphere,
        Surface::Torus(..) => SurfaceKind::Torus,
        Surface::BSpline(..) => SurfaceKind::Spline,
        Surface::Revolution(..) | Surface::Replica(..) | Surface::Offset(..) | Surface::RectangularComposite(..) => {
            SurfaceKind::Other
        }
    };
    Some((kind, None))
}

/// A line swept along a direction is a plane, and a circle swept square to itself a cylinder.
fn swept(source: &ParsedStep, curve: EntityId, along: Vec3, dec: &mut Decider) -> Option<(SurfaceKind, Option<Vec3>)> {
    let Geometry::Curve(curve) = source.geometry(curve, dec).ok()? else { return None };
    Some(match curve {
        Curve::Line(_, run) => (SurfaceKind::Plane, direction(source, run, dec)?.cross(along).normalized()),
        Curve::Circle(at, _) if axis(source, at, dec)?.cross(along).length() < 1e-12 => (SurfaceKind::Cylinder, None),
        Curve::Trimmed(basis, ..) | Curve::SurfaceCurve(basis, ..) => return swept(source, basis, along, dec),
        _ => (SurfaceKind::Other, None),
    })
}

/// The axis of a placement, which is Z where the file leaves it out.
fn axis(source: &ParsedStep, placement: EntityId, dec: &mut Decider) -> Option<Vec3> {
    match source.geometry(placement, dec).ok()? {
        Geometry::Axis2Placement3d(_, Some(axis), _) => direction(source, axis, dec),
        Geometry::Axis2Placement3d(_, None, _) => Some(Vec3::Z),
        _ => None,
    }
}

fn direction(source: &ParsedStep, entity: EntityId, dec: &mut Decider) -> Option<Vec3> {
    match source.geometry(entity, dec).ok()? {
        Geometry::Direction(ratios) => {
            let [x, y, z] = ratios.as_slice() else { return None };
            Vec3::new(x.to_f64_nearest(), y.to_f64_nearest(), z.to_f64_nearest()).normalized()
        }
        Geometry::Vector(along, _) => direction(source, along, dec),
        _ => None,
    }
}
