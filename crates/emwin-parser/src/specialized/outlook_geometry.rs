//! Reconstruct the right-hand side of a directed forecast path, never a closing chord.

use crate::LatLonPolygon;
use geo::{
    Area, BooleanOps, Coord, Distance, Euclidean, LineLocatePoint, LineString, Point, Polygon,
};
use std::sync::OnceLock;

/// Store the clockwise forecast perimeter once, in longitude/latitude order.
fn domain() -> Option<&'static Polygon> {
    // The pinned IEM domain includes coastal waters and the Great Lakes.
    static DOMAIN: OnceLock<Option<Polygon>> = OnceLock::new();
    DOMAIN
        .get_or_init(|| {
            // Reverse the parser's latitude-first convention at the geometry boundary.
            let points: Vec<(f64, f64)> =
                serde_json::from_str(include_str!("../../data/outlook_domain.json")).ok()?;
            Some(Polygon::new(
                LineString::from_iter(points.into_iter().map(|(y, x)| (x, y))),
                vec![],
            ))
        })
        .as_ref()
}

/// Project an endpoint onto a perimeter edge and return its fractional edge index.
fn nearest_edge(perimeter: &LineString, endpoint: Coord) -> Option<(f64, Coord)> {
    // A line well inside the domain is truncated, not a boundary-to-boundary path.
    let point = Point(endpoint);
    // Distance and fraction use the same planar coordinates as the forecast outline.
    let (index, line) = perimeter.lines().enumerate().min_by(|(_, a), (_, b)| {
        Euclidean
            .distance(&point, a)
            .total_cmp(&Euclidean.distance(&point, b))
    })?;
    if Euclidean.distance(&point, &line) > 3.0 {
        return None;
    }
    // Avoid inserting the nearest vertex instead of the actual projection.
    let fraction = line.line_locate_point(&point)?;
    Some((
        index as f64 + fraction,
        line.start + (line.end - line.start) * fraction,
    ))
}

/// Clip an explicitly closed ring or a right-hand path to the contiguous US forecast domain.
pub(super) fn forecast_polygons(path: &[(f64, f64)]) -> Vec<LatLonPolygon> {
    let Some(domain) = domain() else {
        return Vec::new();
    };
    if path.len() < 3 {
        return Vec::new();
    }
    // Longitude is x. Paths enter and exit the boundary in source order.
    let mut ring = LineString::from_iter(path.iter().map(|&(y, x)| (x, y)));
    if !ring.is_closed() {
        // Close along the clockwise domain from the last point back to the first.
        let border = domain.exterior();
        // Unresolved endpoints must not produce a guessed polygon.
        let Some((end, exit)) = nearest_edge(border, ring.0[ring.0.len() - 1]) else {
            return Vec::new();
        };
        // The first point terminates the return path.
        let Some((start, entry)) = nearest_edge(border, ring.0[0]) else {
            return Vec::new();
        };
        // The final perimeter vertex duplicates the first.
        let count = border.0.len() - 1;
        // Crossing the index origin must not reverse the fill side.
        let stop = start + if start < end { count as f64 } else { 0.0 };
        ring.0.push(exit);
        ring.0.extend(
            ((end.floor() as usize + 1)..stop.ceil() as usize).map(|i| border.0[i % count]),
        );
        ring.0.push(entry);
    }
    // The source line may cross the perimeter several times near islands.
    let shape = Polygon::new(ring, vec![]);
    if shape.signed_area() >= 0.0 {
        // A counterclockwise exclusion is not a standalone risk region.
        return Vec::new();
    }
    domain
        .intersection(&shape)
        .into_iter()
        .filter_map(|part| {
            // Do not fill exclusions a single exterior ring cannot express.
            if !part.interiors().is_empty() || part.unsigned_area() < 0.000001 {
                return None;
            }
            LatLonPolygon::from_points(part.exterior().0.iter().map(|p| (p.y, p.x)).collect()).ok()
        })
        .collect()
}
