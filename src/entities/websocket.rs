//! WebSocket request configuration and pure session state.

use bytes::Bytes;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use uuid::Uuid;

use super::{Header, RequestData};

/// Maximum messages retained in the session timeline.
pub const DEFAULT_MAX_MESSAGES: usize = 1_000;
/// Approximate total payload budget retained in the timeline (~10 MiB).
pub const DEFAULT_MAX_TIMELINE_BYTES: usize = 10 * 1024 * 1024;
/// Default max incoming frame size (16 MiB).
pub const DEFAULT_MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// Preview length for binary/text payloads in the UI.
pub const PREVIEW_MAX_CHARS: usize = 256;
/// Maximum frames retained for one persisted History entry.
pub const HISTORY_MAX_MESSAGES: usize = 100;
/// Maximum exact payload data retained for one persisted History entry (256 KiB).
pub const HISTORY_MAX_TIMELINE_BYTES: usize = 256 * 1024;

/// A query parameter for WebSocket URL construction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryParamData {
    pub key: String,
    pub value: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

impl QueryParamData {
    #[cfg(test)]
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            enabled: true,
        }
    }
}

/// Persisted authentication configuration for WebSocket requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthTypeData {
    #[default]
    None,
    Basic,
    Bearer,
    ApiKey,
}

/// Serializable auth config (secrets stored as templates, never resolved).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AuthConfigData {
    #[serde(default)]
    pub auth_type: AuthTypeData,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub api_key_name: String,
    #[serde(default)]
    pub api_key_value: String,
    /// When true, API key is sent as a header; otherwise as a query parameter.
    #[serde(default = "default_true")]
    pub api_key_in_header: bool,
}

/// Persisted WebSocket request configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebSocketRequestData {
    pub id: Uuid,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub params: Vec<QueryParamData>,
    #[serde(default)]
    pub headers: Vec<Header>,
    #[serde(default)]
    pub auth: AuthConfigData,
    #[serde(default)]
    pub subprotocols: Vec<String>,
}

impl Default for WebSocketRequestData {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::from("New WebSocket"),
            url: String::new(),
            params: Vec::new(),
            headers: Vec::new(),
            auth: AuthConfigData::default(),
            subprotocols: Vec::new(),
        }
    }
}

impl WebSocketRequestData {
    pub fn display_name(&self) -> String {
        if !self.name.is_empty() && self.name != "New WebSocket" && self.name != "New Request" {
            return self.name.clone();
        }
        if !self.url.is_empty() {
            return self
                .url
                .trim_start_matches("wss://")
                .trim_start_matches("ws://")
                .chars()
                .take(40)
                .collect();
        }
        "New WebSocket".to_string()
    }
}

/// Tagged saved-request type for collection storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "request_kind", content = "data", rename_all = "snake_case")]
pub enum SavedRequestData {
    Http(RequestData),
    WebSocket(WebSocketRequestData),
}

impl SavedRequestData {
    pub fn name(&self) -> &str {
        match self {
            Self::Http(r) => &r.name,
            Self::WebSocket(r) => &r.name,
        }
    }

    pub fn set_name(&mut self, name: String) {
        match self {
            Self::Http(r) => r.name = name,
            Self::WebSocket(r) => r.name = name,
        }
    }

    pub fn url(&self) -> &str {
        match self {
            Self::Http(r) => &r.url,
            Self::WebSocket(r) => &r.url,
        }
    }

    pub fn is_websocket(&self) -> bool {
        matches!(self, Self::WebSocket(_))
    }

    #[cfg(test)]
    pub fn as_http(&self) -> Option<&RequestData> {
        match self {
            Self::Http(r) => Some(r),
            Self::WebSocket(_) => None,
        }
    }

    #[cfg(test)]
    pub fn as_websocket(&self) -> Option<&WebSocketRequestData> {
        match self {
            Self::WebSocket(r) => Some(r),
            Self::Http(_) => None,
        }
    }
}

/// Runtime connection state for a WebSocket session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WebSocketConnectionState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Closing,
}

impl WebSocketConnectionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disconnected => "Disconnected",
            Self::Connecting => "Connecting",
            Self::Connected => "Connected",
            Self::Closing => "Closing",
        }
    }

    pub fn can_connect(self) -> bool {
        matches!(self, Self::Disconnected)
    }

    pub fn can_send(self) -> bool {
        matches!(self, Self::Connected)
    }

    pub fn button_label(self) -> &'static str {
        match self {
            Self::Disconnected => "Connect",
            Self::Connecting => "Cancel",
            Self::Connected => "Disconnect",
            Self::Closing => "Disconnect",
        }
    }
}

/// Direction of a timeline entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageDirection {
    Sent,
    Received,
    System,
}

impl MessageDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "Sent",
            Self::Received => "Received",
            Self::System => "Event",
        }
    }
}

/// Message payload kinds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WebSocketPayload {
    Text(String),
    Binary(Bytes),
    Ping(Bytes),
    Pong(Bytes),
    Close { code: Option<u16>, reason: String },
    Error(String),
}

impl WebSocketPayload {
    pub fn size_bytes(&self) -> usize {
        match self {
            Self::Text(s) => s.len(),
            Self::Binary(b) | Self::Ping(b) | Self::Pong(b) => b.len(),
            Self::Close { reason, .. } => reason.len() + 2,
            Self::Error(s) => s.len(),
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::Text(_) => "Text",
            Self::Binary(_) => "Binary",
            Self::Ping(_) => "Ping",
            Self::Pong(_) => "Pong",
            Self::Close { .. } => "Close",
            Self::Error(_) => "Error",
        }
    }

    /// Human-readable preview truncated for the timeline.
    pub fn preview(&self) -> String {
        match self {
            Self::Text(s) => truncate_preview(s),
            Self::Binary(b) => format_binary_preview(b),
            Self::Ping(b) => {
                if b.is_empty() {
                    "ping".to_string()
                } else {
                    format!("ping ({})", format_byte_size(b.len()))
                }
            }
            Self::Pong(b) => {
                if b.is_empty() {
                    "pong".to_string()
                } else {
                    format!("pong ({})", format_byte_size(b.len()))
                }
            }
            Self::Close { code, reason } => {
                let code_str = code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "—".to_string());
                if reason.is_empty() {
                    format!("code {code_str}")
                } else {
                    format!("code {code_str}: {reason}")
                }
            }
            Self::Error(s) => truncate_preview(s),
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s),
            Self::Error(s) => Some(s),
            _ => None,
        }
    }
}

/// A single entry in the message timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSocketMessageEntry {
    pub sequence: u64,
    pub direction: MessageDirection,
    pub payload: WebSocketPayload,
    pub timestamp: DateTime<Utc>,
    pub size_bytes: usize,
}

impl WebSocketMessageEntry {
    pub fn new(sequence: u64, direction: MessageDirection, payload: WebSocketPayload) -> Self {
        let size_bytes = payload.size_bytes();
        Self {
            sequence,
            direction,
            payload,
            timestamp: Utc::now(),
            size_bytes,
        }
    }

    pub fn format_time(&self) -> String {
        self.timestamp.format("%H:%M:%S%.3f").to_string()
    }
}

/// Handshake metadata captured on connect.
#[derive(Debug, Clone, Default)]
pub struct HandshakeMetadata {
    pub duration_ms: u64,
    pub response_headers: Vec<(String, String)>,
    pub selected_subprotocol: Option<String>,
    pub status_code: Option<u16>,
}

/// Compact, persisted outcome for a WebSocket connection attempt.
///
/// Message frames intentionally stay in the live session instead of History so
/// a chatty socket cannot make the history store grow without bound.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSocketHistoryResult {
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_subprotocol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<WebSocketMessageEntry>,
}

impl WebSocketHistoryResult {
    pub fn connected(meta: &HandshakeMetadata) -> Self {
        Self {
            connected: true,
            duration_ms: Some(meta.duration_ms),
            status_code: meta.status_code,
            selected_subprotocol: meta.selected_subprotocol.clone(),
            error: None,
            messages: Vec::new(),
        }
    }

    pub fn failed(error: String) -> Self {
        Self {
            connected: false,
            duration_ms: None,
            status_code: None,
            selected_subprotocol: None,
            error: Some(error),
            messages: Vec::new(),
        }
    }

    /// Append an exact timeline entry while keeping History storage bounded.
    /// Frames larger than the complete per-entry budget are intentionally not
    /// persisted; the live session still retains them under its own limits.
    pub fn append_message(&mut self, entry: &WebSocketMessageEntry) -> bool {
        if entry.size_bytes > HISTORY_MAX_TIMELINE_BYTES {
            return false;
        }

        let mut stored_bytes: usize = self.messages.iter().map(|message| message.size_bytes).sum();
        while self.messages.len() >= HISTORY_MAX_MESSAGES
            || stored_bytes.saturating_add(entry.size_bytes) > HISTORY_MAX_TIMELINE_BYTES
        {
            if self.messages.is_empty() {
                break;
            }
            let removed = self.messages.remove(0);
            stored_bytes = stored_bytes.saturating_sub(removed.size_bytes);
        }
        self.messages.push(entry.clone());
        true
    }
}

/// Close frame metadata.
#[derive(Debug, Clone, Default)]
pub struct CloseMetadata {
    pub code: Option<u16>,
    pub reason: String,
    pub remote: bool,
}

/// Resource limits for the session timeline.
#[derive(Debug, Clone, Copy)]
pub struct SessionLimits {
    pub max_messages: usize,
    pub max_timeline_bytes: usize,
}

impl Default for SessionLimits {
    fn default() -> Self {
        Self {
            max_messages: DEFAULT_MAX_MESSAGES,
            max_timeline_bytes: DEFAULT_MAX_TIMELINE_BYTES,
        }
    }
}

/// Pure session controller / state reducer.
#[derive(Debug, Clone)]
pub struct WebSocketSessionState {
    pub connection_state: WebSocketConnectionState,
    pub generation: u64,
    pub handshake: Option<HandshakeMetadata>,
    pub messages: VecDeque<Arc<WebSocketMessageEntry>>,
    pub next_sequence: u64,
    pub timeline_bytes: usize,
    pub last_error: Option<String>,
    pub close: Option<CloseMetadata>,
    pub sent_messages: u64,
    pub received_messages: u64,
    pub sent_bytes: u64,
    pub received_bytes: u64,
    pub limits: SessionLimits,
}

impl Default for WebSocketSessionState {
    fn default() -> Self {
        Self::new(SessionLimits::default())
    }
}

impl WebSocketSessionState {
    pub fn new(limits: SessionLimits) -> Self {
        Self {
            connection_state: WebSocketConnectionState::Disconnected,
            generation: 0,
            handshake: None,
            messages: VecDeque::new(),
            next_sequence: 1,
            timeline_bytes: 0,
            last_error: None,
            close: None,
            sent_messages: 0,
            received_messages: 0,
            sent_bytes: 0,
            received_bytes: 0,
            limits,
        }
    }

    /// Restore a completed session transcript for read-only History viewing.
    pub fn restore_history(&mut self, result: &WebSocketHistoryResult) {
        self.messages = result.messages.iter().cloned().map(Arc::new).collect();
        self.timeline_bytes = self.messages.iter().map(|message| message.size_bytes).sum();
        self.next_sequence = self
            .messages
            .back()
            .map_or(1, |message| message.sequence.wrapping_add(1));
        self.sent_messages = 0;
        self.received_messages = 0;
        self.sent_bytes = 0;
        self.received_bytes = 0;
        for message in &self.messages {
            match message.direction {
                MessageDirection::Sent => {
                    self.sent_messages = self.sent_messages.saturating_add(1);
                    self.sent_bytes = self.sent_bytes.saturating_add(message.size_bytes as u64);
                }
                MessageDirection::Received => {
                    self.received_messages = self.received_messages.saturating_add(1);
                    self.received_bytes = self
                        .received_bytes
                        .saturating_add(message.size_bytes as u64);
                }
                MessageDirection::System => {}
            }
        }
        self.handshake = if result.connected {
            Some(HandshakeMetadata {
                duration_ms: result.duration_ms.unwrap_or_default(),
                response_headers: Vec::new(),
                selected_subprotocol: result.selected_subprotocol.clone(),
                status_code: result.status_code,
            })
        } else {
            None
        };
        self.last_error = result.error.clone();
        self.connection_state = WebSocketConnectionState::Disconnected;
    }

    /// Begin a new connection attempt; returns the generation for this attempt.
    pub fn begin_connect(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.connection_state = WebSocketConnectionState::Connecting;
        self.handshake = None;
        self.last_error = None;
        self.close = None;
        self.generation
    }

    /// Ignore events whose generation does not match the active session.
    pub fn is_current_generation(&self, generation: u64) -> bool {
        self.generation == generation
    }

    pub fn on_connected(&mut self, generation: u64, meta: HandshakeMetadata) {
        if !self.is_current_generation(generation) {
            return;
        }
        self.connection_state = WebSocketConnectionState::Connected;
        let duration = meta.duration_ms;
        let protocol = meta
            .selected_subprotocol
            .clone()
            .unwrap_or_else(|| "none".to_string());
        self.handshake = Some(meta);
        self.push_system(WebSocketPayload::Text(format!(
            "Connected in {duration} ms · protocol: {protocol}"
        )));
    }

    pub fn on_message(&mut self, generation: u64, payload: WebSocketPayload) {
        if !self.is_current_generation(generation) {
            return;
        }
        let size = payload.size_bytes() as u64;
        self.received_messages = self.received_messages.saturating_add(1);
        self.received_bytes = self.received_bytes.saturating_add(size);
        self.push(MessageDirection::Received, payload);
    }

    pub fn on_pong(&mut self, generation: u64, data: Bytes) {
        if !self.is_current_generation(generation) {
            return;
        }
        self.push(MessageDirection::Received, WebSocketPayload::Pong(data));
    }

    pub fn on_sent(&mut self, generation: u64, payload: WebSocketPayload) {
        if !self.is_current_generation(generation) {
            return;
        }
        let size = payload.size_bytes() as u64;
        self.sent_messages = self.sent_messages.saturating_add(1);
        self.sent_bytes = self.sent_bytes.saturating_add(size);
        self.push(MessageDirection::Sent, payload);
    }

    pub fn on_closing(&mut self, generation: u64) {
        if !self.is_current_generation(generation) {
            return;
        }
        if matches!(
            self.connection_state,
            WebSocketConnectionState::Connected | WebSocketConnectionState::Connecting
        ) {
            self.connection_state = WebSocketConnectionState::Closing;
        }
    }

    pub fn on_closed(&mut self, generation: u64, meta: CloseMetadata) {
        if !self.is_current_generation(generation) {
            return;
        }
        self.connection_state = WebSocketConnectionState::Disconnected;
        let code = meta.code;
        let reason = if meta.reason.is_empty() {
            if meta.remote {
                "Server closed the connection".to_string()
            } else {
                "Client closed the connection".to_string()
            }
        } else {
            meta.reason.clone()
        };
        self.close = Some(meta);
        self.push_system(WebSocketPayload::Close { code, reason });
    }

    pub fn on_error(&mut self, generation: u64, error: String) {
        if !self.is_current_generation(generation) {
            return;
        }
        self.connection_state = WebSocketConnectionState::Disconnected;
        self.last_error = Some(error.clone());
        self.push_system(WebSocketPayload::Error(error));
    }

    pub fn on_cancelled(&mut self, generation: u64) {
        if !self.is_current_generation(generation) {
            return;
        }
        self.connection_state = WebSocketConnectionState::Disconnected;
        self.push_system(WebSocketPayload::Text("Connection cancelled".to_string()));
    }

    pub fn clear_messages(&mut self) {
        self.messages.clear();
        self.timeline_bytes = 0;
        self.next_sequence = 1;
    }

    fn push_system(&mut self, payload: WebSocketPayload) {
        self.push(MessageDirection::System, payload);
    }

    fn push(&mut self, direction: MessageDirection, payload: WebSocketPayload) {
        let entry = Arc::new(WebSocketMessageEntry::new(
            self.next_sequence,
            direction,
            payload,
        ));
        self.next_sequence = self.next_sequence.wrapping_add(1);
        self.timeline_bytes = self.timeline_bytes.saturating_add(entry.size_bytes);
        self.messages.push_back(entry);
        self.evict_if_needed();
    }

    fn evict_if_needed(&mut self) {
        while self.messages.len() > self.limits.max_messages
            || self.timeline_bytes > self.limits.max_timeline_bytes
        {
            if self.messages.is_empty() {
                break;
            }
            let Some(removed) = self.messages.pop_front() else {
                break;
            };
            self.timeline_bytes = self.timeline_bytes.saturating_sub(removed.size_bytes);
        }
    }
}

/// Validate and normalize a WebSocket URL scheme.
pub fn validate_ws_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".to_string());
    }
    let uri: http::Uri = trimmed
        .parse()
        .map_err(|_| "Enter a valid WebSocket URL".to_string())?;
    if !matches!(uri.scheme_str(), Some("ws" | "wss")) {
        return Err("URL must start with ws:// or wss://".to_string());
    }
    if uri.host().is_none_or(str::is_empty) {
        return Err("WebSocket URL must include a host".to_string());
    }
    Ok(())
}

/// Append enabled query parameters to a URL.
pub fn append_query_params(base_url: &str, params: &[QueryParamData]) -> String {
    let enabled: Vec<&QueryParamData> = params
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty())
        .collect();
    if enabled.is_empty() {
        return base_url.to_string();
    }

    let query = enabled
        .iter()
        .map(|p| {
            if p.value.is_empty() {
                urlencoding::encode(&p.key).into_owned()
            } else {
                format!(
                    "{}={}",
                    urlencoding::encode(&p.key),
                    urlencoding::encode(&p.value)
                )
            }
        })
        .collect::<Vec<_>>()
        .join("&");

    let (url_without_fragment, fragment) = base_url
        .split_once('#')
        .map_or((base_url, None), |(url, fragment)| (url, Some(fragment)));
    let separator = if url_without_fragment.contains('?') {
        if url_without_fragment.ends_with('?') || url_without_fragment.ends_with('&') {
            ""
        } else {
            "&"
        }
    } else {
        "?"
    };
    let mut result = format!("{url_without_fragment}{separator}{query}");
    if let Some(fragment) = fragment {
        result.push('#');
        result.push_str(fragment);
    }
    result
}

/// Parse a comma-separated subprotocol list.
pub fn parse_subprotocols(input: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    input
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .filter(|value| seen.insert((*value).to_string()))
        .map(ToString::to_string)
        .collect()
}

/// Format byte size for display.
pub fn format_byte_size(bytes: usize) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    let b = bytes as f64;
    if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn truncate_preview(s: &str) -> String {
    let mut chars = s.chars();
    let preview: String = chars.by_ref().take(PREVIEW_MAX_CHARS).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else {
        preview
    }
}

fn format_binary_preview(bytes: &Bytes) -> String {
    if bytes.is_empty() {
        return "empty".to_string();
    }
    let preview_len = bytes.len().min(16);
    let hex: String = bytes[..preview_len]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let suffix = if bytes.len() > preview_len { "…" } else { "" };
    format!("{} · {hex}{suffix}", format_byte_size(bytes.len()))
}

/// Pretty-format JSON text if valid; otherwise return original with error.
pub fn format_json(text: &str) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("Invalid JSON: {e}"))?;
    serde_json::to_string_pretty(&value).map_err(|e| format!("Failed to format JSON: {e}"))
}

/// Compact JSON for sending (validates first).
pub fn compact_json(text: &str) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("Invalid JSON: {e}"))?;
    serde_json::to_string(&value).map_err(|e| format!("Failed to serialize JSON: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ws_schemes() {
        assert!(validate_ws_url("ws://localhost:9001").is_ok());
        assert!(validate_ws_url("wss://example.com/socket").is_ok());
        assert!(validate_ws_url("http://example.com").is_err());
        assert!(validate_ws_url("ws://").is_err());
        assert!(validate_ws_url("ws:///socket").is_err());
        assert!(validate_ws_url("").is_err());
        assert!(validate_ws_url("  ").is_err());
    }

    #[test]
    fn appends_query_params_encoded() {
        let params = vec![
            QueryParamData::new("q", "hello world"),
            QueryParamData {
                key: "empty".into(),
                value: String::new(),
                enabled: true,
            },
            QueryParamData {
                key: "off".into(),
                value: "1".into(),
                enabled: false,
            },
        ];
        let url = append_query_params("ws://localhost/socket", &params);
        assert!(url.starts_with("ws://localhost/socket?"));
        assert!(url.contains("q=hello%20world") || url.contains("q=hello+world"));
        assert!(url.contains("empty"));
        assert!(!url.contains("off="));
    }

    #[test]
    fn merges_query_with_existing() {
        let params = vec![QueryParamData::new("b", "2")];
        let url = append_query_params("ws://localhost/s?a=1", &params);
        assert_eq!(url, "ws://localhost/s?a=1&b=2");
    }

    #[test]
    fn inserts_query_before_fragment_and_handles_trailing_separator() {
        let params = vec![QueryParamData::new("b", "2")];
        assert_eq!(
            append_query_params("ws://localhost/s?a=1#section", &params),
            "ws://localhost/s?a=1&b=2#section"
        );
        assert_eq!(
            append_query_params("ws://localhost/s?", &params),
            "ws://localhost/s?b=2"
        );
    }

    #[test]
    fn parses_subprotocols() {
        assert_eq!(
            parse_subprotocols("graphql-ws, chat"),
            vec!["graphql-ws".to_string(), "chat".to_string()]
        );
        assert!(parse_subprotocols("  ,  ").is_empty());
        assert_eq!(
            parse_subprotocols("chat, chat, graphql-ws"),
            vec!["chat", "graphql-ws"]
        );
    }

    #[test]
    fn connection_state_transitions() {
        let mut s = WebSocketSessionState::default();
        assert_eq!(s.connection_state, WebSocketConnectionState::Disconnected);
        let generation = s.begin_connect();
        assert_eq!(s.connection_state, WebSocketConnectionState::Connecting);
        s.on_connected(
            generation,
            HandshakeMetadata {
                duration_ms: 12,
                selected_subprotocol: Some("chat".into()),
                ..Default::default()
            },
        );
        assert_eq!(s.connection_state, WebSocketConnectionState::Connected);
        assert!(s.connection_state.can_send());
        s.on_closing(generation);
        assert_eq!(s.connection_state, WebSocketConnectionState::Closing);
        s.on_closed(
            generation,
            CloseMetadata {
                code: Some(1000),
                reason: "bye".into(),
                remote: true,
            },
        );
        assert_eq!(s.connection_state, WebSocketConnectionState::Disconnected);
        assert_eq!(s.close.as_ref().unwrap().code, Some(1000));
    }

    #[test]
    fn ignores_stale_generation_events() {
        let mut s = WebSocketSessionState::default();
        let generation1 = s.begin_connect();
        let generation2 = s.begin_connect();
        assert_ne!(generation1, generation2);
        s.on_connected(generation1, HandshakeMetadata::default());
        assert_eq!(s.connection_state, WebSocketConnectionState::Connecting);
        s.on_connected(generation2, HandshakeMetadata::default());
        assert_eq!(s.connection_state, WebSocketConnectionState::Connected);
        s.on_error(generation1, "old".into());
        s.on_sent(generation1, WebSocketPayload::Text("stale".into()));
        assert_eq!(s.connection_state, WebSocketConnectionState::Connected);
        assert!(s.last_error.is_none());
        assert_eq!(s.sent_messages, 0);
    }

    #[test]
    fn message_ordering_and_sequence() {
        let mut s = WebSocketSessionState::default();
        let generation = s.begin_connect();
        s.on_connected(generation, HandshakeMetadata::default());
        s.on_sent(generation, WebSocketPayload::Text("a".into()));
        s.on_message(generation, WebSocketPayload::Text("b".into()));
        // system connect message + 2 data messages
        assert!(s.messages.len() >= 3);
        let seqs: Vec<u64> = s.messages.iter().map(|m| m.sequence).collect();
        for window in seqs.windows(2) {
            assert!(window[0] < window[1]);
        }
        assert_eq!(s.sent_messages, 1);
        assert_eq!(s.received_messages, 1);
    }

    #[test]
    fn history_transcript_is_bounded_and_restores_counters() {
        let mut history = WebSocketHistoryResult::failed("closed".into());
        for sequence in 1..=(HISTORY_MAX_MESSAGES as u64 + 5) {
            let direction = if sequence % 2 == 0 {
                MessageDirection::Sent
            } else {
                MessageDirection::Received
            };
            assert!(history.append_message(&WebSocketMessageEntry::new(
                sequence,
                direction,
                WebSocketPayload::Text("hello".into()),
            )));
        }

        assert_eq!(history.messages.len(), HISTORY_MAX_MESSAGES);
        assert_eq!(history.messages.first().unwrap().sequence, 6);

        let mut restored = WebSocketSessionState::default();
        restored.restore_history(&history);
        assert_eq!(restored.messages.len(), HISTORY_MAX_MESSAGES);
        assert_eq!(
            restored.sent_messages + restored.received_messages,
            HISTORY_MAX_MESSAGES as u64
        );
        assert_eq!(restored.next_sequence, HISTORY_MAX_MESSAGES as u64 + 6);
        assert_eq!(
            restored.connection_state,
            WebSocketConnectionState::Disconnected
        );
    }

    #[test]
    fn history_transcript_skips_a_frame_larger_than_its_budget() {
        let mut history = WebSocketHistoryResult::failed("closed".into());
        let oversized = WebSocketMessageEntry::new(
            1,
            MessageDirection::Received,
            WebSocketPayload::Binary(Bytes::from(vec![0; HISTORY_MAX_TIMELINE_BYTES + 1])),
        );

        assert!(!history.append_message(&oversized));
        assert!(history.messages.is_empty());
    }

    #[test]
    fn timeline_evicts_by_count() {
        let mut s = WebSocketSessionState::new(SessionLimits {
            max_messages: 3,
            max_timeline_bytes: DEFAULT_MAX_TIMELINE_BYTES,
        });
        for i in 0..5 {
            s.on_sent(0, WebSocketPayload::Text(format!("msg{i}")));
        }
        assert_eq!(s.messages.len(), 3);
        assert_eq!(s.messages[0].payload.as_text().unwrap(), "msg2");
    }

    #[test]
    fn timeline_evicts_by_bytes() {
        let mut s = WebSocketSessionState::new(SessionLimits {
            max_messages: 1000,
            max_timeline_bytes: 20,
        });
        s.on_sent(0, WebSocketPayload::Text("abcdefghij".into())); // 10
        s.on_sent(0, WebSocketPayload::Text("klmnopqrst".into())); // 10
        s.on_sent(0, WebSocketPayload::Text("uvwxyz".into())); // 6 -> should evict
        assert!(s.timeline_bytes <= 20);
        assert!(s.messages.len() < 3 || s.timeline_bytes <= 20);
    }

    #[test]
    fn rejects_send_when_disconnected() {
        let s = WebSocketSessionState::default();
        assert!(!s.connection_state.can_send());
        assert!(s.connection_state.can_connect());
    }

    #[test]
    fn binary_preview_and_size() {
        let payload = WebSocketPayload::Binary(Bytes::from(vec![0u8, 1, 2, 255]));
        assert_eq!(payload.size_bytes(), 4);
        assert!(payload.preview().contains("4 B"));
        assert!(payload.preview().contains("00"));
    }

    #[test]
    fn json_format_and_compact() {
        let pretty = format_json(r#"{"a":1}"#).unwrap();
        assert!(pretty.contains('\n'));
        let compact = compact_json(&pretty).unwrap();
        assert_eq!(compact, r#"{"a":1}"#);
        assert!(format_json("not json").is_err());
    }

    #[test]
    fn saved_request_roundtrip() {
        let ws = WebSocketRequestData {
            id: Uuid::new_v4(),
            name: "Chat".into(),
            url: "ws://localhost:9001".into(),
            params: vec![QueryParamData::new("room", "1")],
            headers: vec![Header::new("X-Test", "1")],
            auth: AuthConfigData {
                auth_type: AuthTypeData::Bearer,
                token: "{{token}}".into(),
                ..Default::default()
            },
            subprotocols: vec!["chat".into()],
        };
        let saved = SavedRequestData::WebSocket(ws.clone());
        let encoded = serde_json::to_string(&saved).unwrap();
        let decoded: SavedRequestData = serde_json::from_str(&encoded).unwrap();
        let ws2 = decoded.as_websocket().unwrap();
        assert_eq!(ws2.url, ws.url);
        assert_eq!(ws2.auth.token, "{{token}}");
        assert_eq!(ws2.subprotocols, vec!["chat"]);
    }

    #[test]
    fn http_saved_request_roundtrip() {
        let http = RequestData::default();
        let saved = SavedRequestData::Http(http.clone());
        let encoded = serde_json::to_string(&saved).unwrap();
        assert!(encoded.contains("http"));
        let decoded: SavedRequestData = serde_json::from_str(&encoded).unwrap();
        assert!(!decoded.is_websocket());
        assert_eq!(decoded.as_http().unwrap().method, http.method);
    }
}
