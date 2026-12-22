use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use rune_dbus::{
    Connection, EncodeBody, Error, MatchRule, ObjectPath, SubscriptionId, Value, VarDict,
};

use crate::media::{
    PortalResponseCode, PortalValue, ScreenShareCancellation, ScreenShareError,
    ScreenShareProvider, ScreenSource, ScreenSourceLease, portal_first_stream_node,
    portal_request_path, portal_response_code, portal_response_error, portal_session_handle,
};

const DEST: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SCREENCAST_IFACE: &str = "org.freedesktop.portal.ScreenCast";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
const SESSION_IFACE: &str = "org.freedesktop.portal.Session";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const RPC_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);
const SESSION_POLL_TIMEOUT: Duration = Duration::from_millis(100);

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

pub struct ScreenCastPortal;

impl ScreenCastPortal {
    pub fn new() -> Self {
        Self
    }
}

impl Default for ScreenCastPortal {
    fn default() -> Self {
        Self::new()
    }
}

fn next_token(prefix: &str) -> String {
    let seq = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    format!("wa_rune_screen_{prefix}_{seq}")
}

fn classify(error: &Error) -> ScreenShareError {
    if let Some(name) = error.error_name() {
        if matches!(
            name,
            "org.freedesktop.portal.Error.NotAllowed"
                | "org.freedesktop.portal.Error.Cancelled"
                | "org.freedesktop.DBus.Error.AccessDenied"
        ) {
            return if name.contains("Cancelled") {
                ScreenShareError::Cancelled
            } else {
                ScreenShareError::Denied
            };
        }
        if rune_dbus::is_unavailable_error_name(name) {
            return ScreenShareError::Unavailable;
        }
    }
    match error {
        Error::Io(_) | Error::TimedOut | Error::Cancelled | Error::Protocol(_) => {
            ScreenShareError::Unavailable
        }
        Error::MethodError { .. } => ScreenShareError::Failed,
    }
}

fn cancel_error() -> ScreenShareError {
    ScreenShareError::Cancelled
}

fn to_portal_value(value: &Value) -> PortalValue {
    match value.unwrap_variants() {
        Value::Str(text) => PortalValue::Str(text.clone()),
        Value::ObjectPath(path) => PortalValue::ObjectPath(path.as_str().to_owned()),
        Value::U32(number) => PortalValue::U32(*number),
        Value::U8(number) => PortalValue::U32(u32::from(*number)),
        Value::I32(number) => PortalValue::U32((*number).max(0) as u32),
        Value::Bool(flag) => PortalValue::Bool(*flag),
        Value::Array(_, items) => {
            PortalValue::Array(items.iter().map(to_portal_value).collect())
        }
        Value::Struct(fields) => {
            PortalValue::Struct(fields.iter().map(to_portal_value).collect())
        }
        Value::Dict(_, _, entries) => PortalValue::Dict(
            entries
                .iter()
                .map(|(key, value)| {
                    let key = match key.unwrap_variants() {
                        Value::Str(text) => text.clone(),
                        other => format!("{other:?}"),
                    };
                    (key, to_portal_value(value))
                })
                .collect(),
        ),
        _ => PortalValue::Bool(false),
    }
}

fn results_to_portal(results: &VarDict) -> PortalValue {
    PortalValue::Dict(
        results
            .iter()
            .map(|(key, value)| (key.clone(), to_portal_value(value)))
            .collect(),
    )
}

fn close_request(conn: &Connection, path: &str) {
    let _ = conn.call::<_, ()>(
        Some(DEST),
        path,
        Some(REQUEST_IFACE),
        "Close",
        &(),
        CLOSE_TIMEOUT,
    );
}

fn close_session(conn: &Connection, path: &str) {
    let _ = conn.call::<_, ()>(
        Some(DEST),
        path,
        Some(SESSION_IFACE),
        "Close",
        &(),
        CLOSE_TIMEOUT,
    );
}

fn response_rule(request_path: &str) -> MatchRule {
    MatchRule::signal()
        .sender(DEST)
        .path(request_path)
        .interface(REQUEST_IFACE)
        .member("Response")
}

fn portal_request<B: EncodeBody>(
    conn: &Connection,
    cancel: &ScreenShareCancellation,
    method: &str,
    token: &str,
    body: &B,
) -> Result<(u32, PortalValue), ScreenShareError> {
    if cancel.is_cancelled() {
        return Err(cancel_error());
    }
    let unique = conn.unique_name().ok_or(ScreenShareError::Unavailable)?;
    let mut request_path =
        portal_request_path(unique, token).ok_or(ScreenShareError::Unavailable)?;
    let subscription = conn
        .subscribe(response_rule(&request_path), RPC_TIMEOUT)
        .map_err(|error| classify(&error))?;
    if cancel.is_cancelled() {
        conn.unsubscribe(subscription);
        return Err(cancel_error());
    }
    let reply = conn.call_with_options::<_, ObjectPath>(
        Some(DEST),
        PATH,
        Some(SCREENCAST_IFACE),
        method,
        body,
        RPC_TIMEOUT,
        Some(cancel.poll_fd()),
        false,
    );
    let handle = match reply {
        Ok(handle) => handle,
        Err(error) => {
            conn.unsubscribe(subscription);
            if cancel.is_cancelled() {
                close_request(conn, &request_path);
                return Err(cancel_error());
            }
            return Err(classify(&error));
        }
    };
    if handle.as_str() != request_path {
        conn.unsubscribe(subscription);
        request_path = handle.as_str().to_owned();
        let subscription = conn
            .subscribe(response_rule(&request_path), RPC_TIMEOUT)
            .map_err(|error| classify(&error))?;
        let signal = conn.wait_signal(
            subscription,
            Some(RESPONSE_TIMEOUT),
            Some(cancel.poll_fd()),
        );
        conn.unsubscribe(subscription);
        return finish_response(conn, cancel, &request_path, signal);
    }
    let signal = conn.wait_signal(subscription, Some(RESPONSE_TIMEOUT), Some(cancel.poll_fd()));
    conn.unsubscribe(subscription);
    finish_response(conn, cancel, &request_path, signal)
}

fn finish_response(
    conn: &Connection,
    cancel: &ScreenShareCancellation,
    request_path: &str,
    signal: Result<rune_dbus::Message, Error>,
) -> Result<(u32, PortalValue), ScreenShareError> {
    if cancel.is_cancelled() {
        close_request(conn, request_path);
        return Err(cancel_error());
    }
    let message = match signal {
        Ok(message) => message,
        Err(error) => {
            close_request(conn, request_path);
            if cancel.is_cancelled() || matches!(error, Error::Cancelled) {
                return Err(cancel_error());
            }
            return Err(classify(&error));
        }
    };
    let (code, results) = match message.decode_body::<(u32, VarDict)>() {
        Ok(decoded) => decoded,
        Err(error) => {
            close_request(conn, request_path);
            return Err(classify(&error));
        }
    };
    if portal_response_code(code) != PortalResponseCode::Ready {
        close_request(conn, request_path);
        if let Some(error) = portal_response_error(portal_response_code(code)) {
            return Err(error);
        }
    }
    Ok((code, results_to_portal(&results)))
}

fn options_with_token(token: &str) -> VarDict {
    let mut options: VarDict = HashMap::new();
    options.insert("handle_token".to_owned(), Value::Str(token.to_owned()));
    options
}

struct PortalSession {
    conn: Arc<Connection>,
    path: Option<String>,
    stop: Arc<AtomicBool>,
    monitor: Option<JoinHandle<()>>,
}

impl PortalSession {
    fn close(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(path) = self.path.take() {
            close_session(&self.conn, &path);
        }
        self.conn.close();
        if let Some(join) = self.monitor.take() {
            let _ = join.join();
        }
    }
}

fn acquire_session(
    cancel: &ScreenShareCancellation,
) -> Result<ScreenSourceLease, ScreenShareError> {
    let conn = Arc::new(
        Connection::session_timeout(CONNECT_TIMEOUT).map_err(|error| classify(&error))?,
    );
    let mut session_path: Option<ObjectPath> = None;
    let mut subscription: Option<SubscriptionId> = None;
    let outcome = (|| -> Result<(u32, OwnedFd), ScreenShareError> {
        let create_token = next_token("create");
        let mut create_options = options_with_token(&create_token);
        create_options.insert(
            "session_handle_token".to_owned(),
            Value::Str(next_token("session")),
        );
        let (code, results) = portal_request(
            &conn,
            cancel,
            "CreateSession",
            &create_token,
            &(create_options,),
        )?;
        if let Some(error) = portal_response_error(portal_response_code(code)) {
            return Err(error);
        }
        let handle = portal_session_handle(&results).ok_or(ScreenShareError::Failed)?;
        let session = ObjectPath::new(handle).map_err(|_| ScreenShareError::Failed)?;
        let session_rule = MatchRule::signal()
            .sender(DEST)
            .path(session.as_str())
            .interface(SESSION_IFACE)
            .member("Closed");
        subscription = Some(
            conn.subscribe(session_rule, RPC_TIMEOUT)
                .map_err(|error| classify(&error))?,
        );
        session_path = Some(session.clone());

        if cancel.is_cancelled() {
            return Err(cancel_error());
        }
        let select_token = next_token("select");
        let mut select_options = options_with_token(&select_token);
        select_options.insert("types".to_owned(), Value::U32(3));
        select_options.insert("multiple_choices".to_owned(), Value::Bool(false));
        select_options.insert("cursor_mode".to_owned(), Value::U32(2));
        let (_code, _results) = portal_request(
            &conn,
            cancel,
            "SelectSources",
            &select_token,
            &(session.clone(), select_options),
        )?;

        if cancel.is_cancelled() {
            return Err(cancel_error());
        }
        let start_token = next_token("start");
        let start_options = options_with_token(&start_token);
        let (_code, results) = portal_request(
            &conn,
            cancel,
            "Start",
            &start_token,
            &(session.clone(), String::new(), start_options),
        )?;
        let node_id = portal_first_stream_node(&results).ok_or(ScreenShareError::Failed)?;

        if cancel.is_cancelled() {
            return Err(cancel_error());
        }
        let empty_options: VarDict = HashMap::new();
        let fd: OwnedFd = conn
            .call_with_options(
                Some(DEST),
                PATH,
                Some(SCREENCAST_IFACE),
                "OpenPipeWireRemote",
                &(session, empty_options),
                RPC_TIMEOUT,
                Some(cancel.poll_fd()),
                false,
            )
            .map_err(|error| {
                if cancel.is_cancelled() {
                    cancel_error()
                } else {
                    classify(&error)
                }
            })?;
        Ok((node_id, fd))
    })();

    match outcome {
        Ok((node_id, fd)) => {
            let closed = Arc::new(AtomicBool::new(false));
            let stop = Arc::new(AtomicBool::new(false));
            let monitor = {
                let conn = conn.clone();
                let closed = closed.clone();
                let stop = stop.clone();
                let sub = subscription.take();
                std::thread::Builder::new()
                    .name("wa-screencast-session".into())
                    .spawn(move || {
                        let Some(sub) = sub else {
                            return;
                        };
                        while !stop.load(Ordering::SeqCst) {
                            match conn.wait_signal(sub, Some(SESSION_POLL_TIMEOUT), None) {
                                Ok(_) => {
                                    closed.store(true, Ordering::SeqCst);
                                    break;
                                }
                                Err(Error::TimedOut) => {}
                                Err(_) => {
                                    if !stop.load(Ordering::SeqCst) {
                                        closed.store(true, Ordering::SeqCst);
                                    }
                                    break;
                                }
                            }
                        }
                    })
                    .ok()
            };
            let owner = PortalSession {
                conn,
                path: session_path.map(ObjectPath::into_inner),
                stop,
                monitor,
            };
            let lease = ScreenSourceLease::with_portal_closed(
                ScreenSource { fd, node_id },
                move || owner.close(),
                closed,
            );
            Ok(lease)
        }
        Err(error) => {
            if let Some(sub) = subscription {
                conn.unsubscribe(sub);
            }
            if let Some(path) = session_path {
                close_session(&conn, path.as_str());
            }
            drop(conn);
            Err(error)
        }
    }
}

impl ScreenShareProvider for ScreenCastPortal {
    fn acquire(
        &self,
        cancel: &ScreenShareCancellation,
    ) -> Result<ScreenSourceLease, ScreenShareError> {
        acquire_session(cancel)
    }
}
