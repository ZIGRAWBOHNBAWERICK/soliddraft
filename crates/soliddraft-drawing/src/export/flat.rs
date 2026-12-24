//! A sheet metal flat pattern as a full-size DXF for the shop: the cut outline and holes
//! on [`OUTLINE`], and the bend lines on [`BEND_UP`] and [`BEND_DOWN`], in millimetres
//! from the pattern's lower left corner.

use dxf::entities::{Arc, Circle, Entity, EntityType, Line};
use dxf::enums::{AcadVersion, Units};
use dxf::tables::Layer;
use dxf::{Color, Point};
use soliddraft_kernel_api::{Vec3, drawing::Curve3};
use soliddraft_model::sheet_metal::{FlatCurve, FlatPattern};
use soliddraft_model::sketch::P2;

use super::dxf::{ARC_TOLERANCE, line_type};
use crate::DrawingError;

/// The layer of the outline and the holes, which are cut.
pub const OUTLINE: &str = "OUTLINE";
/// The layer of the lines bent towards the viewer of the pattern.
pub const BEND_UP: &str = "BEND_UP";
/// The layer of the lines bent away from the viewer of the pattern.
pub const BEND_DOWN: &str = "BEND_DOWN";

/// Writes the pattern as a DXF R2000 drawing at full size.
pub fn flat_dxf(pattern: &FlatPattern) -> Result<Vec<u8>, DrawingError> {
    let mut d = dxf::Drawing::new();
    d.header.version = AcadVersion::R2000;
    d.header.default_drawing_units = Units::Millimeters;
    d.header.drawing_units = dxf::enums::DrawingUnits::Metric;
    d.header.minimum_drawing_extents = Point::new(0.0, 0.0, 0.0);
    d.header.maximum_drawing_extents = Point::new(pattern.size[0], pattern.size[1], 0.0);
    d.add_line_type(line_type("CENTER", "Center ____ _ ____", &[8.0, -1.5, 1.5, -1.5]));
    d.add_line_type(line_type("PHANTOM", "Phantom ____ _ _ ____", &[8.0, -1.5, 1.5, -1.5, 1.5, -1.5]));
    for (name, colour, line_type_name) in
        [(OUTLINE, 7, "CONTINUOUS"), (BEND_UP, 1, "CENTER"), (BEND_DOWN, 5, "PHANTOM")]
    {
        d.add_layer(Layer {
            name: name.to_owned(),
            color: Color::from_index(colour),
            line_type_name: line_type_name.to_owned(),
            ..Default::default()
        });
    }
    let mut add = |layer: &str, specific: EntityType| {
        let mut entity = Entity::new(specific);
        entity.common.layer = layer.to_owned();
        d.add_entity(entity);
    };
    for curve in pattern.outline.iter().chain(pattern.holes.iter().flatten()) {
        for entity in cut(curve) {
            add(OUTLINE, entity);
        }
    }
    for bend in &pattern.bends {
        add(if bend.up { BEND_UP } else { BEND_DOWN }, line(bend.from, bend.to));
    }
    let mut out = Vec::new();
    d.save(&mut out).map_err(|e| DrawingError::Io(format!("cannot write the DXF: {e}")))?;
    Ok(out)
}

fn at(p: P2) -> Point {
    Point::new(p.u, p.v, 0.0)
}

fn line(from: P2, to: P2) -> EntityType {
    EntityType::Line(Line::new(at(from), at(to)))
}

/// One piece of the outline or of a hole. A shop gets lines, arcs and circles, so a
/// spline goes out as short lines.
fn cut(curve: &FlatCurve) -> Vec<EntityType> {
    match curve {
        FlatCurve::Line { from, to } => vec![line(*from, *to)],
        FlatCurve::Arc { center, radius, from, to, clockwise } => {
            // A DXF arc runs counter-clockwise from its start angle to its end angle.
            let (start, end) = if *clockwise { (to, from) } else { (from, to) };
            let angle = |p: &P2| (*p - *center).angle().to_degrees().rem_euclid(360.0);
            vec![EntityType::Arc(Arc::new(at(*center), *radius, angle(start), angle(end)))]
        }
        FlatCurve::Circle { center, radius } => vec![EntityType::Circle(Circle::new(at(*center), *radius))],
        FlatCurve::Spline { degree, knots, points, weights } => {
            let points = points.iter().map(|p| Vec3::new(p.u, p.v, 0.0)).collect();
            let curve = Curve3::Nurbs { degree: *degree, knots: knots.clone(), points, weights: weights.clone() };
            let along = curve.sample(ARC_TOLERANCE);
            along.windows(2).map(|w| line(P2::new(w[0].x, w[0].y), P2::new(w[1].x, w[1].y))).collect()
        }
    }
}
