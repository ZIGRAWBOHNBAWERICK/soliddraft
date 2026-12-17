//! Least-squares spline fits within a stated tolerance: the offset of a spline, and a
//! spline through or near picked points or along a chain of curves.
//!
//! A fit is a control-point spline, the sketch's clamped uniform B-spline of degree at most
//! three, with its ends on the first and last samples. Each sample starts at a parameter
//! the caller knows to suit the curve: the source spline's own parameter for an offset,
//! arc length along a chain, centripetal spacing for picked points. Rounds of
//! tangent-distance minimisation then move each parameter to its sample's nearest point on
//! the fit and refit, measuring error along the fit's normal. The control count doubles
//! until every sample lies within the tolerance, then the gap to the largest count that
//! failed is halved, so a fit uses the fewest control points the search found.

use crate::P2;
use crate::spline::{self, BezierSpan, SplineMode};

/// How far a fitted spline may lie from what it follows, in mm.
pub const FIT_TOLERANCE: f64 = 1e-3;

/// The most control points a fit may use.
const MOST_CONTROLS: usize = 1024;

/// Offset samples taken on each span of the source spline.
const SAMPLES_PER_SPAN: usize = 48;

/// Most rounds of parameter correction for one control count.
const PARAMETER_ROUNDS: usize = 10;

/// Weight of the error along the fit's tangent, against one along its normal. A little
/// keeps each round stable while the parameters still slide.
const TANGENT_WEIGHT: f64 = 0.01;

/// Weight of the second-difference penalty, relative to one sample per control. It only
/// settles controls the samples leave free, so it moves a well-sampled fit by far less than
/// any tolerance.
const FAIRING: f64 = 1e-9;

/// Why a fit could not be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitError {
    /// Fewer than two distinct points, or points that are not finite.
    TooFewPoints,
    /// The offset reaches past the spline's tightest bend, where it would fold over.
    TooTight,
    /// The spline has a cusp or a zero-length span, with no direction to offset across.
    NoDirection,
    /// No fit within the tolerance was found below the control point limit.
    NotWithinTolerance,
}

impl FitError {
    /// Plain words for the person using the sketch.
    pub fn reason(self) -> &'static str {
        match self {
            FitError::TooFewPoints => "a fitted spline needs at least two distinct points",
            FitError::TooTight => "the offset is wider than the spline's tightest bend and would fold over",
            FitError::NoDirection => "the spline has a sharp point where it has no direction to offset across",
            FitError::NotWithinTolerance => "no spline fits within this tolerance; allow a larger one",
        }
    }
}

/// Parameters from 0 at the first sample to 1 at the last, spaced by each step's length
/// raised to `power`: 1 for chord length, 0.5 for centripetal spacing.
fn spaced_parameters(samples: &[P2], power: f64) -> Option<Vec<f64>> {
    let mut lengths = Vec::with_capacity(samples.len());
    let mut total = 0.0;
    lengths.push(0.0);
    for pair in samples.windows(2) {
        total += pair[0].dist(pair[1]).powf(power);
        lengths.push(total);
    }
    (total > f64::EPSILON && total.is_finite()).then(|| lengths.into_iter().map(|l| l / total).collect())
}

/// The nonzero basis functions of a clamped uniform B-spline with `count` controls and
/// degree `degree` at parameter `t` in [0, 1]: the first index and the values.
fn basis(count: usize, degree: usize, t: f64) -> (usize, Vec<f64>) {
    let end = (count - degree) as f64;
    let knot = |i: usize| -> f64 { (i.saturating_sub(degree) as f64).min(end) };
    let u = (t.clamp(0.0, 1.0) * end).min(end);
    let span = ((u.floor() as usize) + degree).min(count - 1);
    // Cox-de Boor on the span's degree + 1 functions.
    let mut values = vec![0.0; degree + 1];
    values[0] = 1.0;
    let mut left = vec![0.0; degree + 1];
    let mut right = vec![0.0; degree + 1];
    for j in 1..=degree {
        left[j] = u - knot(span + 1 - j);
        right[j] = knot(span + j) - u;
        let mut saved = 0.0;
        for r in 0..j {
            let denominator = right[r + 1] + left[j - r];
            let term = if denominator == 0.0 { 0.0 } else { values[r] / denominator };
            values[r] = saved + right[r + 1] * term;
            saved = left[j - r] * term;
        }
        values[j] = saved;
    }
    (span - degree, values)
}

/// A symmetric band matrix, kept by the lower band of each row.
struct Band {
    size: usize,
    width: usize,
    values: Vec<f64>,
}

impl Band {
    fn new(size: usize, width: usize) -> Self {
        Band { size, width, values: vec![0.0; size * (width + 1)] }
    }

    fn index(&self, i: usize, j: usize) -> usize {
        let (i, j) = if j > i { (j, i) } else { (i, j) };
        i * (self.width + 1) + (i - j)
    }

    fn get(&self, i: usize, j: usize) -> f64 {
        self.values[self.index(i, j)]
    }

    fn at(&mut self, i: usize, j: usize) -> &mut f64 {
        let index = self.index(i, j);
        &mut self.values[index]
    }

    /// Solves the system in place by Cholesky factorisation; None unless it is positive
    /// definite.
    fn solve(mut self, rhs: &mut [f64]) -> Option<()> {
        let (n, w) = (self.size, self.width);
        for i in 0..n {
            for j in i.saturating_sub(w)..=i {
                let mut sum = self.get(i, j);
                for m in i.saturating_sub(w).max(j.saturating_sub(w))..j {
                    sum -= self.get(i, m) * self.get(j, m);
                }
                if j == i {
                    if sum.is_nan() || sum <= 0.0 {
                        return None;
                    }
                    *self.at(i, i) = sum.sqrt();
                } else {
                    *self.at(i, j) = sum / self.get(j, j);
                }
            }
        }
        for i in 0..n {
            let known: f64 = (i.saturating_sub(w)..i).map(|m| self.get(i, m) * rhs[m]).sum();
            rhs[i] = (rhs[i] - known) / self.get(i, i);
        }
        for i in (0..n).rev() {
            let known: f64 = (i + 1..n.min(i + w + 1)).map(|k| self.get(k, i) * rhs[k]).sum();
            rhs[i] = (rhs[i] - known) / self.get(i, i);
        }
        rhs.iter().all(|v| v.is_finite()).then_some(())
    }
}

/// Least-squares controls for samples at the given parameters, with the ends on the first
/// and last samples. Without tangents each sample's error counts in full; with them, it
/// counts along the normal and only a little along the tangent.
fn solve_controls(samples: &[P2], parameters: &[f64], tangents: Option<&[P2]>, count: usize) -> Option<Vec<P2>> {
    let (first, last) = (samples[0], *samples.last()?);
    if count == 2 {
        return Some(vec![first, last]);
    }
    let degree = 3.min(count - 1);
    let inner = count - 2;
    // Unknowns interleave u and v of the inner controls.
    let mut normal = Band::new(2 * inner, 2 * degree + 1);
    let mut rhs = vec![0.0; 2 * inner];
    let fixed = |i: usize| match i {
        0 => Some(first),
        i if i == count - 1 => Some(last),
        _ => None,
    };
    // Adds one squared residual: a weighted sum of controls, read along `direction`, less
    // the target.
    let mut row = |terms: &[(usize, f64)], direction: P2, target: f64, weight: f64| {
        let mut residual = target;
        let mut columns = Vec::with_capacity(2 * terms.len());
        for &(i, value) in terms {
            match fixed(i) {
                Some(p) => residual -= value * direction.dot(p),
                None => {
                    columns.push((2 * (i - 1), value * direction.u));
                    columns.push((2 * (i - 1) + 1, value * direction.v));
                }
            }
        }
        for &(a, ca) in &columns {
            rhs[a] += weight * ca * residual;
            for &(b, cb) in &columns {
                if b <= a {
                    *normal.at(a, b) += weight * ca * cb;
                }
            }
        }
    };
    let axes = [(P2::new(1.0, 0.0), 1.0), (P2::new(0.0, 1.0), 1.0)];
    for (k, (&t, sample)) in parameters.iter().zip(samples).enumerate() {
        let (start, values) = basis(count, degree, t);
        let terms: Vec<_> = values.iter().enumerate().map(|(j, &v)| (start + j, v)).collect();
        let tangent = tangents.map_or(P2::ZERO, |all| all[k]);
        let directions = if tangent == P2::ZERO { axes } else { [(tangent.perp(), 1.0), (tangent, TANGENT_WEIGHT)] };
        for (direction, weight) in directions {
            row(&terms, direction, direction.dot(*sample), weight);
        }
    }
    let fairing = FAIRING * samples.len() as f64 / count as f64;
    for k in 1..count - 1 {
        for (direction, _) in axes {
            row(&[(k - 1, 1.0), (k, -2.0), (k + 1, 1.0)], direction, 0.0, fairing);
        }
    }
    normal.solve(&mut rhs)?;
    let mut controls = Vec::with_capacity(count);
    controls.push(first);
    controls.extend(rhs.chunks(2).map(|p| P2::new(p[0], p[1])));
    controls.push(last);
    Some(controls)
}

/// A point on spans at a parameter of the whole curve in [0, 1], with its first and second
/// derivatives by that parameter.
fn evaluate(spans: &[BezierSpan], t: f64) -> (P2, P2, P2) {
    let n = spans.len() as f64;
    let s = t.clamp(0.0, 1.0) * n;
    let index = (s.floor() as usize).min(spans.len() - 1);
    let local = s - index as f64;
    let span = &spans[index];
    (span.at(local), span.derivative(local).scale(n), span.second_derivative(local).scale(n * n))
}

/// The parameter near `t` where the curve comes closest to `target`, by Newton steps.
fn foot(spans: &[BezierSpan], mut t: f64, target: P2) -> f64 {
    for _ in 0..8 {
        let (p, d1, d2) = evaluate(spans, t);
        let r = p - target;
        let slope = d1.dot(d1) + r.dot(d2);
        if slope.is_nan() || slope <= 1e-300 {
            break;
        }
        let step = r.dot(d1) / slope;
        t = (t - step).clamp(0.0, 1.0);
        if step.abs() < 1e-15 {
            break;
        }
    }
    t
}

/// The fit with `count` controls from the starting parameters, and the largest distance
/// from a sample to it.
fn fit_with(samples: &[P2], start: &[f64], count: usize) -> Option<(Vec<P2>, f64)> {
    let mut parameters = start.to_vec();
    let mut tangents: Option<Vec<P2>> = None;
    let mut best: Option<(Vec<P2>, f64)> = None;
    for _ in 0..PARAMETER_ROUNDS {
        let Some(controls) = solve_controls(samples, &parameters, tangents.as_deref(), count) else { break };
        let Some(spans) = spans_of(&controls) else { break };
        let mut error = 0.0_f64;
        let mut along = Vec::with_capacity(samples.len());
        for (t, sample) in parameters.iter_mut().zip(samples) {
            *t = foot(&spans, *t, *sample);
            let (p, d1, _) = evaluate(&spans, *t);
            error = error.max(p.dist(*sample));
            along.push(if d1.len() > 1e-12 { d1.normalized() } else { P2::ZERO });
        }
        tangents = Some(along);
        let improved = best.as_ref().is_none_or(|(_, previous)| error < previous * 0.98);
        if best.as_ref().is_none_or(|(_, previous)| error < *previous) {
            best = Some((controls, error));
        }
        if !improved {
            break;
        }
    }
    best.filter(|(_, error)| error.is_finite())
}

/// Control points of a control-point spline within `tolerance` of every sample, with its
/// ends on the first and last samples. `parameters` rise from 0 to 1 along the samples.
pub fn fit_samples(samples: &[P2], parameters: &[f64], tolerance: f64) -> Result<Vec<P2>, FitError> {
    if samples.len() < 2
        || samples.len() != parameters.len()
        || samples.iter().any(|p| !p.u.is_finite() || !p.v.is_finite())
    {
        return Err(FitError::TooFewPoints);
    }
    let most = samples.len().min(MOST_CONTROLS);
    let meets = |count: usize| fit_with(samples, parameters, count).filter(|(_, error)| *error <= tolerance);
    let mut count = 4.min(most);
    let mut failed = 1;
    let found = loop {
        if let Some(fit) = meets(count) {
            break fit.0;
        }
        failed = count;
        if count == most {
            return Err(FitError::NotWithinTolerance);
        }
        count = (count * 2).min(most);
    };
    // Halve the gap between the largest count that failed and the one that passed.
    let (mut low, mut high, mut best) = (failed, count, found);
    while high - low > 1 {
        let middle = (low + high) / 2;
        match meets(middle) {
            Some((controls, _)) => (high, best) = (middle, controls),
            None => low = middle,
        }
    }
    Ok(best)
}

/// A control-point spline within `tolerance` of picked points, in order, from the first to
/// the last.
pub fn fit_points(points: &[P2], tolerance: f64) -> Result<Vec<P2>, FitError> {
    if points.iter().any(|p| !p.u.is_finite() || !p.v.is_finite()) {
        return Err(FitError::TooFewPoints);
    }
    let parameters = spaced_parameters(points, 0.5).ok_or(FitError::TooFewPoints)?;
    fit_samples(points, &parameters, tolerance)
}

/// A control-point spline within `tolerance` of samples taken along a curve, by chord
/// length.
pub fn fit_along(samples: &[P2], tolerance: f64) -> Result<Vec<P2>, FitError> {
    if samples.iter().any(|p| !p.u.is_finite() || !p.v.is_finite()) {
        return Err(FitError::TooFewPoints);
    }
    let parameters = spaced_parameters(samples, 1.0).ok_or(FitError::TooFewPoints)?;
    fit_samples(samples, &parameters, tolerance)
}

/// The fitted controls as a control-point spline's spans.
fn spans_of(controls: &[P2]) -> Option<Vec<BezierSpan>> {
    spline::spans(SplineMode::Control, controls)
}

/// The point `distance` to the left of a span at `t`, or None where it has no direction.
fn offset_point(span: &BezierSpan, t: f64, distance: f64) -> Option<P2> {
    let tangent = span.derivative(t);
    (tangent.len() > 1e-12).then(|| span.at(t) + tangent.normalized().perp().scale(distance))
}

/// Control points of a control-point spline within `tolerance` of the curve `distance` to
/// the left of the spline given by `mode` and `points`, left of its direction as for a
/// line's offset. The fit is checked both ways: every sample of the true offset lies within
/// the tolerance of the fit, and every sample of the fit lies the distance from the spline,
/// within the tolerance.
pub fn offset(mode: SplineMode, points: &[P2], distance: f64, tolerance: f64) -> Result<Vec<P2>, FitError> {
    offset_with(mode, points, distance, tolerance, None)
}

/// As [`offset`], trying `count` controls first so a refit of a linked offset keeps its
/// points where it can.
pub fn offset_with(
    mode: SplineMode,
    points: &[P2],
    distance: f64,
    tolerance: f64,
    count: Option<usize>,
) -> Result<Vec<P2>, FitError> {
    let source = spline::spans(mode, points).ok_or(FitError::TooFewPoints)?;
    // The offset folds where the curvature times the distance reaches one.
    for span in &source {
        for i in 0..=SAMPLES_PER_SPAN {
            let t = i as f64 / SAMPLES_PER_SPAN as f64;
            let (d1, d2) = (span.derivative(t), span.second_derivative(t));
            let speed = d1.len();
            if speed <= 1e-12 {
                return Err(FitError::NoDirection);
            }
            let curvature = d1.cross(d2) / speed.powi(3);
            if 1.0 - curvature * distance < 0.05 {
                return Err(FitError::TooTight);
            }
        }
    }
    // Samples of the true offset, each at its source parameter.
    let samples = |per_span: usize| -> Result<(Vec<P2>, Vec<f64>), FitError> {
        let mut out = Vec::with_capacity(source.len() * per_span + 1);
        let mut at = Vec::with_capacity(source.len() * per_span + 1);
        for (index, span) in source.iter().enumerate() {
            let first = if index == 0 { 0 } else { 1 };
            for i in first..=per_span {
                let t = i as f64 / per_span as f64;
                out.push(offset_point(span, t, distance).ok_or(FitError::NoDirection)?);
                at.push((index as f64 + t) / source.len() as f64);
            }
        }
        Ok((out, at))
    };
    let (fitted, parameters) = samples(SAMPLES_PER_SPAN)?;
    let (check, _) = samples(4 * SAMPLES_PER_SPAN)?;
    let within = |controls: &[P2]| -> bool {
        let Some(fit) = spans_of(controls) else { return false };
        let near_fit = check.iter().all(|p| spline::nearest_spans(&fit, *p).point.dist(*p) <= tolerance);
        let at_distance = fit.iter().all(|span| {
            (0..=SAMPLES_PER_SPAN).all(|i| {
                let p = span.at(i as f64 / SAMPLES_PER_SPAN as f64);
                (spline::nearest_spans(&source, p).point.dist(p) - distance.abs()).abs() <= tolerance
            })
        });
        near_fit && at_distance
    };
    if let Some(count) = count.filter(|&c| c >= 2 && c <= fitted.len())
        && let Some((controls, _)) = fit_with(&fitted, &parameters, count)
        && within(&controls)
    {
        return Ok(controls);
    }
    // Fit the samples tighter than the tolerance, so the fit stays within it between them.
    let mut target = tolerance * 0.8;
    for _ in 0..3 {
        let controls = fit_samples(&fitted, &parameters, target)?;
        if within(&controls) {
            return Ok(controls);
        }
        target /= 2.0;
    }
    Err(FitError::NotWithinTolerance)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distance_to(controls: &[P2], p: P2) -> f64 {
        spline::nearest_spans(&spans_of(controls).unwrap(), p).point.dist(p)
    }

    #[test]
    fn points_on_a_cubic_fit_exactly_with_four_controls() {
        let cubic = [P2::new(0.0, 0.0), P2::new(1.0, 2.0), P2::new(3.0, 2.0), P2::new(4.0, 0.0)];
        let span = &spline::spans(SplineMode::Control, &cubic).unwrap()[0];
        let samples: Vec<_> = (0..=40).map(|i| span.at(i as f64 / 40.0)).collect();
        let fit = fit_along(&samples, 1e-6).unwrap();
        assert_eq!(fit.len(), 4, "{fit:?}");
        for (a, b) in fit.iter().zip(&cubic) {
            assert!(a.dist(*b) < 1e-4, "{fit:?}");
        }
    }

    #[test]
    fn a_wave_fits_within_each_tolerance_and_tighter_takes_more_controls() {
        let samples: Vec<_> = (0..=200).map(|i| P2::new(i as f64 * 0.1, (i as f64 * 0.1).sin() * 3.0)).collect();
        let even: Vec<_> = (0..=200).map(|i| i as f64 / 200.0).collect();
        let mut previous = 0;
        for tolerance in [1e-1, 1e-2, 1e-3, 1e-4] {
            let fit = fit_samples(&samples, &even, tolerance).unwrap();
            for p in &samples {
                assert!(distance_to(&fit, *p) <= tolerance * 1.01, "{tolerance}");
            }
            assert!(fit.len() >= previous && fit.len() < 80, "{tolerance}: {}", fit.len());
            previous = fit.len();
        }
        // Picked points along the same wave, spaced by their own centripetal lengths.
        let picked: Vec<_> = samples.iter().step_by(10).copied().collect();
        let fit = fit_points(&picked, 1e-3).unwrap();
        for p in &picked {
            assert!(distance_to(&fit, *p) <= 1e-3 * 1.01);
        }
    }

    #[test]
    fn two_points_fit_a_line_and_one_point_is_refused() {
        assert_eq!(fit_points(&[P2::new(0.0, 0.0), P2::new(2.0, 1.0)], 1e-3).unwrap().len(), 2);
        assert_eq!(fit_points(&[P2::new(1.0, 1.0)], 1e-3), Err(FitError::TooFewPoints));
        assert_eq!(fit_points(&[P2::new(1.0, 1.0), P2::new(1.0, 1.0)], 1e-3), Err(FitError::TooFewPoints));
    }

    #[test]
    fn an_offset_lies_its_distance_from_the_spline_on_either_side() {
        let points = [P2::new(0.0, 0.0), P2::new(10.0, 15.0), P2::new(25.0, -5.0), P2::new(40.0, 10.0)];
        let source = spline::spans(SplineMode::Fit, &points).unwrap();
        for distance in [2.0, -2.0] {
            let controls = offset(SplineMode::Fit, &points, distance, FIT_TOLERANCE).unwrap();
            let fit = spans_of(&controls).unwrap();
            for span in &fit {
                for i in 0..=64 {
                    let p = span.at(i as f64 / 64.0);
                    let gap = spline::nearest_spans(&source, p).point.dist(p);
                    assert!((gap - 2.0).abs() <= FIT_TOLERANCE, "{distance}: {gap}");
                }
            }
            // Left of the direction for a positive distance.
            let start = source[0].at(0.0);
            let side = source[0].derivative(0.0).cross(controls[0] - start);
            assert_eq!(side > 0.0, distance > 0.0);
        }
    }

    #[test]
    fn an_offset_past_the_tightest_bend_is_refused() {
        // A tight hairpin: radius of curvature near 1 at its tip.
        let points = [P2::new(0.0, 0.0), P2::new(1.0, 1.0), P2::new(0.0, 2.0)];
        assert_eq!(offset(SplineMode::Fit, &points, 5.0, FIT_TOLERANCE), Err(FitError::TooTight));
        assert!(offset(SplineMode::Fit, &points, -5.0, FIT_TOLERANCE).is_ok());
    }

    #[test]
    fn a_refit_with_the_same_count_keeps_the_points() {
        let points = [P2::new(0.0, 0.0), P2::new(10.0, 5.0), P2::new(20.0, 0.0)];
        let first = offset(SplineMode::Control, &points, 1.0, FIT_TOLERANCE).unwrap();
        let again = offset_with(SplineMode::Control, &points, 1.0, FIT_TOLERANCE, Some(first.len())).unwrap();
        assert_eq!(first.len(), again.len());
        for (a, b) in first.iter().zip(&again) {
            assert!(a.dist(*b) < 1e-9);
        }
    }
}
