//! 2D planar geometry backing `ProtectedRegion.intersects`.
//!
//! Java WorldGuard defers the expensive overlap test to
//! `java.awt.geom.Area#intersect`, which is only ever consumed as
//! `!area.isEmpty()`. Reproducing AWT's full curve boolean-op machinery is not
//! necessary for that question: for simple polygons the intersection has
//! non-zero area exactly when the subject, clipped by a *convex* decomposition
//! of the clip shape, yields a polygon with non-zero area.
//!
//! So: decompose the clip shape into convex pieces (a rectangle is already
//! convex; a polygon is ear-clipped), Sutherland-Hodgman clip the subject by
//! each piece, and report non-empty if any clip has non-zero shoelace area.
//! Touching-only overlaps clip to a degenerate zero-area polygon and are
//! therefore reported empty, which is what AWT normalises to as well.

/// An axis-aligned rectangle in the X-Z plane, mirroring `java.awt.Rectangle`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub z: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, z: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            z,
            width,
            height,
        }
    }

    pub fn min_x(&self) -> f64 {
        self.x.min(self.x + self.width)
    }

    pub fn max_x(&self) -> f64 {
        self.x.max(self.x + self.width)
    }

    pub fn min_z(&self) -> f64 {
        self.z.min(self.z + self.height)
    }

    pub fn max_z(&self) -> f64 {
        self.z.max(self.z + self.height)
    }
}

/// A simple polygon in the X-Z plane, mirroring `java.awt.Polygon`.
#[derive(Clone, Debug, PartialEq)]
pub struct Polygon {
    pub points: Vec<(f64, f64)>,
}

impl Polygon {
    pub fn new(points: Vec<(f64, f64)>) -> Self {
        Self { points }
    }

    /// The four corners of this polygon's bounding box, counter-clockwise.
    fn bbox(&self) -> Option<Rect> {
        let mut min_x = f64::INFINITY;
        let mut min_z = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_z = f64::NEG_INFINITY;
        for &(x, z) in &self.points {
            min_x = min_x.min(x);
            min_z = min_z.min(z);
            max_x = max_x.max(x);
            max_z = max_z.max(z);
        }
        if self.points.is_empty() {
            return None;
        }
        Some(Rect::new(min_x, min_z, max_x - min_x, max_z - min_z))
    }
}

/// A planar shape; the subset of `java.awt.geom.Area`'s inputs WorldGuard builds.
#[derive(Clone, Debug)]
pub enum Shape {
    Empty,
    Rect(Rect),
    Polygon(Polygon),
}

impl Shape {
    /// Whether `self` and `other` share a region of non-zero area.
    ///
    /// This is `!new Area(this).intersect(new Area(other)).isEmpty()`.
    pub fn intersects(&self, other: &Shape) -> bool {
        let (Some(a_bbox), Some(b_bbox)) = (self.bbox(), other.bbox()) else {
            return false;
        };
        if a_bbox.max_x() <= b_bbox.min_x()
            || b_bbox.max_x() <= a_bbox.min_x()
            || a_bbox.max_z() <= b_bbox.min_z()
            || b_bbox.max_z() <= a_bbox.min_z()
        {
            return false;
        }

        let subject = self.to_polygon();
        let Some(subject) = subject else {
            return false;
        };
        if subject.len() < 3 {
            return false;
        }

        for piece in other.convex_pieces() {
            let clipped = clip_convex(&subject, &piece);
            if clipped.len() >= 3 && shoelace(&clipped).abs() > f64::EPSILON {
                return true;
            }
        }
        false
    }

    /// The outline as a vertex ring, or `None` when empty or degenerate.
    fn to_polygon(&self) -> Option<Vec<(f64, f64)>> {
        match self {
            Shape::Empty => None,
            Shape::Rect(r) => {
                if r.width == 0.0 || r.height == 0.0 {
                    return None;
                }
                let (x0, x1) = (r.min_x(), r.max_x());
                let (z0, z1) = (r.min_z(), r.max_z());
                Some(vec![(x0, z0), (x1, z0), (x1, z1), (x0, z1)])
            }
            Shape::Polygon(p) => {
                if p.points.len() < 3 {
                    return None;
                }
                Some(p.points.clone())
            }
        }
    }

    /// A decomposition of this shape into convex counter-clockwise rings.
    fn convex_pieces(&self) -> Vec<Vec<(f64, f64)>> {
        let Some(ring) = self.to_polygon() else {
            return Vec::new();
        };
        ear_clip(&ring)
    }

    fn bbox(&self) -> Option<Rect> {
        match self {
            Shape::Empty => None,
            Shape::Rect(r) => Some(*r),
            Shape::Polygon(p) => p.bbox(),
        }
    }
}

fn shoelace(points: &[(f64, f64)]) -> f64 {
    let mut sum = 0.0;
    for i in 0..points.len() {
        let (x1, z1) = points[i];
        let (x2, z2) = points[(i + 1) % points.len()];
        sum += x1 * z2 - x2 * z1;
    }
    sum / 2.0
}

/// Ear-clipping decomposition into convex triangles.
///
/// Returns the input ring unchanged when it is already convex, which keeps the
/// common (rectangle, convex polygon) case exact and allocation-light.
fn ear_clip(ring: &[(f64, f64)]) -> Vec<Vec<(f64, f64)>> {
    let mut vertices: Vec<(f64, f64)> = ring.to_vec();
    // Ear clipping assumes counter-clockwise winding; reverse if needed.
    if shoelace(&vertices) < 0.0 {
        vertices.reverse();
    }
    if vertices.len() < 3 {
        return Vec::new();
    }

    let mut pieces = Vec::new();
    let mut guard = vertices.len() * vertices.len() + 8;
    while vertices.len() > 3 && guard > 0 {
        guard -= 1;
        let Some(ear) = find_ear(&vertices) else {
            // Degenerate or self-intersecting ring: fall back to the whole
            // polygon so callers still get a usable (if possibly wrong)
            // clip rather than an empty result.
            return vec![vertices];
        };
        let n = vertices.len();
        let (a, b, c) = (
            vertices[(ear + n - 1) % n],
            vertices[ear],
            vertices[(ear + 1) % n],
        );
        pieces.push(vec![a, b, c]);
        vertices.remove(ear);
    }
    if vertices.len() == 3 {
        pieces.push(vertices);
    }
    pieces
}

fn find_ear(vertices: &[(f64, f64)]) -> Option<usize> {
    let n = vertices.len();
    for i in 0..n {
        let prev = vertices[(i + n - 1) % n];
        let cur = vertices[i];
        let next = vertices[(i + 1) % n];

        let cross = (cur.0 - prev.0) * (next.1 - prev.1) - (cur.1 - prev.1) * (next.0 - prev.0);
        if cross <= 0.0 {
            continue; // reflex or collinear vertex
        }

        let contains_point = |p: (f64, f64)| point_in_triangle(p, prev, cur, next);
        if vertices
            .iter()
            .enumerate()
            .any(|(j, &p)| j != (i + n - 1) % n && j != i && j != (i + 1) % n && contains_point(p))
        {
            continue;
        }
        return Some(i);
    }
    None
}

fn point_in_triangle(p: (f64, f64), a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> bool {
    let d1 = cross_product(p, a, b);
    let d2 = cross_product(p, b, c);
    let d3 = cross_product(p, c, a);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

fn cross_product(o: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

/// Sutherland-Hodgman clipping of `subject` against a counter-clockwise
/// convex `clip` ring.
fn clip_convex(subject: &[(f64, f64)], clip: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut output = subject.to_vec();
    for i in 0..clip.len() {
        if output.is_empty() {
            break;
        }
        let a = clip[i];
        let b = clip[(i + 1) % clip.len()];
        let input = output;
        output = Vec::with_capacity(input.len() + 2);

        for j in 0..input.len() {
            let cur = input[j];
            let prev = input[(j + input.len() - 1) % input.len()];
            let cur_in = is_inside_edge(cur, a, b);
            let prev_in = is_inside_edge(prev, a, b);

            if cur_in {
                if !prev_in {
                    if let Some(p) = line_intersection(prev, cur, a, b) {
                        output.push(p);
                    }
                }
                output.push(cur);
            } else if prev_in {
                if let Some(p) = line_intersection(prev, cur, a, b) {
                    output.push(p);
                }
            }
        }
    }
    output
}

/// A point is inside a counter-clockwise edge when it is left of it.
fn is_inside_edge(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> bool {
    cross_product(a, b, p) >= 0.0
}

fn line_intersection(
    p1: (f64, f64),
    p2: (f64, f64),
    p3: (f64, f64),
    p4: (f64, f64),
) -> Option<(f64, f64)> {
    let d = (p1.0 - p2.0) * (p3.1 - p4.1) - (p1.1 - p2.1) * (p3.0 - p4.0);
    if d == 0.0 {
        return None;
    }
    let t = ((p1.0 - p3.0) * (p3.1 - p4.1) - (p1.1 - p3.1) * (p3.0 - p4.0)) / d;
    Some((p1.0 + t * (p2.0 - p1.0), p1.1 + t * (p2.1 - p1.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, z: i32, w: i32, h: i32) -> Shape {
        Shape::Rect(Rect::new(x as f64, z as f64, w as f64, h as f64))
    }

    fn square(size: i32) -> Shape {
        rect(0, 0, size, size)
    }

    #[test]
    fn overlapping_rects_intersect() {
        assert!(rect(0, 0, 10, 10).intersects(&rect(5, 5, 10, 10)));
        assert!(rect(0, 0, 10, 10).intersects(&rect(0, 0, 10, 10)));
    }

    #[test]
    fn disjoint_rects_do_not_intersect() {
        assert!(!rect(0, 0, 10, 10).intersects(&rect(20, 20, 10, 10)));
        assert!(!rect(0, 0, 10, 10).intersects(&rect(11, 0, 10, 10)));
    }

    #[test]
    fn edge_touching_rects_are_empty() {
        // AWT normalises a shared-edge overlap to an empty Area.
        assert!(!rect(0, 0, 10, 10).intersects(&rect(10, 0, 10, 10)));
        assert!(!rect(0, 0, 10, 10).intersects(&rect(0, 10, 10, 10)));
    }

    #[test]
    fn polygon_inside_rect_intersects() {
        let poly = Shape::Polygon(Polygon::new(vec![
            (2.0, 2.0),
            (5.0, 2.0),
            (5.0, 5.0),
            (2.0, 5.0),
        ]));
        assert!(rect(0, 0, 10, 10).intersects(&poly));
        // A 3x3 rect at the origin still shares the 1x1 area from (2,2), so
        // only a genuinely disjoint rect fails to intersect.
        assert!(rect(0, 0, 3, 3).intersects(&poly));
        assert!(!rect(6, 6, 3, 3).intersects(&poly));
    }

    #[test]
    fn convex_polygon_vs_rect() {
        // Triangle covering (0,0)-(10,0)-(0,10) overlaps a rect at (5,5).
        let tri = Shape::Polygon(Polygon::new(vec![(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)]));
        assert!(rect(4, 4, 5, 5).intersects(&tri));
        assert!(!rect(6, 6, 5, 5).intersects(&tri));
    }

    #[test]
    fn concave_polygon_uses_ear_clipping() {
        // "L" shape: the missing quadrant must not be reported as overlap.
        let l = Shape::Polygon(Polygon::new(vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 3.0),
            (3.0, 3.0),
            (3.0, 10.0),
            (0.0, 10.0),
        ]));
        assert!(l.intersects(&rect(1, 1, 1, 1)));
        assert!(!l.intersects(&rect(8, 8, 2, 2)));
        assert!(l.intersects(&rect(8, 1, 1, 1)));
    }

    #[test]
    fn empty_shape_never_intersects() {
        assert!(!Shape::Empty.intersects(&square(10)));
        assert!(!square(10).intersects(&Shape::Empty));
    }
}
