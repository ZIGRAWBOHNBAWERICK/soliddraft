//! Fit spline: one control-point spline through or near picked points or a chain.

use super::*;

/// Samples taken along each line, arc and spline span of a chain.
const SAMPLES_PER_CURVE: usize = 32;

impl Sketch {
    /// Replaces picked points, or a connected chain of lines, arcs and splines in walking
    /// order, by one control-point spline within `tolerance` of them. Points stay as they
    /// are; a chain's curves become construction.
    pub(super) fn fit_spline(&mut self, ids: &[EntityId], tolerance: Option<f64>) -> Result<Vec<EntityId>> {
        let tolerance = tolerance.unwrap_or(crate::fit::FIT_TOLERANCE);
        if !tolerance.is_finite() || tolerance < 1e-6 {
            return refuse("the fit tolerance must be at least 0.000001 mm");
        }
        let selected = self.tool_selection(ids)?;
        let points: Vec<_> = selected
            .iter()
            .filter_map(|e| match e.kind {
                EntityKind::Point { p } => Some(p),
                _ => None,
            })
            .collect();
        let (samples, curves, ends) = if points.len() == selected.len() {
            let ends = [selected[0].id, selected[selected.len() - 1].id].map(|id| PointRef::new(id, 0));
            (points, Vec::new(), ends)
        } else if points.is_empty() {
            let samples = chain_samples(&selected)?;
            // The chain's own ends, where the spline starts and stops.
            let end = |e: &Entity, at: P2| {
                copy_endpoints(e)
                    .and_then(|ends| ends.into_iter().find(|(_, p)| p.dist(at) <= EPS))
                    .map(|(point, _)| point)
                    .expect("a chain ends on its curves' ends")
            };
            let ends = [end(&selected[0], samples[0]), end(&selected[selected.len() - 1], samples[samples.len() - 1])];
            (samples, selected.iter().map(|e| e.id).collect(), ends)
        } else {
            return refuse("fit a spline to points or to a chain of curves, not both");
        };
        let fitted = if curves.is_empty() {
            crate::fit::fit_points(&samples, tolerance)
        } else {
            crate::fit::fit_along(&samples, tolerance)
        };
        let controls = fitted.map_err(|error| ToolError(error.reason().into()))?;
        let last = controls.len() - 1;
        let spline = EntityKind::Spline { mode: crate::spline::SplineMode::Control, points: controls };
        let ids = self.add_tool_entities(vec![(spline, false)])?;
        for id in curves {
            self.entity_mut(id).expect("validated curve").construction = true;
        }
        // The spline stays on the ends of what it replaced when they move.
        for (index, point) in [(0, ends[0]), (last, ends[1])] {
            self.constrain(ConstraintKind::Coincident { a: PointRef::new(ids[0], index), b: point });
        }
        Ok(ids)
    }
}

/// Samples along a connected chain of lines, arcs and splines, picked in walking order.
fn chain_samples(chain: &[Entity]) -> Result<Vec<P2>> {
    let mut samples: Vec<P2> = Vec::new();
    for (index, e) in chain.iter().enumerate() {
        let mut along = curve_samples(&e.kind)?;
        let (first, last) = (along[0], *along.last().expect("a curve has samples"));
        match samples.last().copied() {
            None => {
                // The first curve runs towards the second.
                let next = chain.get(index + 1).map(|n| curve_ends(&n.kind)).transpose()?;
                if next.is_some_and(|[a, b]| first.dist(a) <= EPS || first.dist(b) <= EPS) {
                    along.reverse();
                }
            }
            Some(at) if first.dist(at) <= EPS => {}
            Some(at) if last.dist(at) <= EPS => along.reverse(),
            Some(_) => return refuse("pick the curves in order along one connected chain"),
        }
        let skip = usize::from(!samples.is_empty());
        samples.extend(along.into_iter().skip(skip));
    }
    Ok(samples)
}

fn curve_ends(kind: &EntityKind) -> Result<[P2; 2]> {
    let along = curve_samples(kind)?;
    Ok([along[0], *along.last().expect("a curve has samples")])
}

/// Samples from a curve's start to its end.
fn curve_samples(kind: &EntityKind) -> Result<Vec<P2>> {
    let steps = SAMPLES_PER_CURVE;
    Ok(match *kind {
        EntityKind::Line { a, b } => (0..=steps).map(|i| a.lerp(b, i as f64 / steps as f64)).collect(),
        EntityKind::Arc { center, start, end } => {
            let radius = center.dist(start);
            let from = (start - center).angle();
            let mut sweep = (end - center).angle() - from;
            if sweep <= 0.0 {
                sweep += std::f64::consts::TAU;
            }
            let mut out: Vec<_> = (0..=steps)
                .map(|i| center + P2::from_angle(from + sweep * i as f64 / steps as f64).scale(radius))
                .collect();
            // Keep the authored ends exactly.
            out[0] = start;
            out[steps] = end;
            out
        }
        EntityKind::Spline { mode, ref points } => {
            let spans =
                crate::spline::spans(mode, points).ok_or_else(|| ToolError("the spline is not valid".into()))?;
            let mut out = vec![spans[0].at(0.0)];
            for span in &spans {
                out.extend((1..=steps).map(|i| span.at(i as f64 / steps as f64)));
            }
            out
        }
        _ => return refuse("fit a spline to lines, arcs and splines, or to points"),
    })
}
