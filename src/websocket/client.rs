//! Standalone WebSocket transport client

use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Message, WebSocketConfig};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

use crate::entities::{
    CloseMetadata, HandshakeMetadata, WebSocketPayload, append_query_params, validate_ws_url,
};
use crate::utils::shared_tokio_runtime;

use super::types::{
    CLOSE_TIMEOUT_MS, COMMAND_CHANNEL_CAPACITY, EVENT_CHANNEL_CAPACITY, WebSocketCommand,
    WebSocketConnectConfig, WebSocketError, WebSocketErrorKind, WebSocketEvent, apply_auth,
};

type WsStream = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// Handle for an active WebSocket session. Dropping disconnects.
pub struct WebSocketSession {
    command_tx: Option<mpsc::Sender<WebSocketCommand>>,
    task: Option<JoinHandle<()>>,
    pub generation: u64,
}

impl WebSocketSession {
    pub fn send(&self, command: WebSocketCommand) -> Result<(), WebSocketError> {
        let Some(tx) = self.command_tx.as_ref() else {
            return Err(WebSocketError::connection("Session is closed"));
        };
        tx.try_send(command).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => {
                WebSocketError::new(WebSocketErrorKind::Other, "Send buffer full; try again")
            }
            mpsc::error::TrySendError::Closed(_) => WebSocketError::connection("Session is closed"),
        })
    }

    pub fn send_text(&self, text: impl Into<String>) -> Result<(), WebSocketError> {
        self.send(WebSocketCommand::SendText(text.into()))
    }

    pub fn send_binary(&self, data: Bytes) -> Result<(), WebSocketError> {
        self.send(WebSocketCommand::SendBinary(data))
    }

    pub fn ping(&self, data: Bytes) -> Result<(), WebSocketError> {
        self.send(WebSocketCommand::Ping(data))
    }

    pub fn disconnect(&self) -> Result<(), WebSocketError> {
        self.send(WebSocketCommand::Disconnect)
    }

    /// Abort the background task immediately (e.g. tab closed).
    pub fn abort(&mut self) {
        self.command_tx.take();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Drop for WebSocketSession {
    fn drop(&mut self) {
        self.abort();
    }
}

/// WebSocket client entry point.
pub struct WebSocketClient;

impl WebSocketClient {
    /// Connect asynchronously and return a session handle plus event receiver.
    pub fn connect(
        config: WebSocketConnectConfig,
    ) -> (WebSocketSession, mpsc::Receiver<WebSocketEvent>) {
        let (command_tx, command_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
        let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
        let generation = config.generation;

        let runtime = shared_tokio_runtime();
        let task = runtime.spawn(async move {
            run_session(config, command_rx, event_tx).await;
        });

        (
            WebSocketSession {
                command_tx: Some(command_tx),
                task: Some(task),
                generation,
            },
            event_rx,
        )
    }
}

async fn run_session(
    config: WebSocketConnectConfig,
    mut command_rx: mpsc::Receiver<WebSocketCommand>,
    event_tx: mpsc::Sender<WebSocketEvent>,
) {
    let started = Instant::now();

    let prepared = match prepare_request(&config) {
        Ok(r) => r,
        Err(err) => {
            let _ = event_tx.send(WebSocketEvent::Error(err)).await;
            return;
        }
    };

    // Race connect against Disconnect/cancel from the UI.
    let connect_result = tokio::select! {
        biased;
        cmd = command_rx.recv() => {
            let _ = cmd;
            let _ = event_tx
                .send(WebSocketEvent::Error(WebSocketError::cancelled()))
                .await;
            return;
        }
        result = tokio::time::timeout(
            Duration::from_millis(config.connect_timeout_ms),
            connect_async_with_config(prepared.request, Some(prepared.ws_config), false),
        ) => {
            result
        }
    };

    let (mut ws, response) = match connect_result {
        Ok(Ok(pair)) => pair,
        Err(_) => {
            let _ = event_tx
                .send(WebSocketEvent::Error(WebSocketError::connection(
                    "Connection timed out",
                )))
                .await;
            return;
        }
        Ok(Err(err)) => {
            let message = sanitize_error(&err.to_string());
            let kind = if message.contains("Connection refused")
                || message.contains("connection refused")
            {
                WebSocketErrorKind::Connection
            } else if message.contains("404")
                || message.contains("401")
                || message.contains("403")
                || message.contains("HTTP error")
            {
                WebSocketErrorKind::Handshake
            } else {
                WebSocketErrorKind::Connection
            };
            let _ = event_tx
                .send(WebSocketEvent::Error(WebSocketError::new(kind, message)))
                .await;
            return;
        }
    };

    let duration_ms = started.elapsed().as_millis() as u64;
    let selected_subprotocol = response
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let response_headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            let key = k.as_str().to_string();
            // Never surface authorization echo headers with secrets in UI logs.
            if key.eq_ignore_ascii_case("authorization") {
                return None;
            }
            v.to_str().ok().map(|val| (key, val.to_string()))
        })
        .collect();

    let meta = HandshakeMetadata {
        duration_ms,
        response_headers,
        selected_subprotocol,
        status_code: Some(response.status().as_u16()),
    };

    if event_tx
        .send(WebSocketEvent::Connected(meta))
        .await
        .is_err()
    {
        return;
    }

    loop {
        tokio::select! {
            cmd = command_rx.recv() => {
                match cmd {
                    None | Some(WebSocketCommand::Disconnect) => {
                        let _ = graceful_close(&mut ws).await;
                        let _ = event_tx.send(WebSocketEvent::Closed(CloseMetadata {
                            code: Some(1000),
                            reason: "Client disconnected".into(),
                            remote: false,
                        })).await;
                        return;
                    }
                    Some(WebSocketCommand::SendText(text)) => {
                        let payload = WebSocketPayload::Text(text);
                        let message = match &payload {
                            WebSocketPayload::Text(text) => Message::Text(text.clone().into()),
                            _ => unreachable!(),
                        };
                        if let Err(err) = ws.send(message).await {
                            let _ = event_tx.send(WebSocketEvent::Error(
                                WebSocketError::connection(sanitize_error(&err.to_string()))
                            )).await;
                            return;
                        }
                        if event_tx.send(WebSocketEvent::Sent(payload)).await.is_err() {
                            return;
                        }
                    }
                    Some(WebSocketCommand::SendBinary(data)) => {
                        if let Err(err) = ws.send(Message::Binary(data.clone())).await {
                            let _ = event_tx.send(WebSocketEvent::Error(
                                WebSocketError::connection(sanitize_error(&err.to_string()))
                            )).await;
                            return;
                        }
                        if event_tx
                            .send(WebSocketEvent::Sent(WebSocketPayload::Binary(data)))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    Some(WebSocketCommand::Ping(data)) => {
                        if let Err(err) = ws.send(Message::Ping(data)).await {
                            let _ = event_tx.send(WebSocketEvent::Error(
                                WebSocketError::connection(sanitize_error(&err.to_string()))
                            )).await;
                            return;
                        }
                    }
                }
            }
            msg = ws.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        let payload = WebSocketPayload::Text(text.to_string());
                        if event_tx.send(WebSocketEvent::Message(payload)).await.is_err() {
                            return;
                        }
                    }
                    Some(Ok(Message::Binary(data))) => {
                        let payload = WebSocketPayload::Binary(data);
                        if event_tx.send(WebSocketEvent::Message(payload)).await.is_err() {
                            return;
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        // Tungstenite auto-replies with pong; surface for the timeline.
                        let payload = WebSocketPayload::Ping(data.clone());
                        if event_tx.send(WebSocketEvent::Message(payload)).await.is_err() {
                            return;
                        }
                    }
                    Some(Ok(Message::Pong(data))) => {
                        if event_tx.send(WebSocketEvent::Pong(data)).await.is_err() {
                            return;
                        }
                    }
                    Some(Ok(Message::Close(frame))) => {
                        let meta = close_meta_from_frame(frame, true);
                        let _ = event_tx.send(WebSocketEvent::Closed(meta)).await;
                        return;
                    }
                    Some(Ok(Message::Frame(_))) => {
                        // Raw frames are not expected with the default config.
                    }
                    Some(Err(err)) => {
                        let message = sanitize_error(&err.to_string());
                        let _ = event_tx.send(WebSocketEvent::Error(
                            WebSocketError::connection(message)
                        )).await;
                        return;
                    }
                    None => {
                        let _ = event_tx.send(WebSocketEvent::Closed(CloseMetadata {
                            code: None,
                            reason: "Connection closed".into(),
                            remote: true,
                        })).await;
                        return;
                    }
                }
            }
        }
    }
}

#[derive(Debug)]
struct PreparedRequest {
    request: tokio_tungstenite::tungstenite::http::Request<()>,
    ws_config: WebSocketConfig,
}

fn prepare_request(config: &WebSocketConnectConfig) -> Result<PreparedRequest, WebSocketError> {
    validate_ws_url(&config.url).map_err(WebSocketError::invalid_url)?;

    let mut headers = config
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.is_empty())
        .cloned()
        .collect::<Vec<_>>();
    let mut params = config.params.clone();
    apply_auth(&config.auth, &mut headers, &mut params);

    let url = append_query_params(config.url.trim(), &params);

    let mut request = url
        .into_client_request()
        .map_err(|e| WebSocketError::invalid_url(e.to_string()))?;

    for header in &headers {
        let name = HeaderName::from_bytes(header.key.as_bytes()).map_err(|_| {
            WebSocketError::new(
                WebSocketErrorKind::Protocol,
                format!("Invalid header name: {}", header.key),
            )
        })?;
        // Skip hop-by-hop / reserved headers the library sets.
        let lower = header.key.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host"
                | "upgrade"
                | "connection"
                | "sec-websocket-key"
                | "sec-websocket-version"
                | "sec-websocket-extensions"
                | "sec-websocket-protocol"
        ) {
            continue;
        }
        let value = HeaderValue::from_str(&header.value).map_err(|_| {
            WebSocketError::new(
                WebSocketErrorKind::Protocol,
                format!("Header {} contains an invalid value", header.key),
            )
        })?;
        request.headers_mut().append(name, value);
    }

    if !config.subprotocols.is_empty() {
        if let Some(invalid) = config
            .subprotocols
            .iter()
            .find(|protocol| !is_http_token(protocol))
        {
            return Err(WebSocketError::new(
                WebSocketErrorKind::Protocol,
                format!("Invalid WebSocket subprotocol: {invalid}"),
            ));
        }
        let protocols = config.subprotocols.join(", ");
        let value = HeaderValue::from_str(&protocols).map_err(|_| {
            WebSocketError::new(
                WebSocketErrorKind::Protocol,
                "WebSocket subprotocol list is invalid",
            )
        })?;
        request
            .headers_mut()
            .insert("sec-websocket-protocol", value);
    }

    let mut ws_config = WebSocketConfig::default();
    ws_config.max_message_size = Some(config.max_frame_bytes);
    ws_config.max_frame_size = Some(config.max_frame_bytes);

    Ok(PreparedRequest { request, ws_config })
}

fn is_http_token(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

async fn graceful_close(ws: &mut WsStream) {
    let frame = CloseFrame {
        code: CloseCode::Normal,
        reason: "Client disconnect".into(),
    };
    let _ = tokio::time::timeout(Duration::from_millis(CLOSE_TIMEOUT_MS), async {
        let _ = ws.send(Message::Close(Some(frame))).await;
        // Drain until close or timeout.
        while let Some(msg) = ws.next().await {
            if matches!(msg, Ok(Message::Close(_)) | Err(_)) {
                break;
            }
        }
    })
    .await;
}

fn close_meta_from_frame(frame: Option<CloseFrame>, remote: bool) -> CloseMetadata {
    match frame {
        Some(f) => CloseMetadata {
            code: Some(u16::from(f.code)),
            reason: f.reason.to_string(),
            remote,
        },
        None => CloseMetadata {
            code: None,
            reason: String::new(),
            remote,
        },
    }
}

/// Strip potentially sensitive query/header fragments from error strings.
fn sanitize_error(message: &str) -> String {
    // Avoid echoing full URLs that may contain tokens in query strings.
    let mut out = message.to_string();
    if let Some(idx) = out.find("Authorization") {
        out.replace_range(idx.., "Authorization: [redacted]");
    }
    for scheme in ["wss://", "ws://"] {
        let mut search_from = 0;
        while let Some(relative_start) = out[search_from..].find(scheme) {
            let start = search_from + relative_start;
            let Some(relative_query) = out[start..].find('?') else {
                break;
            };
            let query_start = start + relative_query;
            let query_end = out[query_start..]
                .find(|character: char| {
                    character.is_whitespace() || matches!(character, ')' | ']' | ',')
                })
                .map_or(out.len(), |offset| query_start + offset);
            out.replace_range(query_start..query_end, "?[redacted]");
            search_from = query_start + "?[redacted]".len();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::{AuthConfigData, AuthTypeData, Header, QueryParamData};
    use crate::websocket::types::apply_auth;
    use futures_util::{SinkExt, StreamExt};
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tokio::sync::{Mutex, oneshot};
    use tokio_tungstenite::accept_hdr_async;
    use tokio_tungstenite::tungstenite::handshake::server::{
        Request as HsRequest, Response as HsResponse,
    };

    async fn start_echo_server() -> (
        String,
        oneshot::Sender<()>,
        Arc<Mutex<Vec<(String, String)>>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let captured_headers = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let headers_for_task = captured_headers.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accept = listener.accept() => {
                        let Ok((stream, _)) = accept else { break };
                        let headers_for_conn = headers_for_task.clone();
                        tokio::spawn(async move {
                            let callback = |req: &HsRequest,
                                            mut response: HsResponse|
                             -> Result<
                                HsResponse,
                                tokio_tungstenite::tungstenite::handshake::server::ErrorResponse,
                            > {
                                if let Ok(mut guard) = headers_for_conn.try_lock() {
                                    for (k, v) in req.headers().iter() {
                                        if let Ok(val) = v.to_str() {
                                            guard.push((k.as_str().to_string(), val.to_string()));
                                        }
                                    }
                                }
                                if let Some(proto) = req.headers().get("sec-websocket-protocol")
                                    && let Ok(s) = proto.to_str()
                                {
                                    let first = s.split(',').next().unwrap_or(s).trim();
                                    if let Ok(v) = HeaderValue::from_str(first) {
                                        response
                                            .headers_mut()
                                            .insert("sec-websocket-protocol", v);
                                    }
                                }
                                Ok(response)
                            };
                            let Ok(mut ws) = accept_hdr_async(stream, callback).await else {
                                return;
                            };
                            while let Some(Ok(msg)) = ws.next().await {
                                match msg {
                                    Message::Text(t) => {
                                        if t == "__close__" {
                                            let _ = ws.close(None).await;
                                            break;
                                        }
                                        if t == "__ping__" {
                                            let _ = ws.send(Message::Ping(Bytes::from_static(b"x"))).await;
                                            continue;
                                        }
                                        if t.starts_with("__server_bin__") {
                                            let _ = ws.send(Message::Binary(Bytes::from_static(&[1,2,3,4]))).await;
                                            continue;
                                        }
                                        if t.starts_with("__server_text__") {
                                            let _ = ws.send(Message::Text("from-server".into())).await;
                                            continue;
                                        }
                                        let _ = ws.send(Message::Text(t)).await;
                                    }
                                    Message::Binary(b) => {
                                        let _ = ws.send(Message::Binary(b)).await;
                                    }
                                    Message::Ping(p) => {
                                        let _ = ws.send(Message::Pong(p)).await;
                                    }
                                    Message::Close(_) => break,
                                    _ => {}
                                }
                            }
                        });
                    }
                }
            }
        });

        (format!("ws://{addr}"), shutdown_tx, captured_headers)
    }

    async fn wait_event(
        rx: &mut mpsc::Receiver<WebSocketEvent>,
        timeout_ms: u64,
    ) -> Option<WebSocketEvent> {
        tokio::time::timeout(Duration::from_millis(timeout_ms), rx.recv())
            .await
            .ok()
            .flatten()
    }

    #[tokio::test]
    async fn connects_and_roundtrips_text() {
        let (url, shutdown, _) = start_echo_server().await;
        let (session, mut events) = WebSocketClient::connect(WebSocketConnectConfig {
            url,
            generation: 1,
            ..Default::default()
        });

        let connected = wait_event(&mut events, 2000).await;
        assert!(matches!(connected, Some(WebSocketEvent::Connected(_))));

        session.send_text("hello").unwrap();
        assert!(matches!(
            wait_event(&mut events, 2000).await,
            Some(WebSocketEvent::Sent(WebSocketPayload::Text(text))) if text == "hello"
        ));
        let msg = wait_event(&mut events, 2000).await;
        match msg {
            Some(WebSocketEvent::Message(WebSocketPayload::Text(t))) => {
                assert_eq!(t, "hello");
            }
            other => panic!("unexpected: {other:?}"),
        }

        let _ = session.disconnect();
        let closed = wait_event(&mut events, 2000).await;
        assert!(matches!(closed, Some(WebSocketEvent::Closed(_))));
        let _ = shutdown.send(());
    }

    #[tokio::test]
    async fn roundtrips_binary_without_utf8_loss() {
        let (url, shutdown, _) = start_echo_server().await;
        let (session, mut events) = WebSocketClient::connect(WebSocketConnectConfig {
            url,
            generation: 1,
            ..Default::default()
        });
        assert!(matches!(
            wait_event(&mut events, 2000).await,
            Some(WebSocketEvent::Connected(_))
        ));

        let payload = Bytes::from(vec![0u8, 159, 255, 1, 2]);
        session.send_binary(payload.clone()).unwrap();
        assert!(matches!(
            wait_event(&mut events, 2000).await,
            Some(WebSocketEvent::Sent(WebSocketPayload::Binary(bytes))) if bytes == payload
        ));
        match wait_event(&mut events, 2000).await {
            Some(WebSocketEvent::Message(WebSocketPayload::Binary(b))) => {
                assert_eq!(b.as_ref(), payload.as_ref());
            }
            other => panic!("unexpected: {other:?}"),
        }
        let _ = session.disconnect();
        let _ = wait_event(&mut events, 2000).await;
        let _ = shutdown.send(());
    }

    #[tokio::test]
    async fn sends_headers_and_query_params() {
        let (url, shutdown, captured) = start_echo_server().await;
        let (session, mut events) = WebSocketClient::connect(WebSocketConnectConfig {
            url: format!("{url}/path"),
            headers: vec![
                Header::new("X-Custom", "abc"),
                Header {
                    key: "X-Off".into(),
                    value: "no".into(),
                    enabled: false,
                },
            ],
            params: vec![QueryParamData::new("room", "42")],
            generation: 1,
            ..Default::default()
        });
        assert!(matches!(
            wait_event(&mut events, 2000).await,
            Some(WebSocketEvent::Connected(_))
        ));

        // Give accept callback a tick.
        tokio::task::yield_now().await;
        let headers = captured.lock().await.clone();
        assert!(
            headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("x-custom") && v == "abc"),
            "headers: {headers:?}"
        );
        assert!(!headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("x-off")));

        let _ = session.disconnect();
        let _ = wait_event(&mut events, 2000).await;
        let _ = shutdown.send(());
    }

    #[tokio::test]
    async fn applies_bearer_auth() {
        let (url, shutdown, captured) = start_echo_server().await;
        let (session, mut events) = WebSocketClient::connect(WebSocketConnectConfig {
            url,
            auth: AuthConfigData {
                auth_type: AuthTypeData::Bearer,
                token: "secret-token".into(),
                ..Default::default()
            },
            generation: 1,
            ..Default::default()
        });
        assert!(matches!(
            wait_event(&mut events, 2000).await,
            Some(WebSocketEvent::Connected(_))
        ));
        tokio::task::yield_now().await;
        let headers = captured.lock().await.clone();
        assert!(headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("authorization") && v == "Bearer secret-token"
        }));
        let _ = session.disconnect();
        let _ = wait_event(&mut events, 2000).await;
        let _ = shutdown.send(());
    }

    #[tokio::test]
    async fn negotiates_subprotocol() {
        let (url, shutdown, _) = start_echo_server().await;
        let (session, mut events) = WebSocketClient::connect(WebSocketConnectConfig {
            url,
            subprotocols: vec!["graphql-ws".into(), "chat".into()],
            generation: 1,
            ..Default::default()
        });
        match wait_event(&mut events, 2000).await {
            Some(WebSocketEvent::Connected(meta)) => {
                assert_eq!(meta.selected_subprotocol.as_deref(), Some("graphql-ws"));
            }
            other => panic!("unexpected: {other:?}"),
        }
        let _ = session.disconnect();
        let _ = wait_event(&mut events, 2000).await;
        let _ = shutdown.send(());
    }

    #[tokio::test]
    async fn receives_server_initiated_messages() {
        let (url, shutdown, _) = start_echo_server().await;
        let (session, mut events) = WebSocketClient::connect(WebSocketConnectConfig {
            url,
            generation: 1,
            ..Default::default()
        });
        assert!(matches!(
            wait_event(&mut events, 2000).await,
            Some(WebSocketEvent::Connected(_))
        ));
        session.send_text("__server_text__").unwrap();
        // Echo of command then server text — drain until from-server.
        let mut found = false;
        for _ in 0..5 {
            match wait_event(&mut events, 2000).await {
                Some(WebSocketEvent::Message(WebSocketPayload::Text(t))) if t == "from-server" => {
                    found = true;
                    break;
                }
                Some(WebSocketEvent::Sent(_)) | Some(WebSocketEvent::Message(_)) => continue,
                other => panic!("unexpected: {other:?}"),
            }
        }
        assert!(found);
        let _ = session.disconnect();
        let _ = wait_event(&mut events, 2000).await;
        let _ = shutdown.send(());
    }

    #[tokio::test]
    async fn handles_ping_pong() {
        let (url, shutdown, _) = start_echo_server().await;
        let (session, mut events) = WebSocketClient::connect(WebSocketConnectConfig {
            url,
            generation: 1,
            ..Default::default()
        });
        assert!(matches!(
            wait_event(&mut events, 2000).await,
            Some(WebSocketEvent::Connected(_))
        ));
        session.ping(Bytes::from_static(b"hi")).unwrap();
        let mut got_pong = false;
        for _ in 0..5 {
            match wait_event(&mut events, 2000).await {
                Some(WebSocketEvent::Pong(data)) => {
                    assert_eq!(data.as_ref(), b"hi");
                    got_pong = true;
                    break;
                }
                Some(_) => continue,
                None => break,
            }
        }
        assert!(got_pong);
        let _ = session.disconnect();
        let _ = wait_event(&mut events, 2000).await;
        let _ = shutdown.send(());
    }

    #[tokio::test]
    async fn reports_connection_refusal() {
        // Unbound port — connection refused.
        let (session, mut events) = WebSocketClient::connect(WebSocketConnectConfig {
            url: "ws://127.0.0.1:1".into(),
            generation: 1,
            ..Default::default()
        });
        match wait_event(&mut events, 3000).await {
            Some(WebSocketEvent::Error(err)) => {
                assert!(
                    matches!(
                        err.kind,
                        WebSocketErrorKind::Connection | WebSocketErrorKind::Handshake
                    ),
                    "{err:?}"
                );
            }
            other => panic!("expected error, got {other:?}"),
        }
        drop(session);
    }

    #[tokio::test]
    async fn rejects_invalid_scheme() {
        let (_session, mut events) = WebSocketClient::connect(WebSocketConnectConfig {
            url: "http://example.com".into(),
            generation: 1,
            ..Default::default()
        });
        match wait_event(&mut events, 1000).await {
            Some(WebSocketEvent::Error(err)) => {
                assert_eq!(err.kind, WebSocketErrorKind::InvalidUrl);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[tokio::test]
    async fn cancel_while_connecting() {
        // Black-hole style: connect to a non-routable address may hang; use
        // a local listener that never accepts upgrades... simpler: open TCP
        // listener and never upgrade — cancel during connect.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        // Keep listener alive without accepting.
        let (session, mut events) = WebSocketClient::connect(WebSocketConnectConfig {
            url: format!("ws://{addr}"),
            generation: 1,
            ..Default::default()
        });
        // Immediately disconnect/cancel.
        let _ = session.disconnect();
        match wait_event(&mut events, 3000).await {
            Some(WebSocketEvent::Error(err)) => {
                assert_eq!(err.kind, WebSocketErrorKind::Cancelled);
            }
            Some(WebSocketEvent::Connected(_)) => {
                // Race: connected first, then we disconnect.
                let _ = session.disconnect();
            }
            other => panic!("unexpected: {other:?}"),
        }
        drop(listener);
    }

    #[tokio::test]
    async fn drop_session_stops_task() {
        let (url, shutdown, _) = start_echo_server().await;
        let (session, mut events) = WebSocketClient::connect(WebSocketConnectConfig {
            url,
            generation: 1,
            ..Default::default()
        });
        assert!(matches!(
            wait_event(&mut events, 2000).await,
            Some(WebSocketEvent::Connected(_))
        ));
        drop(session);
        // Event channel should eventually close / no panics.
        let _ = wait_event(&mut events, 500).await;
        let _ = shutdown.send(());
    }

    #[test]
    fn apply_auth_basic_and_api_key_query() {
        let mut headers = Vec::new();
        let mut params = Vec::new();
        apply_auth(
            &AuthConfigData {
                auth_type: AuthTypeData::Basic,
                username: "u".into(),
                password: "p".into(),
                ..Default::default()
            },
            &mut headers,
            &mut params,
        );
        assert!(
            headers
                .iter()
                .any(|h| h.key == "Authorization" && h.value.starts_with("Basic "))
        );

        headers.clear();
        params.clear();
        apply_auth(
            &AuthConfigData {
                auth_type: AuthTypeData::ApiKey,
                api_key_name: "key".into(),
                api_key_value: "val".into(),
                api_key_in_header: false,
                ..Default::default()
            },
            &mut headers,
            &mut params,
        );
        assert!(params.iter().any(|p| p.key == "key" && p.value == "val"));
        assert!(headers.is_empty());
    }

    #[test]
    fn rejects_invalid_headers_and_subprotocols_before_connecting() {
        let bad_header = prepare_request(&WebSocketConnectConfig {
            url: "ws://localhost/socket".into(),
            headers: vec![Header::new("bad header", "value")],
            ..Default::default()
        })
        .expect_err("invalid header must fail");
        assert_eq!(bad_header.kind, WebSocketErrorKind::Protocol);

        let bad_subprotocol = prepare_request(&WebSocketConnectConfig {
            url: "ws://localhost/socket".into(),
            subprotocols: vec!["chat protocol".into()],
            ..Default::default()
        })
        .expect_err("invalid subprotocol must fail");
        assert_eq!(bad_subprotocol.kind, WebSocketErrorKind::Protocol);
    }

    #[test]
    fn redacts_query_values_from_transport_errors() {
        let sanitized = sanitize_error(
            "failed to connect to wss://example.com/socket?token=secret&room=private (closed)",
        );
        assert!(!sanitized.contains("secret"));
        assert!(!sanitized.contains("private"));
        assert!(sanitized.contains("?[redacted]"));
    }
}
