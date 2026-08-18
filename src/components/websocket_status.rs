//! Lightweight connection summary for the WebSocket timeline toolbar.

use gpui::prelude::*;
use gpui::{App, Hsla, IntoElement, Styled, Window, div, hsla, px};
use gpui_component::ActiveTheme;

use crate::entities::{WebSocketConnectionState, WebSocketSessionState, format_byte_size};
use crate::motion::{self, AnimationExt};

#[derive(IntoElement)]
pub struct WebSocketStatusBar {
    state: WebSocketConnectionState,
    handshake_summary: Option<String>,
    subprotocol: Option<String>,
    sent_messages: u64,
    received_messages: u64,
    sent_bytes: u64,
    received_bytes: u64,
}

impl WebSocketStatusBar {
    pub fn new(session: &WebSocketSessionState) -> Self {
        Self {
            state: session.connection_state,
            handshake_summary: session.handshake.as_ref().map(|meta| {
                let status = meta
                    .status_code
                    .map_or_else(|| "HTTP".to_string(), |status| format!("HTTP {status}"));
                format!(
                    "{status} · {} ms · {} headers",
                    meta.duration_ms,
                    meta.response_headers.len()
                )
            }),
            subprotocol: session
                .handshake
                .as_ref()
                .and_then(|meta| meta.selected_subprotocol.clone()),
            sent_messages: session.sent_messages,
            received_messages: session.received_messages,
            sent_bytes: session.sent_bytes,
            received_bytes: session.received_bytes,
        }
    }
}

fn state_color(state: WebSocketConnectionState) -> Hsla {
    match state {
        WebSocketConnectionState::Disconnected => hsla(0.0, 0.0, 0.55, 1.0),
        WebSocketConnectionState::Connecting | WebSocketConnectionState::Closing => {
            hsla(40.0 / 360.0, 0.90, 0.55, 1.0)
        }
        WebSocketConnectionState::Connected => hsla(168.0 / 360.0, 0.67, 0.47, 1.0),
    }
}

impl RenderOnce for WebSocketStatusBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let color = state_color(self.state);
        let state_key: usize = match self.state {
            WebSocketConnectionState::Disconnected => 0,
            WebSocketConnectionState::Connecting => 1,
            WebSocketConnectionState::Connected => 2,
            WebSocketConnectionState::Closing => 3,
        };

        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .w(px(7.0))
                    .h(px(7.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(color),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(color)
                    .child(self.state.as_str()),
            )
            .when_some(self.handshake_summary, |el, summary| {
                el.child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(9.0))
                        .text_color(theme.muted_foreground)
                        .child(summary),
                )
            })
            .when_some(self.subprotocol, |el, protocol| {
                el.child(
                    div()
                        .max_w(px(160.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(3.0))
                        .bg(theme.muted)
                        .text_size(px(9.0))
                        .text_color(theme.muted_foreground)
                        .child(protocol),
                )
            })
            .child(div().w(px(1.0)).h(px(12.0)).bg(theme.border))
            .child(
                div()
                    .text_size(px(9.0))
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "↑ {} / {}",
                        self.sent_messages,
                        format_byte_size(self.sent_bytes as usize)
                    )),
            )
            .child(
                div()
                    .text_size(px(9.0))
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "↓ {} / {}",
                        self.received_messages,
                        format_byte_size(self.received_bytes as usize)
                    )),
            )
            .with_animation(
                ("websocket-status-change", state_key),
                motion::STATUS_CHANGE.animation(),
                |element, t| element.opacity(0.72 + 0.28 * t).top(px(1.0 * (1.0 - t))),
            )
    }
}
