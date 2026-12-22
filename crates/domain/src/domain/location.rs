use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Coordinates {
    pub latitude: f64,
    pub longitude: f64,
}

impl Coordinates {
    pub fn new(latitude: f64, longitude: f64) -> Option<Self> {
        (latitude.is_finite()
            && longitude.is_finite()
            && (-90.0..=90.0).contains(&latitude)
            && (-180.0..=180.0).contains(&longitude))
            .then_some(Self {
                latitude,
                longitude,
            })
    }

    pub fn formatted(&self) -> String {
        format!("{:.5}, {:.5}", self.latitude, self.longitude)
    }

    pub fn maps_url(&self) -> String {
        format!(
            "https://www.openstreetmap.org/?mlat={:.6}&mlon={:.6}#map=16/{:.6}/{:.6}",
            self.latitude, self.longitude, self.latitude, self.longitude
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocationParseError {
    Empty,
    ShortLink,
    UnsupportedLink,
    InvalidCoordinates,
    OutOfRange,
}

impl LocationParseError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Empty => "Paste coordinates or a map link",
            Self::ShortLink => {
                "Short map links can't be opened offline. Paste the full link or the coordinates."
            }
            Self::UnsupportedLink => {
                "Paste a Google Maps, OpenStreetMap or Apple Maps link, or coordinates like 4.711, -74.0721."
            }
            Self::InvalidCoordinates => {
                "Enter coordinates like 4.711, -74.0721 or paste a map link."
            }
            Self::OutOfRange => {
                "Latitude must be between -90 and 90, longitude between -180 and 180."
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MapLinkKind {
    Google,
    OpenStreetMap,
    Apple,
    Short,
    Unsupported,
}

pub fn parse_location_input(input: &str) -> Result<Coordinates, LocationParseError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(LocationParseError::Empty);
    }
    if trimmed
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("geo:"))
    {
        return parse_geo_uri(&trimmed[4..]);
    }
    if let Some(result) = parse_coordinate_pair(trimmed) {
        return result;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("://") || looks_like_map_host(&lower) {
        if !lower.contains("://") && is_short_link_host(&lower) {
            return Err(LocationParseError::ShortLink);
        }
        return parse_url(trimmed);
    }
    Err(LocationParseError::InvalidCoordinates)
}

fn looks_like_map_host(lower: &str) -> bool {
    let host = lower
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    host == "maps.app.goo.gl"
        || host == "goo.gl"
        || host == "g.co"
        || host == "apple.co"
        || host == "osm.org"
        || host.contains('.')
}

fn is_short_link_host(lower: &str) -> bool {
    lower.starts_with("maps.app.goo.gl")
        || lower.starts_with("goo.gl/")
        || lower.starts_with("goo.gl?")
        || lower.starts_with("g.co/")
        || lower.starts_with("apple.co/")
        || lower.starts_with("osm.org/go/")
        || lower.starts_with("bit.ly/")
}

fn parse_geo_uri(rest: &str) -> Result<Coordinates, LocationParseError> {
    let (base, query) = rest.split_once('?').unwrap_or((rest, ""));
    let base_coords = parse_coordinate_pair(base);
    if let Some(Ok(coords)) = base_coords
        && (coords.latitude != 0.0 || coords.longitude != 0.0)
    {
        return Ok(coords);
    }
    if !query.is_empty() {
        for param in query.split(['&', ';']) {
            let (key, value) = param.split_once('=').unwrap_or(("", param));
            if key.eq_ignore_ascii_case("q") || key.eq_ignore_ascii_case("query") {
                let decoded = percent_decode(value);
                let candidate = decoded.split('(').next().unwrap_or(&decoded);
                if let Some(result) = parse_coordinate_pair(candidate) {
                    return result;
                }
            }
        }
    }
    if let Some(result) = base_coords {
        return result;
    }
    Err(LocationParseError::InvalidCoordinates)
}

fn parse_url(input: &str) -> Result<Coordinates, LocationParseError> {
    let (scheme, rest) = match input.split_once("://") {
        Some((scheme, rest)) => (scheme, rest),
        None => ("https", input),
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(LocationParseError::UnsupportedLink);
    }
    let (rest, fragment) = match rest.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (rest, None),
    };
    let (rest, query) = match rest.split_once('?') {
        Some((before, query)) => (before, query),
        None => (rest, ""),
    };
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, path),
        None => (rest, ""),
    };
    let host = authority.split('@').next_back().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host);
    let host = host.strip_prefix("www.").unwrap_or(host);
    let kind = classify_host(host);
    match kind {
        MapLinkKind::Short => return Err(LocationParseError::ShortLink),
        MapLinkKind::Unsupported => return Err(LocationParseError::UnsupportedLink),
        MapLinkKind::OpenStreetMap if path.starts_with("go/") => {
            return Err(LocationParseError::ShortLink);
        }
        _ => {}
    }
    if let Some(fragment) = fragment
        && let Some(result) = coords_from_fragment(fragment)
    {
        return result;
    }
    if let Some(result) = coords_from_query(query) {
        return result;
    }
    if let Some(result) = coords_from_path(path) {
        return result;
    }
    Err(LocationParseError::InvalidCoordinates)
}

fn classify_host(host: &str) -> MapLinkKind {
    let host = host.to_ascii_lowercase();
    let host = host.as_str();
    if matches!(
        host,
        "maps.app.goo.gl" | "goo.gl" | "g.co" | "bit.ly" | "apple.co"
    ) {
        return MapLinkKind::Short;
    }
    if host == "maps.apple.com" || host.starts_with("maps.apple.") {
        return MapLinkKind::Apple;
    }
    if host == "openstreetmap.org" || host.starts_with("openstreetmap.") || host == "osm.org" {
        return MapLinkKind::OpenStreetMap;
    }
    if host == "maps.google.com"
        || host == "google.com"
        || host.starts_with("google.")
        || host.starts_with("maps.google.")
    {
        return MapLinkKind::Google;
    }
    MapLinkKind::Unsupported
}

fn coords_from_fragment(fragment: &str) -> Option<Result<Coordinates, LocationParseError>> {
    let decoded = percent_decode(fragment);
    let fields: Vec<(String, String)> = decoded
        .split('&')
        .map(|part| {
            let (key, value) = part.split_once('=').unwrap_or(("", part));
            (key.to_ascii_lowercase(), value.to_owned())
        })
        .collect();
    for (key, value) in &fields {
        if key == "map" {
            let mut pieces = value.split('/');
            let _zoom = pieces.next()?;
            let lat = pieces.next()?;
            let lng = pieces.next()?;
            if let Some(result) = parse_numbers(lat, lng) {
                return Some(result);
            }
        }
    }
    pair_from_fields(&fields, &["lat", "mlat"], &["lon", "lng", "mlon"])
}

fn coords_from_query(query: &str) -> Option<Result<Coordinates, LocationParseError>> {
    let fields: Vec<(String, String)> = query
        .split('&')
        .map(|part| {
            let (key, value) = part.split_once('=').unwrap_or(("", part));
            (
                percent_decode(key).to_ascii_lowercase(),
                percent_decode(value),
            )
        })
        .collect();
    if let Some(result) = pair_from_fields(
        &fields,
        &["mlat", "lat"],
        &["mlon", "lon", "lng"],
    ) {
        return Some(result);
    }
    for key in [
        "q",
        "query",
        "ll",
        "sll",
        "saddr",
        "daddr",
        "destination",
        "center",
        "coordinate",
    ] {
        let Some(value) = fields
            .iter()
            .find(|(field, _)| field == key)
            .map(|(_, value)| value.as_str())
        else {
            continue;
        };
        let candidate = value.trim();
        let candidate = candidate
            .split(['(', ' '])
            .next()
            .unwrap_or(candidate);
        if let Some(result) = parse_coordinate_pair(candidate) {
            return Some(result);
        }
        if key == "q" || key == "query" {
            let pieces: Vec<&str> = candidate.split(',').map(str::trim).collect();
            if pieces.len() >= 2
                && let Some(result) = parse_numbers(pieces[0], pieces[1])
            {
                return Some(result);
            }
        }
    }
    None
}

fn pair_from_fields(
    fields: &[(String, String)],
    lat_keys: &[&str],
    lng_keys: &[&str],
) -> Option<Result<Coordinates, LocationParseError>> {
    let lat = lat_keys.iter().find_map(|key| {
        fields
            .iter()
            .find(|(field, _)| field == key)
            .map(|(_, value)| value.as_str())
    })?;
    let lng = lng_keys.iter().find_map(|key| {
        fields
            .iter()
            .find(|(field, _)| field == key)
            .map(|(_, value)| value.as_str())
    })?;
    parse_numbers(lat, lng)
}

fn coords_from_path(path: &str) -> Option<Result<Coordinates, LocationParseError>> {
    let decoded = percent_decode(path);
    if let Some(at) = decoded.find('@') {
        let tail = &decoded[at + 1..];
        let piece = tail.split(['/', '?', '!']).next()?;
        if let Some(result) = parse_coordinate_prefix(piece) {
            return Some(result);
        }
    }
    let segments: Vec<&str> = decoded
        .trim_start_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    for window in segments.windows(2) {
        if let Some(result) = parse_numbers(window[0], window[1]) {
            return Some(result);
        }
    }
    for segment in segments {
        if let Some(result) = parse_coordinate_pair(segment) {
            return Some(result);
        }
    }
    None
}

fn parse_coordinate_prefix(input: &str) -> Option<Result<Coordinates, LocationParseError>> {
    let parts: Vec<&str> = input
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() < 2 {
        return None;
    }
    parse_numbers(parts[0], parts[1])
}

fn parse_coordinate_pair(input: &str) -> Option<Result<Coordinates, LocationParseError>> {
    let normalized = input.trim().replace([';', '\t'], ",");
    let parts: Vec<&str> = normalized
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() != 2 {
        return None;
    }
    parse_numbers(parts[0], parts[1])
}

fn parse_numbers(first: &str, second: &str) -> Option<Result<Coordinates, LocationParseError>> {
    let latitude: f64 = first.trim().parse().ok()?;
    let longitude: f64 = second.trim().parse().ok()?;
    if !latitude.is_finite() || !longitude.is_finite() {
        return Some(Err(LocationParseError::InvalidCoordinates));
    }
    Some(
        Coordinates::new(latitude, longitude).ok_or(LocationParseError::OutOfRange),
    )
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
