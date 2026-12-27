use super::body::Scope;
use super::shared::FileFilterInput;
use emwin_parser::{GeoPoint, distance_miles, point_in_polygon};
use geo::{Closest, HaversineClosestPoint, Intersects, LineString, Point, Polygon, Rect};

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct LocationFilter {
    pub(crate) center: Option<GeoPoint>,
    pub(crate) distance_miles: Option<f64>,
    pub(crate) bbox: Option<LocationBoundingBox>,
}

impl Eq for LocationFilter {}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LocationBoundingBox {
    pub(crate) min_lat: f64,
    pub(crate) max_lat: f64,
    pub(crate) min_lon: f64,
    pub(crate) max_lon: f64,
}

impl Eq for LocationBoundingBox {}

impl LocationFilter {
    const DEFAULT_DISTANCE_MILES: f64 = 5.0;

    pub(crate) fn try_from_input(
        input: &FileFilterInput,
    ) -> Result<Self, super::FileFilterInputError> {
        let lat = input.lat;
        let lon = input.lon;

        if lat.is_some() != lon.is_some() {
            return Err(super::FileFilterInputError::new(
                "lat and lon must be provided together",
            ));
        }

        let center = match (lat, lon) {
            (Some(lat), Some(lon)) => {
                if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
                    return Err(super::FileFilterInputError::new(
                        "lat must be a finite value between -90 and 90",
                    ));
                }
                if !lon.is_finite() || !(-180.0..=180.0).contains(&lon) {
                    return Err(super::FileFilterInputError::new(
                        "lon must be a finite value between -180 and 180",
                    ));
                }
                Some(GeoPoint { lat, lon })
            }
            _ => None,
        };

        let distance_miles = match input.distance_miles {
            Some(distance_miles) => {
                if center.is_none() {
                    return Err(super::FileFilterInputError::new(
                        "distance_miles requires both lat and lon",
                    ));
                }
                if !distance_miles.is_finite() || distance_miles <= 0.0 {
                    return Err(super::FileFilterInputError::new(
                        "distance_miles must be a finite value greater than 0",
                    ));
                }
                Some(distance_miles)
            }
            None if center.is_some() => Some(Self::DEFAULT_DISTANCE_MILES),
            None => None,
        };

        let bbox = match (input.min_lat, input.max_lat, input.min_lon, input.max_lon) {
            (None, None, None, None) => None,
            (Some(min_lat), Some(max_lat), Some(min_lon), Some(max_lon)) => {
                validate_lat("min_lat", min_lat)?;
                validate_lat("max_lat", max_lat)?;
                validate_lon("min_lon", min_lon)?;
                validate_lon("max_lon", max_lon)?;
                if min_lat > max_lat {
                    return Err(super::FileFilterInputError::new(
                        "min_lat must be less than or equal to max_lat",
                    ));
                }
                if min_lon > max_lon {
                    return Err(super::FileFilterInputError::new(
                        "min_lon must be less than or equal to max_lon",
                    ));
                }
                Some(LocationBoundingBox {
                    min_lat,
                    max_lat,
                    min_lon,
                    max_lon,
                })
            }
            _ => {
                return Err(super::FileFilterInputError::new(
                    "min_lat, max_lat, min_lon, and max_lon must be provided together",
                ));
            }
        };

        Ok(Self {
            center,
            distance_miles,
            bbox,
        })
    }

    pub(crate) fn has_constraints(&self) -> bool {
        self.center.is_some() || self.bbox.is_some()
    }

    /// Match a single segment or report against both geographic predicates.
    pub(super) fn matches(&self, s: &Scope) -> bool {
        // Convert latitude-first parser paths to longitude-first geometry.
        let line =
            |path: &[(f64, f64)]| LineString::from_iter(path.iter().map(|&(lat, lon)| (lon, lat)));
        if let Some(b) = self.bbox {
            // Rectangle intersections include boundary points and crossing lines.
            let view = Rect::new((b.min_lon, b.min_lat), (b.max_lon, b.max_lat));
            if !s
                .polygons
                .iter()
                .any(|p| view.intersects(&Polygon::new(line(p), vec![])))
                && !s.paths.iter().any(|p| view.intersects(&line(p)))
                && !s
                    .points
                    .iter()
                    .chain(s.paths.iter().flatten())
                    .any(|&(y, x)| view.intersects(&Point::new(x, y)))
            {
                return false;
            }
        }
        let Some(center) = self.center else {
            return true;
        };
        // Like the archive, require coverage for polygons and use a radius for points and tracks.
        let within = |lat, lon| {
            distance_miles(center, GeoPoint { lat, lon }) <= self.distance_miles.unwrap_or_default()
        };
        s.polygons.iter().any(|p| point_in_polygon(center, p))
            || s.points
                .iter()
                .chain(s.paths.iter().flatten())
                .any(|&(lat, lon)| within(lat, lon))
            || s.paths.iter().filter(|p| p.len() > 1).any(|p| {
                match line(p).haversine_closest_point(&Point::new(center.lon, center.lat)) {
                    Closest::Intersection(_) => true,
                    Closest::SinglePoint(p) => within(p.y(), p.x()),
                    Closest::Indeterminate => false,
                }
            })
    }
}

fn validate_lat(name: &str, value: f64) -> Result<(), super::FileFilterInputError> {
    if !value.is_finite() || !(-90.0..=90.0).contains(&value) {
        return Err(super::FileFilterInputError::new(format!(
            "{name} must be a finite value between -90 and 90"
        )));
    }
    Ok(())
}

fn validate_lon(name: &str, value: f64) -> Result<(), super::FileFilterInputError> {
    if !value.is_finite() || !(-180.0..=180.0).contains(&value) {
        return Err(super::FileFilterInputError::new(format!(
            "{name} must be a finite value between -180 and 180"
        )));
    }
    Ok(())
}
