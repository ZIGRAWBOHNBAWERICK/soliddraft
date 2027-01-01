//! What a curve's points say of it.

use soliddraft_kernel_api::Vec3;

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
}
