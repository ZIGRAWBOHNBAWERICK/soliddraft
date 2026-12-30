//! One whole four-sided freeform sheet, kept with its spline so that it can be offset or extended
//! again. The engine holds the sheet as a body and moves its spline; the extension is made here.

use catallax_numbers::{Decider, Rational, Refusal, Sign};
use catallax_shapes::spline_tools::{RationalPoint, RationalSplineCurve, RationalSplineSurface};
use catallax_shapes::{Curve, RationalPatch, Surface};
use catallax_topology::Sense;
use catallax_topology::numerical::{
    CopyTag, NumericalBody, NumericalDefinition, NumericalEdge, NumericalFace, NumericalOptions, NumericalTrim,
    NumericalVertex, build_surface,
};
use catallax_trace::{spline, surface_extend, vector::Vector2};

pub(crate) struct Sheet {
    source: RationalSplineSurface,
    body: NumericalBody,
}

fn failure(detail: impl Into<String>) -> Refusal {
    Refusal::new("surface-body.construction", detail)
}

fn domain(source: &RationalSplineSurface) -> [[Rational; 2]; 2] {
    source.domain().map(|axis| axis.map(Clone::clone))
}

/// The edge of the patch on one side, run round the patch from 0 to 1.
fn boundary(source: &RationalSplineSurface, side: usize, dec: &mut Decider) -> Result<RationalSplineCurve, Refusal> {
    let [u, v] = source.control_count();
    let axis = side % 2;
    let indices: Vec<_> = match side {
        0 => (0..u).map(|i| i * v).collect(),
        1 => (0..v).map(|j| (u - 1) * v + j).collect(),
        2 => (0..u).map(|i| i * v + v - 1).collect(),
        _ => (0..v).collect(),
    };
    dec.charge_work((indices.len() * 4) as u64)?;
    let curve = RationalSplineCurve::new(
        source.degrees()[axis],
        source.knots()[axis].to_vec(),
        indices.iter().map(|i| source.controls()[*i].clone()).collect(),
        indices.iter().map(|i| source.weights()[*i].clone()).collect(),
        dec,
    )?;
    let curve = if side >= 2 { curve.reversed(dec)? } else { curve };
    curve.reparameterized([&Rational::zero(), &Rational::one()], dec)
}

fn definition(name: &str, source: &RationalSplineSurface, dec: &mut Decider) -> Result<NumericalDefinition, Refusal> {
    let [[a, b], [c, d]] = domain(source);
    let uv = [[a.clone(), c.clone()], [b.clone(), c], [b, d.clone()], [a, d]];
    let [u, v] = source.control_count();
    let vertices = [0, (u - 1) * v, u * v - 1, v - 1]
        .into_iter()
        .enumerate()
        .map(|(i, at)| NumericalVertex { key: format!("{name}/corner/{i}"), position: source.controls()[at].clone() })
        .collect();
    let mut edges = Vec::new();
    let mut trims = Vec::new();
    for i in 0..4 {
        let next = (i + 1) % 4;
        edges.push(NumericalEdge {
            key: format!("{name}/boundary/{i}"),
            curve: Curve::BSpline(boundary(source, i, dec)?.to_curve(dec)?),
            vertices: [i, next],
            parameters: [Rational::zero(), Rational::one()],
        });
        trims.push(NumericalTrim {
            tag: CopyTag::Independent,
            edge: i,
            sense: Sense::Same,
            uv: [uv[i].clone(), uv[next].clone()],
        });
    }
    let surface = Surface::BSpline(RationalPatch::new(source.to_surface(dec)?, dec)?.into());
    let face = NumericalFace { key: name.into(), surface, sense: Sense::Same, loops: vec![trims] };
    Ok(NumericalDefinition { name: name.into(), vertices, edges, faces: vec![face] })
}

impl Sheet {
    pub(crate) fn new(
        name: &str,
        source: RationalSplineSurface,
        options: NumericalOptions,
        dec: &mut Decider,
    ) -> Result<Self, Refusal> {
        let source = source.into_clamped(dec)?;
        let body = build_surface(definition(name, &source, dec)?, options, dec)?;
        Ok(Self { source, body })
    }

    pub(crate) fn surface(&self) -> &RationalSplineSurface {
        &self.source
    }

    pub(crate) fn body(&self) -> &NumericalBody {
        &self.body
    }

    /// The sheet continued along its tangent past one side, to a parameter outside its domain.
    /// The exact strip keeps the old patch as it is. Where that strip would need a weight that is
    /// not positive, SMLib's strip in binary64 is taken instead.
    pub(crate) fn extend(&self, axis: usize, target: &Rational, dec: &mut Decider) -> Result<Self, Refusal> {
        exact_extension(&self.source, axis, target, dec)
            .and_then(|strip| self.with(strip, dec))
            .or_else(|_| self.with(binary64_extension(&self.source, axis, target, dec)?, dec))
    }

    fn with(&self, source: RationalSplineSurface, dec: &mut Decider) -> Result<Self, Refusal> {
        let source = source.into_clamped(dec)?;
        let definition = definition(&self.body.definition().name, &source, dec)?;
        let body = self.body.rebuild(definition, self.body.options().clone(), dec)?;
        Ok(Self { source, body })
    }
}

/// SMLib's `N_SrfExtendByParamDist` for `NL_G1R` in exact arithmetic: one new span of the
/// surface's degree, the degree-elevated line from each row's end control along the row's last
/// leg. The leg is continued in homogeneous coordinates, so the strip joins the old patch C1 and
/// one copy of the old end knot goes without changing the patch.
fn exact_extension(
    source: &RationalSplineSurface,
    axis: usize,
    target: &Rational,
    dec: &mut Decider,
) -> Result<RationalSplineSurface, Refusal> {
    let at_start = target < source.domain()[axis][0];
    let degree = source.degrees()[axis];
    let counts = source.control_count();
    let (along, across) = (counts[axis], counts[1 - axis]);
    let new_along = along + degree - 1;
    dec.charge_work((new_along * across * 9) as u64)?;
    let knots = source.knots()[axis];
    let last = knots.len() - 1;
    let ends = std::iter::repeat_n(target.clone(), degree + 1);
    let new_knots: Vec<Rational> = if at_start {
        ends.chain(knots[2..].iter().cloned()).collect()
    } else {
        knots[..last - 1].iter().cloned().chain(ends).collect()
    };
    // How many lengths of each row's end leg the strip reaches, so that the derivative at the old
    // end is kept.
    let share = if at_start {
        &(&knots[0] - target) / &(&knots[degree + 1] - &knots[0])
    } else {
        &(target - &knots[last]) / &(&knots[last] - &knots[last - degree - 1])
    };
    let step = &Rational::from_i64(degree as i64) * &share;
    let homogeneous = |line: usize, at: usize| -> [Rational; 4] {
        let i = if axis == 0 { at * across + line } else { line * along + at };
        let ([x, y, z], w) = (&source.controls()[i], &source.weights()[i]);
        [x * w, y * w, z * w, w.clone()]
    };
    let (edge, inner) = if at_start { (0, 1) } else { (along - 1, along - 2) };
    let rows: Vec<Vec<[Rational; 4]>> = (0..across)
        .map(|line| {
            let (from, to) = (homogeneous(line, inner), homogeneous(line, edge));
            let reached = |lengths: &Rational| -> [Rational; 4] {
                std::array::from_fn(|k| &to[k] + &(lengths * &(&to[k] - &from[k])))
            };
            // From the old end outwards, without the old end control, which goes with its knot.
            let strip = (1..=degree).map(|k| {
                let part = Rational::from_ratio(k as i64, degree as i64).expect("a positive degree");
                reached(&(&step * &part))
            });
            let old = (0..along).filter(|at| *at != edge).map(|at| homogeneous(line, at));
            if at_start { strip.rev().chain(old).collect() } else { old.chain(strip).collect() }
        })
        .collect();
    let new_counts = if axis == 0 { [new_along, across] } else { [across, new_along] };
    let mut points: Vec<RationalPoint> = Vec::new();
    let mut weights = Vec::new();
    for i in 0..new_counts[0] {
        for j in 0..new_counts[1] {
            let [x, y, z, w] = if axis == 0 { &rows[j][i] } else { &rows[i][j] };
            if w.sign() != Sign::Positive {
                return Err(failure("extension weight is not positive"));
            }
            points.push([x / w, y / w, z / w]);
            weights.push(w.clone());
        }
    }
    let mut all_knots = source.knots().map(<[_]>::to_vec);
    all_knots[axis] = new_knots;
    RationalSplineSurface::new(source.degrees(), all_knots, new_counts, points, weights, dec)
}

/// SMLib's own extension in binary64, cut at the target and carried back to the exact domain.
fn binary64_extension(
    source: &RationalSplineSurface,
    axis: usize,
    target: &Rational,
    dec: &mut Decider,
) -> Result<RationalSplineSurface, Refusal> {
    let domains = domain(source);
    let before = target < &domains[axis][0];
    // SMLib goes out nine tenths of the domain at a time. Each step is paid for before it is made.
    let mut extent = domains[axis].clone();
    let degree = source.degrees()[axis];
    let mut count = source.control_count()[axis];
    while target < &extent[0] || target > &extent[1] {
        count += degree;
        let size = count * source.control_count()[1 - axis];
        dec.charge_work((size * (degree + 1) * (degree + 1) * 8 + 4) as u64)?;
        let step = &(&extent[1] - &extent[0]) * &Rational::from_ratio(9, 10).expect("a constant");
        if before {
            extent[0] = &extent[0] - &step;
        } else {
            extent[1] = &extent[1] + &step;
        }
    }
    let floats = domains.each_ref().map(|d| d.each_ref().map(Rational::to_f64_nearest));
    let controls = source.controls().iter().zip(source.weights()).map(|([x, y, z], w)| spline::ControlPoint {
        coordinates: [(x * w).to_f64_nearest(), (y * w).to_f64_nearest(), (z * w).to_f64_nearest(), w.to_f64_nearest()],
    });
    let raw = spline::BSplineSurface::new(
        source.degrees(),
        source.knots().map(|k| k.iter().map(Rational::to_f64_nearest).collect()),
        source.control_count(),
        controls.collect(),
    )
    .map_err(|e| failure(format!("extension input: {e:?}")))?;
    let mut uv = floats.map(|[low, high]| (low + high) * 0.5);
    let share = &(target - &domains[axis][0]) / &(&domains[axis][1] - &domains[axis][0]);
    let mapped = floats[axis][0] + share.to_f64_nearest() * (floats[axis][1] - floats[axis][0]);
    uv[axis] = if before { mapped.next_down() } else { mapped.next_up() };
    let mut extension = None;
    surface_extend::evaluate_unbounded(&raw, &mut extension, Vector2::new(uv[0], uv[1]))
        .map_err(|e| failure(format!("tangent extension: {e:?}")))?;
    let extended = extension
        .ok_or_else(|| failure("the surface closes on itself"))?
        .surface()
        .map_err(|e| failure(format!("extension result: {e:?}")))?;
    dec.charge_work((extended.control_points().len() * 4) as u64)?;
    let rational = |x| Rational::from_f64_exact(x).ok_or_else(|| failure("extension is not finite"));
    let mut knots = [Vec::new(), Vec::new()];
    for (a, out) in knots.iter_mut().enumerate() {
        let (low, high) = (rational(floats[a][0])?, rational(floats[a][1])?);
        let scale = &(&domains[a][1] - &domains[a][0]) / &(&high - &low);
        for x in extended.knots()[a] {
            out.push(&domains[a][0] + &(&(&rational(*x)? - &low) * &scale));
        }
    }
    let mut points: Vec<RationalPoint> = Vec::new();
    let mut weights = Vec::new();
    for control in extended.control_points() {
        let (p, w) = control.get(spline::PointForm::Euclidean);
        points.push([rational(p.x)?, rational(p.y)?, rational(p.z)?]);
        weights.push(rational(w)?);
    }
    let candidate = RationalSplineSurface::new(extended.degrees(), knots, extended.counts(), points, weights, dec)?;
    let mut wanted = domains;
    wanted[axis][usize::from(!before)] = target.clone();
    candidate.extracted(wanted.each_ref().map(|a| a.each_ref()), dec)
}

#[cfg(test)]
mod tests {
    use catallax_numbers::with_operation_budget;

    use super::*;

    fn q(text: &str) -> Rational {
        Rational::parse(text).unwrap()
    }

    /// A biquadratic saddle with a knot inside along u.
    fn saddle(weight: impl Fn(i64, i64) -> Rational, dec: &mut Decider) -> Sheet {
        let grid = || (0..4i64).flat_map(|i| (0..3i64).map(move |j| (i, j)));
        let controls = grid()
            .map(|(i, j)| [Rational::from_i64(i), Rational::from_i64(j), Rational::from_ratio(i * j, 8).unwrap()])
            .collect();
        let weights = grid().map(|(i, j)| weight(i, j)).collect();
        let knots =
            [["0", "0", "0", "1/2", "1", "1", "1"].map(q).to_vec(), ["0", "0", "0", "1", "1", "1"].map(q).to_vec()];
        let source = RationalSplineSurface::new([2, 2], knots, [4, 3], controls, weights, dec).unwrap();
        let options = NumericalOptions { tolerance_mm: q("1/100000"), vertex_tolerance_mm: None };
        Sheet::new("panel", source, options, dec).unwrap()
    }

    /// An extension keeps the old patch exactly and continues each row along its last leg.
    #[test]
    fn an_extended_sheet_keeps_its_old_patch() {
        with_operation_budget(100_000_000, || {
            let dec = &mut Decider::default();
            let sheet = saddle(|i, j| q(if (i, j) == (1, 1) { "2" } else { "1" }), dec);
            let samples = ["0", "1/7", "1/2", "3/4", "1"].map(q);
            for (axis, target) in [(0, "3/2"), (0, "-1/8"), (1, "5/4"), (1, "-1/4")] {
                let target = q(target);
                let extended = sheet.extend(axis, &target, dec).unwrap();
                let side = usize::from(target > q("1"));
                assert_eq!(extended.surface().domain()[axis][side], &target);
                for (u, v) in samples.iter().flat_map(|u| samples.iter().map(move |v| (u, v))) {
                    let [before, after] = [&sheet, &extended].map(|s| s.surface().point_at(u, v, dec).unwrap());
                    assert_eq!(before, after);
                }
            }
            // Two lengths of the last leg of the row at v = 0, from (2, 0, 0) to (3, 0, 0).
            let extended = sheet.extend(0, &q("3/2"), dec).unwrap();
            assert_eq!(extended.surface().point_at(&q("3/2"), &q("0"), dec).unwrap(), ["5", "0", "0"].map(q));
        });
    }

    /// Where the exact strip would need a weight that is not positive the sheet still extends.
    #[test]
    fn a_sheet_whose_weights_fall_towards_its_end_still_extends() {
        for (at, weight, target) in [(3, "1/2", "5/4"), (3, "1/2", "3"), (2, "3/2", "3/2")] {
            with_operation_budget(100_000_000, || {
                let dec = &mut Decider::default();
                let sheet = saddle(|i, _| q(if i == at { weight } else { "1" }), dec);
                assert!(exact_extension(sheet.surface(), 0, &q(target), dec).is_err());
                let extended = sheet.extend(0, &q(target), dec).unwrap();
                assert_eq!(extended.surface().domain()[0][1], &q(target));
            });
        }
    }
}
