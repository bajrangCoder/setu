//! Transport-level types for the WebSocket client.

use bytes::Bytes;
use std::fmt;

use crate::entities::{
    AuthConfigData, AuthTypeData, CloseMetadata, DEFAULT_MAX_FRAME_BYTES, HandshakeMetadata,
    Header, QueryParamData, WebSocketPayload,
};

/// Configuration used to open a WebSocket connection.
#[derive(Debug, Clone)]
pub struct WebSocketConnectConfig {
    pub url: String,
    pub headers: Vec<Header>,
    pub params: Vec<QueryParamData>,
    pub auth: AuthConfigData,
    pub subprotocols: Vec<String>,
    pub max_frame_bytes: usize,
    pub connect_timeout_ms: u64,
    /// Optional generation id carried through for stale-event protection.
    pub generation: u64,
}

impl Default for WebSocketConnectConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            headers: Vec::new(),
            params: Vec::new(),
            auth: AuthConfigData::default(),
            subprotocols: Vec::new(),
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            connect_timeout_ms: CONNECT_TIMEOUT_MS,
            generation: 0,
        }
    }
}

/// Commands the UI can send to a live session.
#[derive(Debug, Clone)]
pub enum WebSocketCommand {
    SendText(String),
    SendBinary(Bytes),
    Ping(Bytes),
    Disconnect,
}

/// Events emitted by the transport task.
#[derive(Debug, Clone)]
pub enum WebSocketEvent {
    Connected(HandshakeMetadata),
    Sent(WebSocketPayload),
    Message(WebSocketPayload),
    Pong(Bytes),
    Closed(CloseMetadata),
    Error(WebSocketError),
}

/// Transport errors with user-facing messages (never includes secrets).
#[derive(Debug, Clone)]
pub struct WebSocketError {
    pub message: String,
    pub kind: WebSocketErrorKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebSocketErrorKind {
    InvalidUrl,
    Handshake,
    Connection,
    Protocol,
    MessageTooLarge,
    Cancelled,
    Other,
}

impl WebSocketError {
    pub fn new(kind: WebSocketErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn invalid_url(message: impl Into<String>) -> Self {
        Self::new(WebSocketErrorKind::InvalidUrl, message)
    }

    pub fn handshake(message: impl Into<String>) -> Self {
        Self::new(WebSocketErrorKind::Handshake, message)
    }

    pub fn connection(message: impl Into<String>) -> Self {
        Self::new(WebSocketErrorKind::Connection, message)
    }

    pub fn cancelled() -> Self {
        Self::new(WebSocketErrorKind::Cancelled, "Connection cancelled")
    }
}

impl fmt::Display for WebSocketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for WebSocketError {}

/// Apply authentication to headers and query params (resolved values only).
pub fn apply_auth(
    auth: &AuthConfigData,
    headers: &mut Vec<Header>,
    params: &mut Vec<QueryParamData>,
) {
    match auth.auth_type {
        AuthTypeData::None => {}
        AuthTypeData::Basic => {
            use base64::Engine as _;
            let credentials = format!("{}:{}", auth.username, auth.password);
            let encoded = base64::engine::general_purpose::STANDARD.encode(credentials);
            upsert_header(headers, "Authorization", format!("Basic {encoded}"));
        }
        AuthTypeData::Bearer => {
            if !auth.token.is_empty() {
                upsert_header(headers, "Authorization", format!("Bearer {}", auth.token));
            }
        }
        AuthTypeData::ApiKey => {
            if auth.api_key_name.is_empty() {
                return;
            }
            if auth.api_key_in_header {
                upsert_header(headers, &auth.api_key_name, auth.api_key_value.clone());
            } else {
                params.push(QueryParamData {
                    key: auth.api_key_name.clone(),
                    value: auth.api_key_value.clone(),
                    enabled: true,
                });
            }
        }
    }
}

fn upsert_header(headers: &mut Vec<Header>, key: &str, value: String) {
    if let Some(header) = headers.iter_mut().find(|h| h.key.eq_ignore_ascii_case(key)) {
        header.value = value;
        header.enabled = true;
    } else {
        headers.push(Header::new(key, value));
    }
}

/// Channel capacity defaults — provide backpressure without unbounded growth.
pub const COMMAND_CHANNEL_CAPACITY: usize = 64;
pub const EVENT_CHANNEL_CAPACITY: usize = 256;

/// Connections that cannot complete promptly should return control to the UI.
pub const CONNECT_TIMEOUT_MS: u64 = 10_000;

/// Graceful close timeout before aborting the socket task.
pub const CLOSE_TIMEOUT_MS: u64 = 1_500;
