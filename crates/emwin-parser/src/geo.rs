//! Geographic helpers used by product enrichment and filtering.
//!
//! The functions here stay allocation-free and operate on plain coordinate values so parsers and
//! filters can reuse them without bringing in heavier geometry dependencies.

#![allow(missing_docs)]

use serde::Serialize;

/// Latitude and longitude in decimal degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct GeoPoint {
    pub lat: f64,
    pub lon: f64,
}

/// Axis-aligned bounding box in decimal degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct GeoBounds {
    pub min_lat: f64,
    pub max_lat: f64,
    pub min_lon: f64,
    pub max_lon: f64,
}

const EARTH_RADIUS_MILES: f64 = 3_958.761_3;
const EPSILON: f64 = 1e-9;

/// Longitude hemisphere convention used to decode packed NWS coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LongitudeHemisphere {
    /// Coordinates are western longitudes and receive a negative sign.
    West,
    /// Coordinates are eastern longitudes and keep a positive sign.
    East,
}

impl LongitudeHemisphere {
    /// Derives the longitude convention from an issuing office code.
    pub(crate) fn from_office(office: Option<&str>) -> Self {
        match office {
            Some(office) if office_is_eastern_longitude(office) => Self::East,
            _ => Self::West,
        }
    }

    /// Derives the longitude convention from office codes embedded in source text.
    pub(crate) fn from_text(text: &str) -> Self {
        if text_has_eastern_longitude_office(text) {
            Self::East
        } else {
            Self::West
        }
    }
}

/// Tests whether an office code belongs to the western Pacific east-longitude region.
fn office_is_eastern_longitude(office: &str) -> bool {
    let normalized = office.trim().to_ascii_uppercase();
    normalized.len() == 4 && normalized.starts_with("PG")
}

/// Tests whether source text contains a four-character eastern regional office token.
fn text_has_eastern_longitude_office(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_alphanumeric() {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_alphanumeric() {
            index += 1;
        }
        if index - start == 4
            && bytes[start].eq_ignore_ascii_case(&b'P')
            && bytes[start + 1].eq_ignore_ascii_case(&b'G')
        {
            return true;
        }
    }
    false
}

/// Decodes a non-negative packed longitude magnitude with the requested hemisphere.
///
/// Western coordinates below 40 degrees are treated as omitted leading `1` values from the
/// western US, but only under the western convention. Eastern coordinates keep their magnitude.
pub(crate) fn decode_packed_longitude(
    magnitude: f64,
    hemisphere: LongitudeHemisphere,
) -> Option<f64> {
    if !magnitude.is_finite() {
        return None;
    }
    let magnitude = magnitude.abs();
    if magnitude > 180.0 {
        return None;
    }
    let degrees = match hemisphere {
        LongitudeHemisphere::West => {
            if magnitude < 40.0 {
                magnitude + 100.0
            } else {
                magnitude
            }
        }
        LongitudeHemisphere::East => magnitude,
    };
    (degrees <= 180.0).then_some(match hemisphere {
        LongitudeHemisphere::West => -degrees,
        LongitudeHemisphere::East => degrees,
    })
}

/// Tests whether a finite latitude/longitude pair lies within valid geographic bounds.
pub(crate) fn valid_geo_coordinate(lat: f64, lon: f64) -> bool {
    lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon)
}

/// Tests whether an open or closed ring has a self-intersecting edge.
pub(crate) fn polygon_self_intersects(points: &[(f64, f64)]) -> bool {
    let segment_count = points.len().saturating_sub(1);
    for first_index in 0..segment_count {
        let first_start = (points[first_index].1, points[first_index].0);
        let first_end = (points[first_index + 1].1, points[first_index + 1].0);

        for second_index in (first_index + 1)..segment_count {
            if second_index == first_index + 1
                || (first_index == 0 && second_index == segment_count - 1)
            {
                continue;
            }

            let second_start = (points[second_index].1, points[second_index].0);
            let second_end = (points[second_index + 1].1, points[second_index + 1].0);
            if segments_intersect(first_start, first_end, second_start, second_end) {
                return true;
            }
        }
    }
    false
}

/// Tests whether a polygon has fewer than three distinct vertices or zero area.
pub(crate) fn polygon_is_degenerate(points: &[(f64, f64)]) -> bool {
    if points.len() < 3
        || points
            .iter()
            .any(|&(lat, lon)| !valid_geo_coordinate(lat, lon))
    {
        return true;
    }
    let mut distinct = Vec::new();
    for &point in points {
        if !distinct.contains(&point) {
            distinct.push(point);
        }
    }
    if distinct.len() < 3 {
        return true;
    }
    let mut twice_area = 0.0;
    for window in points.windows(2) {
        let (lat1, lon1) = window[0];
        let (lat2, lon2) = window[1];
        twice_area += lon1 * lat2 - lon2 * lat1;
    }
    twice_area.abs() < EPSILON
}

fn segments_intersect(
    first_start: (f64, f64),
    first_end: (f64, f64),
    second_start: (f64, f64),
    second_end: (f64, f64),
) -> bool {
    let first_orientation = orientation(first_start, first_end, second_start);
    let second_orientation = orientation(first_start, first_end, second_end);
    let third_orientation = orientation(second_start, second_end, first_start);
    let fourth_orientation = orientation(second_start, second_end, first_end);

    first_orientation * second_orientation < 0.0 && third_orientation * fourth_orientation < 0.0
}

fn orientation(first: (f64, f64), second: (f64, f64), third: (f64, f64)) -> f64 {
    (second.1 - first.1) * (third.0 - second.0) - (second.0 - first.0) * (third.1 - second.1)
}

/// Computes great-circle distance in miles with the haversine formula.
pub fn distance_miles(a: GeoPoint, b: GeoPoint) -> f64 {
    let lat1 = a.lat.to_radians();
    let lat2 = b.lat.to_radians();
    let delta_lat = (b.lat - a.lat).to_radians();
    let delta_lon = (b.lon - a.lon).to_radians();

    let sin_lat = (delta_lat / 2.0).sin();
    let sin_lon = (delta_lon / 2.0).sin();
    let haversine = sin_lat * sin_lat + lat1.cos() * lat2.cos() * sin_lon * sin_lon;
    let arc = 2.0 * haversine.sqrt().atan2((1.0 - haversine).sqrt());

    EARTH_RADIUS_MILES * arc
}

/// Returns the bounding box for a polygon expressed as `(lat, lon)` pairs.
pub fn polygon_bounds(points: &[(f64, f64)]) -> Option<GeoBounds> {
    let &(first_lat, first_lon) = points.first()?;
    let mut bounds = GeoBounds {
        min_lat: first_lat,
        max_lat: first_lat,
        min_lon: first_lon,
        max_lon: first_lon,
    };

    for &(lat, lon) in &points[1..] {
        bounds.min_lat = bounds.min_lat.min(lat);
        bounds.max_lat = bounds.max_lat.max(lat);
        bounds.min_lon = bounds.min_lon.min(lon);
        bounds.max_lon = bounds.max_lon.max(lon);
    }

    Some(bounds)
}

pub fn bounds_contains(bounds: GeoBounds, point: GeoPoint) -> bool {
    point.lat >= bounds.min_lat
        && point.lat <= bounds.max_lat
        && point.lon >= bounds.min_lon
        && point.lon <= bounds.max_lon
}

pub fn point_in_polygon(point: GeoPoint, polygon: &[(f64, f64)]) -> bool {
    if polygon.len() < 3 {
        return false;
    }

    let mut inside = false;
    let mut previous = *polygon.last().expect("polygon length checked");

    for &current in polygon {
        if point_on_segment(point, previous, current) {
            return true;
        }

        let (current_lat, current_lon) = current;
        let (previous_lat, previous_lon) = previous;
        let intersects = ((current_lat > point.lat) != (previous_lat > point.lat))
            && (point.lon
                <= (previous_lon - current_lon) * (point.lat - current_lat)
                    / (previous_lat - current_lat)
                    + current_lon);

        if intersects {
            inside = !inside;
        }

        previous = current;
    }

    inside
}

fn point_on_segment(point: GeoPoint, start: (f64, f64), end: (f64, f64)) -> bool {
    let (start_lat, start_lon) = start;
    let (end_lat, end_lon) = end;
    let cross = (point.lat - start_lat) * (end_lon - start_lon)
        - (point.lon - start_lon) * (end_lat - start_lat);
    if cross.abs() > EPSILON {
        return false;
    }

    let min_lat = start_lat.min(end_lat) - EPSILON;
    let max_lat = start_lat.max(end_lat) + EPSILON;
    let min_lon = start_lon.min(end_lon) - EPSILON;
    let max_lon = start_lon.max(end_lon) + EPSILON;

    point.lat >= min_lat && point.lat <= max_lat && point.lon >= min_lon && point.lon <= max_lon
}

#[cfg(test)]
mod tests {
    use super::{GeoPoint, bounds_contains, distance_miles, point_in_polygon, polygon_bounds};

    #[test]
    fn haversine_distance_is_zero_for_same_point() {
        let point = GeoPoint {
            lat: 41.2565,
            lon: -95.9345,
        };

        assert_eq!(distance_miles(point, point), 0.0);
    }

    #[test]
    fn haversine_distance_matches_known_city_pair() {
        let omaha = GeoPoint {
            lat: 41.2565,
            lon: -95.9345,
        };
        let lincoln = GeoPoint {
            lat: 40.8136,
            lon: -96.7026,
        };

        let distance = distance_miles(omaha, lincoln);
        assert!(distance > 45.0);
        assert!(distance < 55.0);
    }

    #[test]
    fn polygon_bounds_cover_vertices() {
        let bounds = polygon_bounds(&[(41.0, -97.0), (42.0, -95.0), (40.0, -96.0)])
            .expect("bounds should exist");

        assert!(bounds_contains(
            bounds,
            GeoPoint {
                lat: 41.5,
                lon: -96.2,
            }
        ));
        assert!(!bounds_contains(
            bounds,
            GeoPoint {
                lat: 43.0,
                lon: -96.2,
            }
        ));
    }

    #[test]
    fn point_in_polygon_handles_inside_outside_and_edges() {
        let polygon = &[
            (41.0, -97.0),
            (42.0, -97.0),
            (42.0, -95.0),
            (41.0, -95.0),
            (41.0, -97.0),
        ];

        assert!(point_in_polygon(
            GeoPoint {
                lat: 41.5,
                lon: -96.0,
            },
            polygon,
        ));
        assert!(!point_in_polygon(
            GeoPoint {
                lat: 40.5,
                lon: -96.0,
            },
            polygon,
        ));
        assert!(point_in_polygon(
            GeoPoint {
                lat: 41.0,
                lon: -96.0,
            },
            polygon,
        ));
        assert!(point_in_polygon(
            GeoPoint {
                lat: 41.0,
                lon: -97.0,
            },
            polygon,
        ));
    }
}
