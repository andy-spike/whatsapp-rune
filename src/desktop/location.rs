use std::time::Duration;

use rune_dbus::{Connection, MatchRule, ObjectPath, Value};

use crate::domain::Coordinates;

const SERVICE: &str = "org.freedesktop.GeoClue2";
const MANAGER_PATH: &str = "/org/freedesktop/GeoClue2/Manager";
const MANAGER_IFACE: &str = "org.freedesktop.GeoClue2.Manager";
const CLIENT_IFACE: &str = "org.freedesktop.GeoClue2.Client";
const LOCATION_IFACE: &str = "org.freedesktop.GeoClue2.Location";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const RPC_TIMEOUT: Duration = Duration::from_secs(2);
const FIX_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocationError {
    Unavailable,
    Denied,
    Timeout,
    Invalid,
}

impl LocationError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "Location services aren't available on this computer.",
            Self::Denied => "Location access was denied. Check your system location settings.",
            Self::Timeout => "Couldn't get your location in time. Try again.",
            Self::Invalid => "Your location service returned an invalid position.",
        }
    }
}

pub fn current_location() -> Result<Coordinates, LocationError> {
    let conn = Connection::session_timeout(CONNECT_TIMEOUT)
        .map_err(|_| LocationError::Unavailable)?;
    if !conn
        .name_has_owner(SERVICE, RPC_TIMEOUT)
        .map_err(|_| LocationError::Unavailable)?
    {
        return Err(LocationError::Unavailable);
    }
    let client: ObjectPath = conn
        .call(
            Some(SERVICE),
            MANAGER_PATH,
            Some(MANAGER_IFACE),
            "GetClient",
            &(),
            RPC_TIMEOUT,
        )
        .map_err(|error| classify(&error))?;
    let client_path = client.as_str();
    conn.set_property(
        SERVICE,
        client_path,
        CLIENT_IFACE,
        "DesktopId",
        Value::Str("whatsapp-rune".into()),
        RPC_TIMEOUT,
    )
    .map_err(|error| classify(&error))?;
    conn.set_property(
        SERVICE,
        client_path,
        CLIENT_IFACE,
        "RequestedAccuracyLevel",
        Value::U32(8),
        RPC_TIMEOUT,
    )
    .map_err(|error| classify(&error))?;
    let rule = MatchRule::signal()
        .interface(CLIENT_IFACE)
        .member("LocationUpdated")
        .path(client_path);
    let subscription = conn
        .subscribe(rule, RPC_TIMEOUT)
        .map_err(|error| classify(&error))?;
    let started = conn.call::<_, ()>(
        Some(SERVICE),
        client_path,
        Some(CLIENT_IFACE),
        "Start",
        &(),
        RPC_TIMEOUT,
    );
    if let Err(error) = started {
        conn.unsubscribe(subscription);
        return Err(classify(&error));
    }
    let signal = conn
        .wait_signal(subscription, Some(FIX_TIMEOUT), None)
        .map_err(|error| classify(&error));
    conn.unsubscribe(subscription);
    let signal = signal?;
    let (_, location): (ObjectPath, ObjectPath) = signal
        .decode_body()
        .map_err(|_| LocationError::Invalid)?;
    let latitude: f64 = conn
        .get_property(SERVICE, location.as_str(), LOCATION_IFACE, "Latitude", RPC_TIMEOUT)
        .map_err(|error| classify(&error))?;
    let longitude: f64 = conn
        .get_property(SERVICE, location.as_str(), LOCATION_IFACE, "Longitude", RPC_TIMEOUT)
        .map_err(|error| classify(&error))?;
    let _ = conn.call::<_, ()>(
        Some(SERVICE),
        client_path,
        Some(CLIENT_IFACE),
        "Stop",
        &(),
        RPC_TIMEOUT,
    );
    Coordinates::new(latitude, longitude).ok_or(LocationError::Invalid)
}

fn classify(error: &rune_dbus::Error) -> LocationError {
    let text = error.to_string().to_ascii_lowercase();
    if text.contains("timed out") || text.contains("timeout") {
        return LocationError::Timeout;
    }
    if text.contains("accessdenied")
        || text.contains("notallowed")
        || text.contains("not authorized")
        || text.contains("permission")
    {
        return LocationError::Denied;
    }
    if text.contains("serviceunknown")
        || text.contains("namehasnoowner")
        || text.contains("service")
        || text.contains("connection")
        || text.contains("no such")
    {
        return LocationError::Unavailable;
    }
    LocationError::Unavailable
}
