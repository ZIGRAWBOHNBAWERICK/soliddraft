//! What a STEP file itself says a face's surface is.
//!
//! The kind of a face, and which way a flat one faces, are read from the file's own
//! statement of its surface. That needs no construction of the body, so it answers for every
//! body that opens, one with hollows too.

use catallax_import::geometry_source::{Curve, EntityId, Geometry, ParsedStep, Surface};
use catallax_numbers::Decider;
use soliddraft_kernel_api::{CurveKind, SurfaceKind, Vec3};

use crate::convert;

/// What a surface is, and which way a flat one faces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Stated {
    /// A plane, with its normal as the file writes it.
    Plane(Option<Vec3>),
    /// A plane square to this axis: a line turned about it. The normal of such a surface
    /// turns over where the line crosses the axis, so the file does not say which way it
    /// looks at the face.
    Turned(Vec3),
    /// Any other kind.
    Curved(SurfaceKind),
}

const OTHER: Stated = Stated::Curved(SurfaceKind::Other);

/// Directions and places this close, for lengths of one, are the same.
const SAME: f64 = 1e-12;

/// What the surface `entity` is. A spline sheet flat within `within`, in the file's own unit, is
/// a plane.
pub(super) fn surface(source: &ParsedStep, entity: EntityId, within: f64, dec: &mut Decider) -> Stated {
    read(source, entity, within, dec).unwrap_or(OTHER)
}

/// Millimetres in a length unit of the file: the most that any of its contexts says, so that a
/// distance in millimetres is never more in the file's unit than it is where a surface stands.
pub(super) fn unit_mm(source: &ParsedStep, dec: &mut Decider) -> Option<f64> {
    let units = source.entities().filter_map(|id| source.context_units(id, dec).ok()?.length_mm);
    units.map(|mm| mm.to_f64_nearest()).max_by(f64::total_cmp)
}

fn read(source: &ParsedStep, entity: EntityId, within: f64, dec: &mut Decider) -> Option<Stated> {
    let Geometry::Surface(surface) = source.geometry(entity, dec).ok()? else { return None };
    Some(Stated::Curved(match surface {
        Surface::Plane(at) => return Some(Stated::Plane(axis(source, at, dec))),
        Surface::Extrusion(curve, along) => {
            let along = direction(source, along, dec)?;
            return swept(source, curve, along, dec);
        }
        Surface::Revolution(curve, about) => {
            let Geometry::Axis1Placement(on, along) = source.geometry(about, dec).ok()? else { return None };
            let along = along.map_or(Some(Vec3::Z), |along| direction(source, along, dec))?;
            let on = point(source, on, dec)?;
            return turned(source, curve, (on, along), dec);
        }
        // A trimmed surface is the surface it trims.
        Surface::RectangularTrim(basis, ..) | Surface::CurveBounded(basis, ..) => {
            return read(source, basis, within, dec);
        }
        Surface::Cylinder(..) => SurfaceKind::Cylinder,
        Surface::Cone(..) => SurfaceKind::Cone,
        Surface::Sphere(..) => SurfaceKind::Sphere,
        Surface::Torus(..) => SurfaceKind::Torus,
        Surface::BSpline(spline) => {
            let net: Option<Vec<Vec<Vec3>>> =
                spline.controls.iter().map(|row| row.iter().map(|at| point(source, *at, dec)).collect()).collect();
            match net.and_then(|net| convert::level(&net, within)) {
                Some((_, normal)) => return Some(Stated::Plane(Some(normal))),
                None => SurfaceKind::Spline,
            }
        }
        Surface::Replica(..) | Surface::Offset(..) | Surface::RectangularComposite(..) => SurfaceKind::Other,
    }))
}

/// A line swept along a direction is a plane, and a circle swept square to itself a cylinder.
fn swept(source: &ParsedStep, curve: EntityId, along: Vec3, dec: &mut Decider) -> Option<Stated> {
    let Geometry::Curve(curve) = source.geometry(curve, dec).ok()? else { return None };
    Some(match curve {
        Curve::Line(_, run) => Stated::Plane(direction(source, run, dec)?.cross(along).normalized()),
        Curve::Circle(at, _) if axis(source, at, dec)?.cross(along).length() < SAME => {
            Stated::Curved(SurfaceKind::Cylinder)
        }
        Curve::Trimmed(basis, ..) | Curve::SurfaceCurve(basis, ..) => return swept(source, basis, along, dec),
        _ => OTHER,
    })
}

/// A line turned about an axis is a plane when it is square to it, a cylinder when it runs
/// along it, a cone when it meets it and no named surface when it passes it by. A circle in a
/// plane through the axis makes a sphere when its centre is on the axis, and else a torus.
fn turned(source: &ParsedStep, curve: EntityId, axis_at: (Vec3, Vec3), dec: &mut Decider) -> Option<Stated> {
    let (on, along) = axis_at;
    let Geometry::Curve(curve) = source.geometry(curve, dec).ok()? else { return None };
    // Whether a place this far from the axis' own point is this far from a plane by rounding.
    let none = |off: f64, from: Vec3| off.abs() <= SAME * (1.0 + from.length());
    Some(match curve {
        Curve::Line(start, run) => {
            let (from, run) = (point(source, start, dec)? - on, direction(source, run, dec)?);
            let square = run.cross(along);
            if square.length() < SAME {
                Stated::Curved(SurfaceKind::Cylinder)
            } else if run.dot(along).abs() < SAME {
                Stated::Turned(along)
            } else if none(from.dot(square), from) {
                Stated::Curved(SurfaceKind::Cone)
            } else {
                OTHER
            }
        }
        Curve::Circle(at, _) => {
            let Geometry::Axis2Placement3d(centre, ..) = source.geometry(at, dec).ok()? else { return None };
            let (from, square) = (point(source, centre, dec)? - on, axis(source, at, dec)?);
            if square.dot(along).abs() >= SAME || !none(from.dot(square), from) {
                OTHER
            } else if none(from.cross(along).length(), from) {
                Stated::Curved(SurfaceKind::Sphere)
            } else {
                Stated::Curved(SurfaceKind::Torus)
            }
        }
        Curve::Trimmed(basis, ..) | Curve::SurfaceCurve(basis, ..) => return turned(source, basis, axis_at, dec),
        _ => OTHER,
    })
}

/// Whether every one of `points` lies on one line, for their size. A spline whose control
/// points do is that line, however it is placed or scaled.
pub(super) fn in_line(points: &[Vec3]) -> bool {
    let Some(first) = points.first() else { return false };
    let Some(last) = points.iter().max_by(|a, b| a.distance(*first).total_cmp(&b.distance(*first))) else {
        return false;
    };
    let size = points.iter().fold(0.0, |size: f64, p| size.max(p.length()));
    let Some(along) = (*last - *first).normalized() else { return false };
    points.iter().all(|p| (*p - *first).cross(along).length() <= IN_LINE * size)
}

/// Control points this close to a line, for their size, are on it: files round them.
const IN_LINE: f64 = 1e-9;

/// What the curve `entity` is. A trimmed curve, or one kept with its copies on the faces beside
/// it, is the curve it holds.
pub(super) fn curve(source: &ParsedStep, entity: EntityId, dec: &mut Decider) -> CurveKind {
    let Ok(Geometry::Curve(curve)) = source.geometry(entity, dec) else { return CurveKind::Other };
    match curve {
        Curve::Line(..) => CurveKind::Line,
        Curve::Circle(..) => CurveKind::Circle,
        Curve::Ellipse(..) => CurveKind::Ellipse,
        // A spline that is straight is the line it lies on.
        Curve::BSpline(..) if straight(source, entity, dec) => CurveKind::Line,
        Curve::BSpline(..) => CurveKind::Spline,
        Curve::Trimmed(basis, ..) | Curve::SurfaceCurve(basis, ..) => self::curve(source, basis, dec),
        _ => CurveKind::Other,
    }
}

/// Whether the curve `entity` is straight.
pub(super) fn straight(source: &ParsedStep, entity: EntityId, dec: &mut Decider) -> bool {
    let Ok(Geometry::Curve(curve)) = source.geometry(entity, dec) else { return false };
    match curve {
        Curve::Line(..) => true,
        Curve::BSpline(spline) => {
            let points: Option<Vec<_>> = spline.controls.iter().map(|at| point(source, *at, dec)).collect();
            points.is_some_and(|points| in_line(&points))
        }
        Curve::Trimmed(basis, ..) | Curve::SurfaceCurve(basis, ..) => straight(source, basis, dec),
        _ => false,
    }
}

fn point(source: &ParsedStep, entity: EntityId, dec: &mut Decider) -> Option<Vec3> {
    let Geometry::Point(at) = source.geometry(entity, dec).ok()? else { return None };
    let [x, y, z] = at.as_slice() else { return None };
    Some(Vec3::new(x.to_f64_nearest(), y.to_f64_nearest(), z.to_f64_nearest()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_are_in_line_for_their_size() {
        let on = |t: f64| Vec3::new(100.0 + t, 2.0 * t, -3.0 * t);
        assert!(in_line(&[on(0.0), on(7.5), on(2.0), on(40.0)]));
        assert!(!in_line(&[on(0.0), on(7.5) + Vec3::Z * 1e-5, on(40.0)]));
        assert!(!in_line(&[on(1.0), on(1.0)]) && !in_line(&[]));
    }

    /// Lines and circles turned about an axis off the origin, each trimmed as writers do.
    #[test]
    fn a_turned_line_or_circle_is_named_for_the_surface_it_makes() {
        let text = "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('','',(''),(''),'','','');\n\
            FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n\
            #1=CARTESIAN_POINT('',(3.,4.,5.));\n#2=DIRECTION('',(0.,0.6,0.8));\n#3=AXIS1_PLACEMENT('',#1,#2);\n\
            #4=DIRECTION('',(1.,0.,0.));\n#5=DIRECTION('',(1.,0.6,0.8));\n#6=DIRECTION('',(0.,-0.8,0.6));\n\
            #7=CARTESIAN_POINT('',(5.,4.,5.));\n#8=CARTESIAN_POINT('',(5.,3.2,5.6));\n\
            #11=VECTOR('',#4,1.);\n#12=VECTOR('',#2,1.);\n#13=VECTOR('',#5,1.);\n\
            #21=LINE('',#7,#11);\n#22=LINE('',#7,#12);\n#23=LINE('',#7,#13);\n#24=LINE('',#8,#13);\n\
            #31=AXIS2_PLACEMENT_3D('',#1,#6,#2);\n#32=AXIS2_PLACEMENT_3D('',#7,#6,#2);\n\
            #33=AXIS2_PLACEMENT_3D('',#8,#6,#2);\n\
            #41=CIRCLE('',#31,2.);\n#42=CIRCLE('',#32,1.);\n#43=CIRCLE('',#33,1.);\n\
            #51=TRIMMED_CURVE('',#21,(PARAMETER_VALUE(0.)),(PARAMETER_VALUE(1.)),.T.,.PARAMETER.);\n\
            #61=SURFACE_OF_REVOLUTION('',#51,#3);\n#62=SURFACE_OF_REVOLUTION('',#22,#3);\n\
            #63=SURFACE_OF_REVOLUTION('',#23,#3);\n#64=SURFACE_OF_REVOLUTION('',#24,#3);\n\
            #65=SURFACE_OF_REVOLUTION('',#41,#3);\n#66=SURFACE_OF_REVOLUTION('',#42,#3);\n\
            #67=SURFACE_OF_REVOLUTION('',#43,#3);\nENDSEC;\nEND-ISO-10303-21;\n";
        let mut dec = Decider::default();
        let source = ParsedStep::read(text.as_bytes(), &mut dec).unwrap();
        let mut kind = |entity| surface(&source, entity, 0.0, &mut dec);
        let Stated::Turned(along) = kind(61) else { panic!("a line square to the axis makes a plane") };
        assert!(along.distance(Vec3::new(0.0, 0.6, 0.8)) < SAME);
        assert_eq!(kind(62), Stated::Curved(SurfaceKind::Cylinder));
        assert_eq!(kind(63), Stated::Curved(SurfaceKind::Cone));
        assert_eq!(kind(64), OTHER, "a line that passes the axis by makes a hyperboloid");
        assert_eq!(kind(65), Stated::Curved(SurfaceKind::Sphere));
        assert_eq!(kind(66), Stated::Curved(SurfaceKind::Torus));
        assert_eq!(kind(67), OTHER, "the circle's plane passes the axis by");
    }

    /// Sheets of degree one and two on a tilted plane, one bulging by 0.001, and each of them
    /// trimmed as writers do.
    #[test]
    fn a_flat_spline_sheet_is_the_plane_it_lies_in() {
        let text = "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('','',(''),(''),'','','');\n\
            FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n\
            #1=CARTESIAN_POINT('',(3.,4.,5.));\n#2=CARTESIAN_POINT('',(3.,5.2,6.6));\n\
            #3=CARTESIAN_POINT('',(7.,4.,5.));\n#4=CARTESIAN_POINT('',(7.,5.2,6.6));\n\
            #5=CARTESIAN_POINT('',(5.,4.,5.));\n#6=CARTESIAN_POINT('',(5.,5.2,6.6));\n\
            #7=CARTESIAN_POINT('',(5.,3.9992,5.0006));\n\
            #11=B_SPLINE_SURFACE_WITH_KNOTS('',1,1,((#1,#2),(#3,#4)),.PLANE_SURF.,.F.,.F.,.F.,(2,2),(2,2),\
            (0.,1.),(0.,1.),.UNSPECIFIED.);\n\
            #12=B_SPLINE_SURFACE_WITH_KNOTS('',2,1,((#1,#2),(#5,#6),(#3,#4)),.UNSPECIFIED.,.F.,.F.,.F.,(3,3),(2,2),\
            (0.,1.),(0.,1.),.UNSPECIFIED.);\n\
            #13=B_SPLINE_SURFACE_WITH_KNOTS('',2,1,((#1,#2),(#7,#6),(#3,#4)),.UNSPECIFIED.,.F.,.F.,.F.,(3,3),(2,2),\
            (0.,1.),(0.,1.),.UNSPECIFIED.);\n\
            #21=RECTANGULAR_TRIMMED_SURFACE('',#11,0.,1.,0.,1.,.T.,.T.);\nENDSEC;\nEND-ISO-10303-21;\n";
        let mut dec = Decider::default();
        let source = ParsedStep::read(text.as_bytes(), &mut dec).unwrap();
        let mut kind = |entity, within| surface(&source, entity, within, &mut dec);
        // u runs along x and v up the slope, so the normal of the two leans back.
        let up = Vec3::new(0.0, -0.8, 0.6);
        for flat in [11, 12, 21] {
            let Stated::Plane(Some(normal)) = kind(flat, 0.0) else { panic!("#{flat} is flat") };
            assert!(normal.distance(up) < SAME, "#{flat}: {normal:?}");
        }
        assert_eq!(kind(13, 0.0), Stated::Curved(SurfaceKind::Spline), "it bulges by 0.001");
        assert_eq!(kind(13, 1e-4), Stated::Curved(SurfaceKind::Spline));
        assert!(matches!(kind(13, 1e-3), Stated::Plane(Some(_))), "flat as near as the file says");
    }
}
