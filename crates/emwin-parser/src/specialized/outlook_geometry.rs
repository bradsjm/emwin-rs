//! Reconstruct the right-hand side of a directed forecast path, never a closing chord.

use crate::LatLonPolygon;
use geo::Validation;
use geo::{
    Area, BooleanOps, BoundingRect, Contains, Coord, Distance, Euclidean, Intersects,
    LineLocatePoint, LineString, Point, Polygon, Rect,
    line_intersection::{LineIntersection, line_intersection},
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

/// Cut open paths at the domain edge. Keep the original direction of travel.
fn fragments(domain: &Polygon, path: &LineString) -> Option<Vec<LineString>> {
    // Split each source edge at real crossings before projecting short coastal gaps.
    let mut runs = Vec::new();
    // A continuous run can contain any number of original vertices.
    let mut run = Vec::new();
    for line in path.lines() {
        if line.start == line.end {
            continue;
        }
        // Sort all cuts along the edge, including both original points.
        let mut cuts = vec![(0., line.start), (1., line.end)];
        for edge in domain.exterior().lines() {
            match line_intersection(line, edge) {
                Some(LineIntersection::SinglePoint { intersection, .. }) => {
                    cuts.push((line.line_locate_point(&Point(intersection))?, intersection));
                }
                Some(LineIntersection::Collinear { .. }) => return None,
                None => {}
            }
        }
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        cuts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-10);
        for pair in cuts.windows(2) {
            // An interval cannot cross the edge between successive cuts.
            let (a, b) = (pair[0].1, pair[1].1);
            if domain.contains(&Point((a + b) * 0.5)) {
                if run.is_empty() {
                    run.push(a);
                }
                run.push(b);
            } else if !run.is_empty() {
                runs.push(LineString(std::mem::take(&mut run)));
            }
        }
    }
    if !run.is_empty() {
        runs.push(LineString(run));
    }
    Some(runs)
}

/// Link each exit to the next entry clockwise, including across the perimeter origin.
fn cycles(border: &LineString, mut paths: Vec<LineString>) -> Option<Vec<Polygon>> {
    // Every path has one entry and one exit on the directed domain edge.
    let mut events = Vec::new();
    // The last perimeter point duplicates the first.
    let size = border.0.len() - 1;
    for (i, path) in paths.iter_mut().enumerate() {
        // Project interior endpoints only after clipping off the offshore sections.
        let (a, start) = nearest_edge(border, *path.0.first()?)?;
        // The fractional edge position also orders multiple hits on the same edge.
        let (b, end) = nearest_edge(border, *path.0.last()?)?;
        path.0.insert(0, start);
        path.0.push(end);
        events.extend([(a % size as f64, true, i), (b % size as f64, false, i)]);
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Reject ambiguity rather than splicing two starts together.
    let mut next = vec![0; paths.len()];
    for (offset, &(exit, entry, i)) in events.iter().enumerate() {
        // A right-hand region follows the boundary until the next entry.
        let (start, is_start, j) = events[(offset + 1) % events.len()];
        if entry == is_start || (exit - start).abs() < 1e-8 {
            return None;
        }
        if entry {
            continue;
        }
        next[i] = j;
        // Include only the perimeter vertices strictly between the two crossings.
        let stop = start + if start < exit { size as f64 } else { 0. };
        paths[i].0.extend(
            ((exit.floor() as usize + 1)..stop.ceil() as usize).map(|k| border.0[k % size]),
        );
    }
    // The successor permutation partitions the fragments into disconnected regions.
    let mut result = Vec::new();
    for i in 0..paths.len() {
        if paths[i].0.is_empty() {
            continue;
        }
        // Each directed fragment is consumed exactly once.
        let mut ring = Vec::new();
        // Stop when the cycle returns to the consumed starting path.
        let mut pos = i;
        while !paths[pos].0.is_empty() {
            ring.append(&mut paths[pos].0);
            pos = next[pos];
        }
        ring.dedup_by(|a, b| Euclidean.distance(*a, *b) < 1e-8);
        // Reconstructed exterior rings must keep the selected region on the right.
        let polygon = Polygon::new(LineString(ring), vec![]);
        if polygon.signed_area() >= 0. {
            return None;
        }
        result.push(polygon);
    }
    Some(result)
}

/// Split around exclusions so an exterior-only consumer never fills a forecast hole.
fn append_parts(shape: Polygon, output: &mut Vec<LatLonPolygon>) -> Option<()> {
    if shape.unsigned_area() < 1e-7 {
        return Some(());
    }
    if let Some(hole) = shape.interiors().first() {
        // Cut through the hole, not along its edge.
        let x = hole.bounding_rect()?.center().x;
        for (left, right) in [(-180., x), (x, 180.)] {
            // The halves share a boundary but no interior.
            let clip = Rect::new((left, -90.), (right, 90.)).to_polygon();
            for part in shape.intersection(&clip) {
                if part.interiors().len() >= shape.interiors().len() {
                    return None;
                }
                append_parts(part, output)?;
            }
        }
    } else {
        // Validate at WKT storage precision: tiny rounded spikes would invalidate PostGIS predicates.
        let stored = LineString::from_iter(
            shape
                .exterior()
                .0
                .iter()
                .map(|p| ((p.x * 1e6).round() / 1e6, (p.y * 1e6).round() / 1e6)),
        );
        // Use the same rounded vertices in live filters and stored shapes.
        let normalized = Polygon::new(stored, vec![]);
        if !normalized.is_valid() {
            return None;
        }
        output.push(
            LatLonPolygon::from_points(
                normalized.exterior().0.iter().map(|p| (p.y, p.x)).collect(),
            )
            .ok()?,
        );
    }
    Some(())
}

/// Reconstruct a single day, risk category and threshold as one directed contour set.
pub(super) fn forecast_polygons(
    paths: Vec<Vec<(f64, f64)>>,
) -> Option<(Vec<LatLonPolygon>, Vec<usize>)> {
    // The clockwise domain includes the Great Lakes and coastal waters.
    let domain = domain()?;
    // Open paths delimit right-hand coverage jointly, not independently.
    let mut open = Vec::new();
    // Closed contours retain their exact source coordinate order when possible.
    let mut closed = Vec::new();
    // Identical repeated paths do not create additional boundary crossings.
    let mut unique = Vec::new();
    for path in paths {
        if !unique.contains(&path) {
            unique.push(path);
        }
    }
    for path in unique {
        // Reverse the wire coordinate order for planar geometry.
        let mut vertices = Vec::new();
        for (y, x) in path {
            // A-B-A station offsets retrace one edge and have no area.
            let vertex = Coord { x, y };
            if vertices.len() >= 2 && vertices[vertices.len() - 2] == vertex {
                vertices.pop();
            } else if vertices.last() != Some(&vertex) {
                vertices.push(vertex);
            }
        }
        // Zero-length fragments cannot define an inside or outside.
        let ring = LineString(vertices);
        if ring.is_closed() {
            if ring.0.len() < 4 {
                return None;
            }
            closed.push(Polygon::new(ring, vec![]));
        } else {
            open.extend(fragments(domain, &ring)?);
        }
    }
    // An isolated explicit ring has no enclosing region from which to subtract.
    let mut shells = cycles(domain.exterior(), open)?;
    // Preserve provenance for reconstructed shells.
    let border_count = shells.len();
    // A closed contour wound against the outer region denotes an exclusion.
    let mut holes = Vec::new();
    for ring in closed {
        if ring.signed_area() > 0. {
            holes.push(ring);
        } else {
            shells.push(ring);
        }
    }
    // Disjoint stand-alone source rings may use either orientation.
    let mut result = Vec::new();
    // Track the indices after an exclusion splits an exterior into multiple pieces.
    let mut reconstructed = Vec::new();
    for (i, shell) in shells.iter().enumerate() {
        // Only contours nested in this shell subtract coverage.
        let mut parts = geo::MultiPolygon(vec![shell.clone()]);
        for hole in &holes {
            if shell.contains(hole) {
                parts = parts.difference(hole);
            }
        }
        // Do not approximate invalid rings or reverse the selected region.
        let first = result.len();
        for part in parts {
            append_parts(part, &mut result)?;
        }
        if i < border_count {
            reconstructed.extend(first..result.len());
        }
    }
    for hole in holes {
        if !shells.iter().any(|shell| shell.intersects(&hole)) {
            append_parts(hole, &mut result)?;
        }
    }
    Some((result, reconstructed))
}

#[cfg(test)]
mod tests {
    use super::forecast_polygons;
    use crate::{GeoPoint, point_in_polygon};

    #[test]
    fn counterclockwise_inner_contour_is_excluded_across_all_output_parts() {
        let shell = vec![
            (34., -102.),
            (39., -102.),
            (39., -97.),
            (34., -97.),
            (34., -102.),
        ];
        let hole = vec![
            (35., -101.),
            (35., -99.),
            (37., -99.),
            (37., -101.),
            (35., -101.),
        ];
        let (parts, boundaries) = forecast_polygons(vec![shell, hole]).unwrap();
        assert!(boundaries.is_empty());
        let covers = |lat, lon| {
            parts
                .iter()
                .any(|p| point_in_polygon(GeoPoint { lat, lon }, &p.points))
        };
        assert!(covers(38., -101.5));
        assert!(covers(36., -98.));
        assert!(!covers(36., -100.));
        assert!(!covers(36., -100.5));
    }
}
