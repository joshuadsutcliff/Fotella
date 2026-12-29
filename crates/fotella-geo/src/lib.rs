//! Maps and Places view (`fotella-geo`): GPS EXIF coordinate normalization, spatial
//! clustering, bounding-box filtering, and offline reverse-geocoding gazetteer lookup.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Mean Earth radius in meters (WGS 84 spherical approximation).
pub const EARTH_RADIUS_M: f64 = 6_371_008.8;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GeoError {
    #[error("latitude {0} is outside the valid range -90..=90")]
    InvalidLatitude(String),
    #[error("longitude {0} is outside the valid range -180..=180")]
    InvalidLongitude(String),
    #[error("compass reference `{0}` is not valid")]
    InvalidCompassRef(String),
    #[error("bounding box is invalid: {0}")]
    InvalidBoundingBox(String),
}

/// A validated WGS 84 geographic coordinate in decimal degrees.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LatLon {
    pub lat: f64,
    pub lon: f64,
}

impl LatLon {
    /// Construct a validated `(lat, lon)` coordinate.
    pub fn new(lat: f64, lon: f64) -> Result<Self, GeoError> {
        if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
            return Err(GeoError::InvalidLatitude(format!("{lat}")));
        }
        if !lon.is_finite() || !(-180.0..=180.0).contains(&lon) {
            return Err(GeoError::InvalidLongitude(format!("{lon}")));
        }
        Ok(Self {
            lat: if lat == -0.0 { 0.0 } else { lat },
            lon: if lon == -0.0 { 0.0 } else { lon },
        })
    }

    /// Normalize EXIF GPS degrees/minutes/seconds rationals and compass reference (`N`/`S`, `E`/`W`).
    pub fn from_exif_dms(
        lat_dms: [(u32, u32); 3],
        lat_ref: &str,
        lon_dms: [(u32, u32); 3],
        lon_ref: &str,
    ) -> Result<Self, GeoError> {
        let eval_dms = |dms: [(u32, u32); 3]| -> Option<f64> {
            let [(dn, dd), (mn, md), (sn, sd)] = dms;
            if dd == 0 || md == 0 || sd == 0 {
                return None;
            }
            let deg = f64::from(dn) / f64::from(dd)
                + (f64::from(mn) / f64::from(md)) / 60.0
                + (f64::from(sn) / f64::from(sd)) / 3600.0;
            deg.is_finite().then_some(deg)
        };
        let mut lat = eval_dms(lat_dms)
            .ok_or_else(|| GeoError::InvalidLatitude("zero denominator in DMS".into()))?;
        match lat_ref.trim().to_ascii_uppercase().as_str() {
            "N" => {}
            "S" => lat = -lat,
            other => return Err(GeoError::InvalidCompassRef(other.to_owned())),
        }
        let mut lon = eval_dms(lon_dms)
            .ok_or_else(|| GeoError::InvalidLongitude("zero denominator in DMS".into()))?;
        match lon_ref.trim().to_ascii_uppercase().as_str() {
            "E" => {}
            "W" => lon = -lon,
            other => return Err(GeoError::InvalidCompassRef(other.to_owned())),
        }
        Self::new(lat, lon)
    }

    /// Great-circle Haversine distance in meters between two coordinates.
    pub fn distance_m(self, other: Self) -> f64 {
        let dlat = (other.lat - self.lat).to_radians();
        let dlon = (other.lon - self.lon).to_radians();
        let lat1 = self.lat.to_radians();
        let lat2 = other.lat.to_radians();
        let a = (dlat * 0.5).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon * 0.5).sin().powi(2);
        2.0 * EARTH_RADIUS_M * a.clamp(0.0, 1.0).sqrt().asin()
    }
}

/// A geographic bounding box supporting antimeridian-spanning queries.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoundingBox {
    pub south: f64,
    pub west: f64,
    pub north: f64,
    pub east: f64,
}

impl BoundingBox {
    pub fn new(south: f64, west: f64, north: f64, east: f64) -> Result<Self, GeoError> {
        let sw = LatLon::new(south, west)?;
        let ne = LatLon::new(north, east)?;
        if sw.lat > ne.lat {
            return Err(GeoError::InvalidBoundingBox(
                "south latitude exceeds north latitude".into(),
            ));
        }
        Ok(Self {
            south: sw.lat,
            west: sw.lon,
            north: ne.lat,
            east: ne.lon,
        })
    }

    /// Whether `coord` lies within this bounding box (handling antimeridian wrap when `west > east`).
    pub fn contains(&self, coord: LatLon) -> bool {
        if !(self.south..=self.north).contains(&coord.lat) {
            return false;
        }
        if self.west <= self.east {
            (self.west..=self.east).contains(&coord.lon)
        } else {
            coord.lon >= self.west || coord.lon <= self.east
        }
    }
}

/// An offline gazetteer entry for reverse-geocoding GPS coordinates into human-readable places.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GazetteerPlace {
    pub city: String,
    pub region: String,
    pub country: String,
    pub coord: LatLon,
}

impl GazetteerPlace {
    pub fn label(&self) -> String {
        if self.region.is_empty() {
            format!("{}, {}", self.city, self.country)
        } else {
            format!("{}, {}, {}", self.city, self.region, self.country)
        }
    }
}

/// Offline reverse-geocoding gazetteer table of major world cities (public-domain coordinates).
pub struct Gazetteer {
    entries: Vec<GazetteerPlace>,
}

impl Default for Gazetteer {
    fn default() -> Self {
        Self::builtin()
    }
}

impl Gazetteer {
    pub fn builtin() -> Self {
        let raw = [
            (
                "San Francisco",
                "California",
                "United States",
                37.7749,
                -122.4194,
            ),
            (
                "Los Angeles",
                "California",
                "United States",
                34.0522,
                -118.2437,
            ),
            ("Seattle", "Washington", "United States", 47.6062, -122.3321),
            ("Denver", "Colorado", "United States", 39.7392, -104.9903),
            ("Chicago", "Illinois", "United States", 41.8781, -87.6298),
            ("New York", "New York", "United States", 40.7128, -74.0060),
            ("Austin", "Texas", "United States", 30.2672, -97.7431),
            (
                "Vancouver",
                "British Columbia",
                "Canada",
                49.2827,
                -123.1207,
            ),
            ("Toronto", "Ontario", "Canada", 43.6532, -79.3832),
            ("London", "England", "United Kingdom", 51.5074, -0.1278),
            ("Paris", "Ile-de-France", "France", 48.8566, 2.3522),
            ("Berlin", "Berlin", "Germany", 52.5200, 13.4050),
            ("Rome", "Lazio", "Italy", 41.9028, 12.4964),
            ("Madrid", "Madrid", "Spain", 40.4168, -3.7038),
            ("Zurich", "Zurich", "Switzerland", 47.3769, 8.5417),
            ("Tokyo", "Tokyo", "Japan", 35.6762, 139.6503),
            ("Seoul", "Seoul", "South Korea", 37.5665, 126.9780),
            ("Singapore", "", "Singapore", 1.3521, 103.8198),
            ("Sydney", "New South Wales", "Australia", -33.8688, 151.2093),
            ("Melbourne", "Victoria", "Australia", -37.8136, 144.9631),
        ];
        let entries = raw
            .into_iter()
            .filter_map(|(city, region, country, lat, lon)| {
                Some(GazetteerPlace {
                    city: city.into(),
                    region: region.into(),
                    country: country.into(),
                    coord: LatLon::new(lat, lon).ok()?,
                })
            })
            .collect();
        Self { entries }
    }

    pub fn from_places(entries: Vec<GazetteerPlace>) -> Self {
        Self { entries }
    }

    /// Look up the nearest gazetteer place within `max_distance_m` meters.
    pub fn reverse_geocode(&self, coord: LatLon, max_distance_m: f64) -> Option<&GazetteerPlace> {
        let mut best: Option<(&GazetteerPlace, f64)> = None;
        for entry in &self.entries {
            let d = coord.distance_m(entry.coord);
            if d <= max_distance_m && best.is_none_or(|(_, best_d)| d < best_d) {
                best = Some((entry, d));
            }
        }
        best.map(|(place, _)| place)
    }

    /// Format a display name for `coord`: the nearest gazetteer city within `max_distance_m`,
    /// or a formatted coordinate fallback (`"37.77°N, 122.42°W"`).
    pub fn label_for(&self, coord: LatLon, max_distance_m: f64) -> String {
        if let Some(place) = self.reverse_geocode(coord, max_distance_m) {
            return place.label();
        }
        let ns = if coord.lat >= 0.0 { 'N' } else { 'S' };
        let ew = if coord.lon >= 0.0 { 'E' } else { 'W' };
        format!("{:.2}°{ns}, {:.2}°{ew}", coord.lat.abs(), coord.lon.abs())
    }
}

/// A spatial cluster of photos in the Places view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaceCluster {
    pub id: String,
    pub label: String,
    pub centroid: LatLon,
    pub bounds: BoundingBox,
    pub photos: Vec<PathBuf>,
}

/// Group geotagged `(PathBuf, LatLon)` items into spatial grid clusters of `cell_degrees`
/// resolution, labeling each cluster via the offline gazetteer.
pub fn cluster_places(
    items: &[(PathBuf, LatLon)],
    cell_degrees: f64,
    gazetteer: &Gazetteer,
) -> Vec<PlaceCluster> {
    let step = if cell_degrees.is_finite() && cell_degrees > 0.0 {
        cell_degrees.clamp(0.01, 45.0)
    } else {
        0.25
    };
    let mut cells: BTreeMap<(i64, i64), Vec<(PathBuf, LatLon)>> = BTreeMap::new();
    for (path, coord) in items {
        let row = (coord.lat / step).floor() as i64;
        let col = (coord.lon / step).floor() as i64;
        cells
            .entry((row, col))
            .or_default()
            .push((path.clone(), *coord));
    }
    let mut clusters = Vec::with_capacity(cells.len());
    for ((row, col), members) in cells {
        let n = members.len() as f64;
        let mut sum_lat = 0.0;
        let mut sum_lon = 0.0;
        let mut south = 90.0f64;
        let mut north = -90.0f64;
        let mut west = 180.0f64;
        let mut east = -180.0f64;
        let mut photos = Vec::with_capacity(members.len());
        for (p, c) in members {
            sum_lat += c.lat;
            sum_lon += c.lon;
            south = south.min(c.lat);
            north = north.max(c.lat);
            west = west.min(c.lon);
            east = east.max(c.lon);
            photos.push(p);
        }
        let centroid =
            LatLon::new(sum_lat / n, sum_lon / n).unwrap_or(LatLon { lat: 0.0, lon: 0.0 });
        let bounds = BoundingBox::new(south, west, north, east).unwrap_or(BoundingBox {
            south: centroid.lat,
            west: centroid.lon,
            north: centroid.lat,
            east: centroid.lon,
        });
        let label = gazetteer.label_for(centroid, 120_000.0);
        clusters.push(PlaceCluster {
            id: format!("place-{row}-{col}"),
            label,
            centroid,
            bounds,
            photos,
        });
    }
    clusters.sort_by(|a, b| {
        b.photos
            .len()
            .cmp(&a.photos.len())
            .then_with(|| a.label.cmp(&b.label))
    });
    clusters
}

/// Filter geotagged photos by a bounding box.
pub fn filter_in_bounds(items: &[(PathBuf, LatLon)], bounds: &BoundingBox) -> Vec<PathBuf> {
    items
        .iter()
        .filter(|(_, coord)| bounds.contains(*coord))
        .map(|(path, _)| path.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lat_lon_validates_ranges_and_normalizes_negative_zero() {
        let c = LatLon::new(-0.0, 122.4).unwrap();
        assert_eq!(c.lat.to_bits(), 0.0f64.to_bits());
        assert!(LatLon::new(90.01, 0.0).is_err());
        assert!(LatLon::new(-90.01, 0.0).is_err());
        assert!(LatLon::new(0.0, 180.01).is_err());
        assert!(LatLon::new(f64::NAN, 0.0).is_err());
    }

    #[test]
    fn exif_dms_normalizes_compass_hemispheres() {
        let sf = LatLon::from_exif_dms(
            [(37, 1), (46, 1), (2964, 100)],
            "N",
            [(122, 1), (25, 1), (984, 100)],
            "W",
        )
        .unwrap();
        assert!((sf.lat - 37.7749).abs() < 1e-4);
        assert!((sf.lon - (-122.4194)).abs() < 1e-4);

        let sydney = LatLon::from_exif_dms(
            [(33, 1), (52, 1), (768, 100)],
            "S",
            [(151, 1), (12, 1), (3348, 100)],
            "E",
        )
        .unwrap();
        assert!(sydney.lat < 0.0 && sydney.lon > 0.0);
        assert!(LatLon::from_exif_dms(
            [(1, 0), (0, 1), (0, 1)],
            "N",
            [(1, 1), (0, 1), (0, 1)],
            "E"
        )
        .is_err());
        assert!(LatLon::from_exif_dms(
            [(1, 1), (0, 1), (0, 1)],
            "X",
            [(1, 1), (0, 1), (0, 1)],
            "E"
        )
        .is_err());
    }

    #[test]
    fn haversine_distance_matches_known_city_separation() {
        let sf = LatLon::new(37.7749, -122.4194).unwrap();
        let la = LatLon::new(34.0522, -118.2437).unwrap();
        let dist_km = sf.distance_m(la) / 1000.0;
        assert!((dist_km - 559.0).abs() < 5.0, "dist_km={dist_km}");
    }

    #[test]
    fn bounding_box_handles_standard_and_antimeridian_ranges() {
        let bay = BoundingBox::new(37.0, -123.0, 38.5, -121.5).unwrap();
        assert!(bay.contains(LatLon::new(37.7749, -122.4194).unwrap()));
        assert!(!bay.contains(LatLon::new(34.0522, -118.2437).unwrap()));

        let pacific = BoundingBox::new(-20.0, 170.0, 20.0, -170.0).unwrap();
        assert!(pacific.contains(LatLon::new(0.0, 179.5).unwrap()));
        assert!(pacific.contains(LatLon::new(0.0, -179.5).unwrap()));
        assert!(!pacific.contains(LatLon::new(0.0, 0.0).unwrap()));
    }

    #[test]
    fn gazetteer_reverse_geocodes_and_falls_back_cleanly() {
        let g = Gazetteer::builtin();
        let near_sf = LatLon::new(37.78, -122.41).unwrap();
        let place = g.reverse_geocode(near_sf, 50_000.0).unwrap();
        assert_eq!(place.city, "San Francisco");
        assert_eq!(
            g.label_for(near_sf, 50_000.0),
            "San Francisco, California, United States"
        );

        let ocean = LatLon::new(0.0, -140.0).unwrap();
        assert!(g.reverse_geocode(ocean, 50_000.0).is_none());
        assert_eq!(g.label_for(ocean, 50_000.0), "0.00°N, 140.00°W");
    }

    #[test]
    fn spatial_clustering_groups_and_filters_by_bounding_box() {
        let g = Gazetteer::builtin();
        let items = vec![
            (
                PathBuf::from("/p/sf1.jpg"),
                LatLon::new(37.7749, -122.4194).unwrap(),
            ),
            (
                PathBuf::from("/p/sf2.jpg"),
                LatLon::new(37.7800, -122.4100).unwrap(),
            ),
            (
                PathBuf::from("/p/tokyo.jpg"),
                LatLon::new(35.6762, 139.6503).unwrap(),
            ),
        ];
        let clusters = cluster_places(&items, 0.5, &g);
        assert_eq!(clusters.len(), 2);
        assert_eq!(clusters[0].photos.len(), 2);
        assert!(clusters[0].label.contains("San Francisco"));
        assert_eq!(clusters[1].photos.len(), 1);
        assert!(clusters[1].label.contains("Tokyo"));

        let filtered = filter_in_bounds(&items, &clusters[0].bounds);
        assert_eq!(filtered.len(), 2);
    }
}
