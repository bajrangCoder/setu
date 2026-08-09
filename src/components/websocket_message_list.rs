//! Virtualized, compact message timeline for WebSocket frames.

use bytes::Bytes;
use gpui::prelude::*;
use gpui::{
    App, ClipboardItem, Hsla, IntoElement, PathPromptOptions, SharedString, Styled,
    UniformListScrollHandle, Window, div, hsla, px, uniform_list,
};
use gpui_component::ActiveTheme;
use gpui_component::Icon;
use gpui_component::Sizable;
use gpui_component::WindowExt;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::notification::NotificationType;
use std::collections::VecDeque;
use std::sync::Arc;

use crate::entities::{
    MessageDirection, WebSocketMessageEntry, WebSocketPayload, format_byte_size,
};
use crate::icons::IconName;
use crate::utils::shared_tokio_runtime;

const MESSAGE_ROW_HEIGHT: f32 = 54.0;

#[derive(IntoElement)]
pub struct WebSocketMessageList {
    messages: VecDeque<Arc<WebSocketMessageEntry>>,
    scroll_handle: UniformListScrollHandle,
}

impl WebSocketMessageList {
    pub fn new(
        messages: VecDeque<Arc<WebSocketMessageEntry>>,
        scroll_handle: UniformListScrollHandle,
    ) -> Self {
        Self {
            messages,
            scroll_handle,
        }
    }
}

fn direction_color(direction: MessageDirection) -> Hsla {
    match direction {
        MessageDirection::Sent => hsla(210.0 / 360.0, 0.75, 0.58, 1.0),
        MessageDirection::Received => hsla(168.0 / 360.0, 0.67, 0.47, 1.0),
        MessageDirection::System => hsla(40.0 / 360.0, 0.70, 0.55, 1.0),
    }
}

fn direction_glyph(direction: MessageDirection) -> &'static str {
    match direction {
        MessageDirection::Sent => "↑",
        MessageDirection::Received => "↓",
        MessageDirection::System => "•",
    }
}

impl RenderOnce for WebSocketMessageList {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let messages = self.messages;
        let message_count = messages.len();

        div()
            .id("ws-message-list")
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.background)
            .when(message_count == 0, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .text_color(theme.muted_foreground)
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child("No messages yet"),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .opacity(0.65)
                                .child("Connect, then send a text, JSON, or binary frame"),
                        ),
                )
            })
            .when(message_count > 0, |el| {
                let list_theme = theme.clone();
                el.child(
                    uniform_list(
                        "ws-message-rows",
                        message_count,
                        move |range, _window, _cx| {
                            range
                                .map(|index| {
                                    render_message_row(messages[index].clone(), list_theme.clone())
                                })
                                .collect::<Vec<_>>()
                        },
                    )
                    .w_full()
                    .flex_1()
                    .track_scroll(&self.scroll_handle),
                )
            })
    }
}

fn render_message_row(
    entry: Arc<WebSocketMessageEntry>,
    theme: gpui_component::theme::Theme,
) -> impl IntoElement {
    let dir_color = direction_color(entry.direction);
    let preview = entry.payload.preview();
    let kind = entry.payload.kind_label();
    let time = entry.format_time();
    let size = format_byte_size(entry.size_bytes);
    let is_system = entry.direction == MessageDirection::System;
    let copy_text = entry.payload.as_text().map(ToString::to_string);
    let binary_bytes = match &entry.payload {
        WebSocketPayload::Binary(bytes) => Some(bytes.clone()),
        _ => None,
    };
    let seq = entry.sequence;

    div()
        .id(SharedString::from(format!("ws-msg-{seq}")))
        .flex()
        .w_full()
        .items_center()
        .gap(px(10.0))
        .h(px(MESSAGE_ROW_HEIGHT))
        .px(px(12.0))
        .border_b_1()
        .border_color(theme.border.opacity(0.38))
        .when(is_system, |el| el.bg(theme.muted.opacity(0.18)))
        .hover(|style| style.bg(theme.muted.opacity(0.28)))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(24.0))
                .h(px(24.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(dir_color.opacity(0.14))
                .text_color(dir_color)
                .text_size(px(14.0))
                .font_weight(gpui::FontWeight::BOLD)
                .child(direction_glyph(entry.direction)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(3.0))
                .child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(11.0))
                        .text_color(if is_system {
                            theme.muted_foreground
                        } else {
                            theme.foreground
                        })
                        .child(preview),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(9.0))
                        .text_color(theme.muted_foreground)
                        .child(entry.direction.as_str())
                        .child("·")
                        .child(kind)
                        .child("·")
                        .child(time),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .flex_shrink_0()
                .child(
                    div()
                        .pr(px(4.0))
                        .text_size(px(9.0))
                        .text_color(theme.muted_foreground)
                        .child(size),
                )
                .when_some(copy_text, |el, text| {
                    el.child(
                        Button::new(SharedString::from(format!("ws-copy-{seq}")))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Copy).size(px(12.0)))
                            .tooltip("Copy message")
                            .on_click(move |_, _window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            }),
                    )
                })
                .when_some(binary_bytes, |el, bytes| {
                    el.child(
                        Button::new(SharedString::from(format!("ws-save-{seq}")))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::FileDown).size(px(12.0)))
                            .tooltip("Save binary message")
                            .on_click(move |_, window, cx| {
                                save_binary(bytes.clone(), window, cx);
                            }),
                    )
                }),
        )
}

fn save_binary(bytes: Bytes, window: &mut Window, cx: &mut App) {
    let options = PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Select folder to save binary payload".into()),
    };
    let paths_receiver = cx.prompt_for_paths(options);

    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = paths_receiver.await else {
                return;
            };
            let Some(dir_path) = paths.first() else {
                return;
            };
            let file_path = dir_path.join(format!(
                "ws-payload-{}.bin",
                chrono::Utc::now().format("%Y%m%d-%H%M%S")
            ));
            let path_for_write = file_path.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            shared_tokio_runtime().spawn_blocking(move || {
                let result = std::fs::write(&path_for_write, bytes.as_ref());
                let _ = tx.send(result);
            });
            let write_result = rx.await.unwrap_or_else(|_| {
                Err(std::io::Error::other("binary writer stopped unexpectedly"))
            });

            let _ = cx.update(|window, app| match write_result {
                Ok(()) => {
                    window.push_notification(
                        (
                            NotificationType::Success,
                            SharedString::from(format!("Saved {}", file_path.display())),
                        ),
                        app,
                    );
                }
                Err(err) => {
                    log::error!("Failed to save binary payload: {err}");
                    window.push_notification(
                        (NotificationType::Error, "Failed to save binary payload"),
                        app,
                    );
                }
            });
        })
        .detach();
}
