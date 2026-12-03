//! Reading the EXIF fields the application cares about.

use exif::{In, Tag, Value};
use reverse_geocoder::ReverseGeocoder;
use std::io::BufReader;
use std::path::Path;
use std::sync::OnceLock;

/// EXIF orientation (1..=8). 1 means "as stored".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Orientation(pub u8);

impl Orientation {
    pub const NORMAL: Orientation = Orientation(1);

    pub fn from_exif(v: u32) -> Self {
        if (1..=8).contains(&v) {
            Orientation(v as u8)
        } else {
            Orientation::NORMAL
        }
    }

    /// Orientations 5..=8 swap width and height.
    pub fn swaps_dimensions(self) -> bool {
        self.0 >= 5 && self.0 <= 8
    }

    pub fn to_image(self) -> image::metadata::Orientation {
        image::metadata::Orientation::from_exif(self.0).unwrap_or(image::metadata::Orientation::NoTransforms)
    }
}

/// Selected EXIF information.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExifInfo {
    pub orientation: Orientation,
    /// Raw "YYYY:MM:DD HH:MM:SS" date of capture.
    pub date_taken_raw: Option<String>,
    /// Date of capture as seconds since Unix epoch (local time interpreted as UTC).
    pub date_taken: Option<i64>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub lens: Option<String>,
    pub exposure: Option<String>,
    pub f_number: Option<String>,
    pub iso: Option<String>,
    pub focal_length: Option<String>,
    pub pixel_width: Option<u32>,
    pub pixel_height: Option<u32>,
    /// Latitude in decimal degrees (negative = southern hemisphere).
    pub latitude: Option<f64>,
    /// Longitude in decimal degrees (negative = western hemisphere).
    pub longitude: Option<f64>,
}

impl ExifInfo {
    /// "Make Model" without duplicated make (many cameras repeat it in the model).
    pub fn camera(&self) -> Option<String> {
        match (&self.camera_make, &self.camera_model) {
            (Some(make), Some(model)) => {
                if model.to_lowercase().starts_with(&make.to_lowercase()) {
                    Some(model.clone())
                } else {
                    Some(format!("{make} {model}"))
                }
            }
            (None, Some(model)) => Some(model.clone()),
            (Some(make), None) => Some(make.clone()),
            (None, None) => None,
        }
    }
}

fn read_exif(path: &Path) -> Option<exif::Exif> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    exif::Reader::new().read_from_container(&mut reader).ok()
}

fn ascii(exif: &exif::Exif, tag: Tag) -> Option<String> {
    let field = exif.get_field(tag, In::PRIMARY)?;
    match &field.value {
        Value::Ascii(parts) => {
            let s: String = parts
                .iter()
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
            (!s.is_empty()).then_some(s)
        }
        _ => None,
    }
}

fn display(exif: &exif::Exif, tag: Tag) -> Option<String> {
    let field = exif.get_field(tag, In::PRIMARY)?;
    let s = field.display_value().with_unit(exif).to_string();
    let s = s.trim().trim_matches('"').to_string();
    (!s.is_empty()).then_some(s)
}

fn uint(exif: &exif::Exif, tag: Tag) -> Option<u32> {
    exif.get_field(tag, In::PRIMARY)?.value.get_uint(0)
}

/// The three DMS components of a GPS coordinate tag (degrees, minutes, seconds).
fn gps_rationals(exif: &exif::Exif, tag: Tag) -> Option<[f64; 3]> {
    let field = exif.get_field(tag, In::PRIMARY)?;
    let parts: Vec<f64> = match &field.value {
        Value::Rational(parts) => parts.iter().map(|r| r.to_f64()).collect(),
        _ => return None,
    };
    if parts.len() != 3 {
        return None;
    }
    Some([parts[0], parts[1], parts[2]])
}

/// The hemisphere reference character ('N'/'S' or 'E'/'W') of a GPS ref tag.
fn gps_ref(exif: &exif::Exif, tag: Tag) -> Option<char> {
    let field = exif.get_field(tag, In::PRIMARY)?;
    match &field.value {
        Value::Ascii(parts) => {
            let s: String = parts
                .iter()
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            s.chars().find(|c| c.is_ascii_alphabetic())
        }
        _ => None,
    }
}

/// Converts degrees/minutes/seconds to a signed decimal coordinate:
/// `deg + min/60 + sec/3600`. 'S' or 'W' hemispheres make the value negative;
/// any other (or missing) reference is treated as positive.
pub fn dms_to_decimal(deg: f64, min: f64, sec: f64, hemisphere: char) -> Option<f64> {
    if [deg, min, sec].iter().any(|v| v.is_nan() || v.is_infinite()) {
        return None;
    }
    if !(0.0..60.0).contains(&min) || !(0.0..60.0).contains(&sec) {
        return None;
    }
    let value = deg + min / 60.0 + sec / 3600.0;
    match hemisphere.to_ascii_uppercase() {
        'S' | 'W' => Some(-value),
        _ => Some(value),
    }
}

/// A signed decimal GPS coordinate from its value tag and hemisphere ref tag.
fn gps_coordinate(exif: &exif::Exif, value_tag: Tag, ref_tag: Tag) -> Option<f64> {
    let [deg, min, sec] = gps_rationals(exif, value_tag)?;
    dms_to_decimal(deg, min, sec, gps_ref(exif, ref_tag).unwrap_or('N'))
}

/// Reads EXIF from any supported container. Returns `None` if there is no EXIF.
pub fn read_info(path: &Path) -> Option<ExifInfo> {
    let exif = read_exif(path)?;
    Some(info_from_exif(&exif))
}

/// Parses a raw TIFF-structured EXIF block (the APP1 payload after `Exif\0\0`).
pub fn info_from_raw(data: Vec<u8>) -> Option<ExifInfo> {
    let exif = exif::Reader::new().read_raw(data).ok()?;
    Some(info_from_exif(&exif))
}

fn info_from_exif(exif: &exif::Exif) -> ExifInfo {
    let date_taken_raw = ascii(exif, Tag::DateTimeOriginal).or_else(|| ascii(exif, Tag::DateTime));
    let date_taken = date_taken_raw.as_deref().and_then(parse_exif_datetime);
    ExifInfo {
        orientation: uint(exif, Tag::Orientation)
            .map(Orientation::from_exif)
            .unwrap_or_default(),
        date_taken_raw,
        date_taken,
        camera_make: ascii(exif, Tag::Make),
        camera_model: ascii(exif, Tag::Model),
        lens: ascii(exif, Tag::LensModel),
        exposure: display(exif, Tag::ExposureTime),
        f_number: display(exif, Tag::FNumber),
        iso: display(exif, Tag::PhotographicSensitivity),
        focal_length: display(exif, Tag::FocalLength),
        pixel_width: uint(exif, Tag::PixelXDimension),
        pixel_height: uint(exif, Tag::PixelYDimension),
        latitude: gps_coordinate(exif, Tag::GPSLatitude, Tag::GPSLatitudeRef),
        longitude: gps_coordinate(exif, Tag::GPSLongitude, Tag::GPSLongitudeRef),
    }
}

/// The embedded JPEG thumbnail bytes, if any, plus the orientation of the main image, from
/// a raw EXIF block (TIFF structure) already read from the file.
pub fn embedded_thumbnail_from_raw(raw: Vec<u8>) -> Option<(Vec<u8>, Orientation)> {
    thumbnail_of(&exif::Reader::new().read_raw(raw).ok()?)
}

fn thumbnail_of(exif: &exif::Exif) -> Option<(Vec<u8>, Orientation)> {
    let offset = exif
        .get_field(Tag::JPEGInterchangeFormat, In::THUMBNAIL)?
        .value
        .get_uint(0)? as usize;
    let len = exif
        .get_field(Tag::JPEGInterchangeFormatLength, In::THUMBNAIL)?
        .value
        .get_uint(0)? as usize;
    let buf = exif.buf();
    let end = offset.checked_add(len)?;
    if len == 0 || end > buf.len() {
        return None;
    }
    let orientation = uint(exif, Tag::Orientation)
        .map(Orientation::from_exif)
        .unwrap_or_default();
    Some((buf[offset..end].to_vec(), orientation))
}

/// Parses "YYYY:MM:DD HH:MM:SS" (also accepts '-' as date separator) to Unix seconds.
pub fn parse_exif_datetime(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.len() < 10 {
        return None;
    }
    let date = &s[..10];
    let mut parts = date.split([':', '-']);
    let year: i64 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || year < 1800 {
        return None;
    }
    let (mut h, mut m, mut sec) = (0i64, 0i64, 0i64);
    if s.len() >= 19 {
        let time = &s[11..19];
        let mut t = time.split(':');
        h = t.next()?.parse().ok()?;
        m = t.next()?.parse().ok()?;
        sec = t.next()?.parse().ok()?;
        if h > 23 || m > 59 || sec > 60 {
            return None;
        }
    }
    Some(days_from_civil(year, month, day) * 86_400 + h * 3600 + m * 60 + sec)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (H. Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let d = d as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`]: returns (year, month, day).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Reverse geocoding using the `reverse_geocoder` crate.
///
/// Uses a static `ReverseGeocoder` instance to avoid repeated tree construction.
static REVERSE_GEOCODER: OnceLock<ReverseGeocoder> = OnceLock::new();

fn get_reverser() -> &'static ReverseGeocoder {
    REVERSE_GEOCODER.get_or_init(ReverseGeocoder::new)
}

/// Looks up the city and country code for given GPS coordinates.
///
/// Returns a string in the format `"City, CC"` (e.g., `"Rostov-on-Don, RU"`),
/// or `None` if the location could not be resolved.
pub fn lookup_location(lat: f64, lon: f64) -> Option<String> {
    let result = get_reverser().search((lat, lon));
    let record = result.record;
    let city = record.name.as_str();
    let country_code = record.cc.as_str();
    eprintln!(
        "DEBUG: lat={:.4} lon={:.4} city={:?} cc={:?}",
        lat, lon, city, country_code
    );
    (!city.is_empty() && !country_code.is_empty()).then(|| format!("{city}, {country_code}"))
}

/// Formats Unix seconds as "YYYY-MM-DD HH:MM".
pub fn format_timestamp(ts: i64) -> String {
    let days = ts.div_euclid(86_400);
    let secs = ts.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", secs / 3600, (secs % 3600) / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_exif_dates() {
        assert_eq!(parse_exif_datetime("1970:01:01 00:00:00"), Some(0));
        assert_eq!(parse_exif_datetime("2000:03:01 00:00:01"), Some(951_868_801));
        assert_eq!(parse_exif_datetime("2021-12-31"), Some(1_640_908_800));
        assert_eq!(parse_exif_datetime("0000:00:00 00:00:00"), None);
        assert_eq!(parse_exif_datetime("garbage"), None);
    }

    #[test]
    fn civil_roundtrip() {
        for days in [-1000i64, 0, 1, 365, 10_957, 19_000, 50_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(format_timestamp(951_868_801), "2000-03-01 00:00");
    }

    #[test]
    fn orientation_rules() {
        assert!(!Orientation::from_exif(1).swaps_dimensions());
        assert!(Orientation::from_exif(6).swaps_dimensions());
        assert_eq!(Orientation::from_exif(42), Orientation::NORMAL);
    }

    #[test]
    fn camera_name_dedup() {
        let info = ExifInfo {
            camera_make: Some("Canon".into()),
            camera_model: Some("Canon EOS 5D".into()),
            ..Default::default()
        };
        assert_eq!(info.camera().as_deref(), Some("Canon EOS 5D"));
        let info = ExifInfo {
            camera_make: Some("SONY".into()),
            camera_model: Some("ILCE-7M3".into()),
            ..Default::default()
        };
        assert_eq!(info.camera().as_deref(), Some("SONY ILCE-7M3"));
    }

    #[test]
    fn gps_hemispheres() {
        // Северное / восточное полушария → положительные значения.
        assert!((dms_to_decimal(47.0, 14.0, 3.6, 'N').unwrap() - 47.234333).abs() < 1e-6);
        assert!((dms_to_decimal(39.0, 42.0, 44.4, 'E').unwrap() - 39.712333).abs() < 1e-6);
        // Южное / западное полушарие → отрицательные значения.
        assert!((dms_to_decimal(33.0, 51.0, 26.4, 'S').unwrap() + 33.857333).abs() < 1e-6);
        assert!((dms_to_decimal(151.0, 12.0, 38.4, 'W').unwrap() + 151.210667).abs() < 1e-6);
        // Строчные обозначения полушарий работают так же.
        assert!((dms_to_decimal(10.0, 0.0, 0.0, 's').unwrap() + 10.0).abs() < 1e-6);
        // Некорректные DMS-компоненты → None.
        assert!(dms_to_decimal(47.0, 60.0, 0.0, 'N').is_none());
        assert!(dms_to_decimal(47.0, 0.0, 61.0, 'N').is_none());
        assert!(dms_to_decimal(f64::NAN, 0.0, 0.0, 'N').is_none());
    }

    #[test]
    fn reverse_geocoding_basic() {
        // Ростов-на-Дону: 47.23° с.ш., 39.71° в.д.
        let result = lookup_location(47.23, 39.71);
        eprintln!("Rostov-on-Don result: {result:?}");
        assert!(result.is_some());
        let binding = result.as_ref().unwrap();
        let (city, country) = binding.split_once(", ").unwrap();
        assert_eq!(city, "Rostov-na-Donu");
        assert_eq!(country, "RU");

        // Париж: 48.85° с.ш., 2.35° з.д.
        let result = lookup_location(48.85, 2.35);
        assert!(result.is_some());
        let binding = result.as_ref().unwrap();
        let (city, country) = binding.split_once(", ").unwrap();
        assert_eq!(city, "Paris");
        assert_eq!(country, "FR");
    }
}
