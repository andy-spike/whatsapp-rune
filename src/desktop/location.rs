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
    Disabled,
    Denied,
    Timeout,
    Invalid,
}

impl LocationError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "Location services aren't available on this computer.",
            Self::Disabled => "Location services are turned off. Turn them on in system settings.",
            Self::Denied => "Location access was denied. Check your system location settings.",
            Self::Timeout => "Couldn't get your location in time. Try again.",
            Self::Invalid => "Your location service returned an invalid position.",
        }
    }
}

pub fn current_location() -> Result<Coordinates, LocationError> {
    let conn = Connection::system_timeout(CONNECT_TIMEOUT).map_err(|error| classify(&error))?;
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
    let outcome = (|| -> Result<Coordinates, LocationError> {
        conn.call::<_, ()>(
            Some(SERVICE),
            client_path,
            Some(CLIENT_IFACE),
            "Start",
            &(),
            RPC_TIMEOUT,
        )
        .map_err(|error| classify(&error))?;
        let signal = conn
            .wait_signal(subscription, Some(FIX_TIMEOUT), None)
            .map_err(|error| classify(&error))?;
        let (_, location): (ObjectPath, ObjectPath) = signal
            .decode_body()
            .map_err(|_| LocationError::Invalid)?;
        let latitude: f64 = conn
            .get_property(SERVICE, location.as_str(), LOCATION_IFACE, "Latitude", RPC_TIMEOUT)
            .map_err(|error| classify(&error))?;
        let longitude: f64 = conn
            .get_property(SERVICE, location.as_str(), LOCATION_IFACE, "Longitude", RPC_TIMEOUT)
            .map_err(|error| classify(&error))?;
        Coordinates::new(latitude, longitude).ok_or(LocationError::Invalid)
    })();
    let _ = conn.call::<_, ()>(
        Some(SERVICE),
        client_path,
        Some(CLIENT_IFACE),
        "Stop",
        &(),
        RPC_TIMEOUT,
    );
    conn.unsubscribe(subscription);
    outcome
}

fn classify(error: &rune_dbus::Error) -> LocationError {
    match error {
        rune_dbus::Error::TimedOut | rune_dbus::Error::Cancelled => LocationError::Timeout,
        rune_dbus::Error::Io(_) | rune_dbus::Error::Protocol(_) => LocationError::Unavailable,
        rune_dbus::Error::MethodError { name, .. } => match name.as_str() {
            "org.freedesktop.DBus.Error.AccessDenied"
            | "org.freedesktop.GeoClue2.Error.NotAuthorized"
            | "org.freedesktop.GeoClue2.Error.ClientNotAllowed"
            | "org.freedesktop.portal.Error.NotAllowed" => LocationError::Denied,
            "org.freedesktop.GeoClue2.Error.Disabled" => LocationError::Disabled,
            "org.freedesktop.DBus.Error.ServiceUnknown"
            | "org.freedesktop.DBus.Error.NameHasNoOwner"
            | "org.freedesktop.DBus.Error.Spawn.ServiceNotFound"
            | "org.freedesktop.DBus.Error.Spawn.ExecFailed"
            | "org.freedesktop.DBus.Error.UnknownObject"
            | "org.freedesktop.DBus.Error.UnknownInterface"
            | "org.freedesktop.DBus.Error.UnknownMethod"
            | "org.freedesktop.DBus.Error.UnknownProperty"
            | "org.freedesktop.DBus.Error.NotSupported" => LocationError::Unavailable,
            _ => LocationError::Unavailable,
        },
    }
}
