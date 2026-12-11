//! Lasso outlines for the fill tool: the point-in-polygon test behind the lasso selection.

/// True when `p` is inside `poly` by the even-odd rule: a ray from `p` crosses the outline an
/// odd number of times. Works for convex and concave outlines and for self-touching ones
/// (a loop inside a loop counts as a hole). The outline closes itself from the last point to
/// the first. Fewer than three points enclose nothing. Points on the outline may go either way.
pub fn point_in_polygon(p: [f32; 2], poly: &[[f32; 2]]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        j = i;
    }
    inside
}
