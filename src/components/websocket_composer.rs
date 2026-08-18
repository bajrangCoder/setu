//! Message composer for WebSocket send (text / JSON / binary).

use bytes::Bytes;
use gpui::prelude::FluentBuilder;
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, PathPromptOptions,
    Render, SharedString, Styled, Window, div, hsla, px,
};
use gpui_component::ActiveTheme;
use gpui_component::Disableable;
use gpui_component::Icon;
use gpui_component::Sizable;
use gpui_component::WindowExt;
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::NotificationType;

use crate::completion::{
    CompletionContext, CompletionEngine, CompletionInput, configure_completion,
};
use crate::components::{PanelTab, PanelTabBar};
use crate::entities::compact_json;
use crate::icons::IconName;
use crate::motion::{self, TabTransition};

const MAX_BINARY_SEND_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ComposerMode {
    #[default]
    Text,
    Json,
    Binary,
}

impl ComposerMode {
    pub fn hint(self) -> &'static str {
        match self {
            Self::Text => "Plain text frame",
            Self::Json => "Validated & compacted on send",
            Self::Binary => "Raw bytes · max 16 MB",
        }
    }
}

pub struct WebSocketComposer {
    mode: ComposerMode,
    tab_transition: TabTransition,
    text_input: Option<Entity<InputState>>,
    binary_path: Option<String>,
    binary_bytes: Option<Bytes>,
    can_send: bool,
    focus_handle: FocusHandle,
    completion_engine: Option<CompletionEngine>,
    pending_send: Option<ComposerPayload>,
}

#[derive(Debug, Clone)]
pub enum ComposerPayload {
    Text(String),
    Binary(Bytes),
    Invalid(String),
}

#[derive(Debug, Clone)]
pub enum WebSocketComposerEvent {
    SendRequested,
}

impl WebSocketComposer {
    pub fn new(completion_engine: Option<CompletionEngine>, cx: &mut Context<Self>) -> Self {
        Self {
            mode: ComposerMode::Text,
            tab_transition: TabTransition::default(),
            text_input: None,
            binary_path: None,
            binary_bytes: None,
            can_send: false,
            focus_handle: cx.focus_handle(),
            completion_engine,
            pending_send: None,
        }
    }

    pub fn set_can_send(&mut self, can_send: bool, cx: &mut Context<Self>) {
        self.can_send = can_send;
        cx.notify();
    }

    pub fn take_pending_send(&mut self) -> Option<ComposerPayload> {
        self.pending_send.take()
    }

    pub fn format_json_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(input) = self.text_input.clone() else {
            return Err("No text editor".into());
        };
        let text = input.read(cx).text().to_string();
        let pretty = crate::entities::format_json(&text)?;
        input.update(cx, |state, cx| state.set_value(pretty, window, cx));
        Ok(())
    }

    pub fn queue_send(&mut self, cx: &mut Context<Self>) {
        if !self.can_send {
            return;
        }
        match self.mode {
            ComposerMode::Text | ComposerMode::Json => {
                let text = self
                    .text_input
                    .as_ref()
                    .map(|i| i.read(cx).text().to_string())
                    .unwrap_or_default();
                if text.is_empty() {
                    return;
                }
                if self.mode == ComposerMode::Json {
                    match compact_json(&text) {
                        Ok(compact) => self.pending_send = Some(ComposerPayload::Text(compact)),
                        Err(err) => self.pending_send = Some(ComposerPayload::Invalid(err)),
                    }
                } else {
                    self.pending_send = Some(ComposerPayload::Text(text));
                }
            }
            ComposerMode::Binary => {
                if let Some(bytes) = self.binary_bytes.clone() {
                    self.pending_send = Some(ComposerPayload::Binary(bytes));
                }
            }
        }
        if self.pending_send.is_some() {
            cx.emit(WebSocketComposerEvent::SendRequested);
        }
        cx.notify();
    }

    fn ensure_text_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.text_input.is_none() {
            self.text_input = Some(self.create_text_input(String::new(), window, cx));
        }
    }

    fn set_mode(&mut self, mode: ComposerMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.tab_transition.restart();
        // Recreate editor for syntax mode changes.
        if matches!(mode, ComposerMode::Text | ComposerMode::Json) {
            let existing = self
                .text_input
                .as_ref()
                .map(|i| i.read(cx).text().to_string())
                .unwrap_or_default();
            self.text_input = Some(self.create_text_input(existing, window, cx));
        }
        cx.notify();
    }

    fn create_text_input(
        &self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let completion_engine = self.completion_engine.clone();
        let syntax = if self.mode == ComposerMode::Json {
            "json"
        } else {
            "text"
        };
        let input = cx.new(|cx| {
            configure_completion(
                InputState::new(window, cx)
                    .code_editor(syntax)
                    .line_number(false)
                    .soft_wrap(true)
                    .default_value(&value)
                    .placeholder(if syntax == "json" {
                        r#"{"type":"ping"}"#
                    } else {
                        "Write a message…"
                    }),
                completion_engine.as_ref(),
                CompletionContext::Body,
            )
        });
        cx.subscribe(&input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        input
    }

    pub fn mark_send_accepted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            ComposerMode::Text | ComposerMode::Json => {
                if let Some(input) = self.text_input.as_ref() {
                    input.update(cx, |state, cx| {
                        state.set_value(String::new(), window, cx);
                    });
                }
            }
            ComposerMode::Binary => {
                self.binary_path = None;
                self.binary_bytes = None;
            }
        }
        cx.notify();
    }

    fn pick_binary_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select binary file to send".into()),
        };
        let paths_receiver = cx.prompt_for_paths(options);
        let this = cx.entity().clone();

        cx.spawn_in(window, async move |_weak, cx| {
            let Ok(Ok(Some(paths))) = paths_receiver.await else {
                return;
            };
            let Some(path) = paths.first().cloned() else {
                return;
            };
            let path_for_read = path.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            crate::utils::shared_tokio_runtime().spawn_blocking(move || {
                let result = std::fs::metadata(&path_for_read).and_then(|metadata| {
                    if metadata.len() > MAX_BINARY_SEND_BYTES {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "File is larger than the 16 MB message limit",
                        ));
                    }
                    std::fs::read(&path_for_read)
                });
                let _ = tx.send(result);
            });
            let result = rx.await.unwrap_or_else(|_| {
                Err(std::io::Error::other("binary reader stopped unexpectedly"))
            });

            let _ = cx.update(|window, app| match result {
                Ok(bytes) => {
                    this.update(app, |composer, cx| {
                        composer.binary_path = Some(
                            path.file_name()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string()),
                        );
                        composer.binary_bytes = Some(Bytes::from(bytes));
                        cx.notify();
                    });
                }
                Err(err) => {
                    log::error!("Failed to read binary file: {err}");
                    window.push_notification(
                        (
                            NotificationType::Error,
                            SharedString::from(format!("Could not use file: {err}")),
                        ),
                        app,
                    );
                }
            });
        })
        .detach();
    }
}

impl Focusable for WebSocketComposer {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<WebSocketComposerEvent> for WebSocketComposer {}

impl Render for WebSocketComposer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_text_input(window, cx);
        let theme = cx.theme();
        let this = cx.entity().clone();
        let can_send = self.can_send;
        let mode = self.mode;
        let reduced_motion = motion::reduced_motion(cx);
        let tab_transition_progress = self.tab_transition.progress(reduced_motion);
        if self.tab_transition.active(reduced_motion) {
            window.request_animation_frame();
        }
        let send_variant = ButtonCustomVariant::new(cx)
            .color(hsla(168.0 / 360.0, 0.67, 0.47, 1.0))
            .foreground(theme.background)
            .border(hsla(168.0 / 360.0, 0.67, 0.47, 1.0))
            .hover(hsla(168.0 / 360.0, 0.67, 0.44, 1.0))
            .active(hsla(168.0 / 360.0, 0.67, 0.41, 1.0));

        let has_payload = match mode {
            ComposerMode::Binary => self.binary_bytes.is_some(),
            ComposerMode::Text | ComposerMode::Json => self
                .text_input
                .as_ref()
                .is_some_and(|input| input.read(cx).text().len() > 0),
        };
        let send_enabled = can_send && has_payload;

        let binary_selected = self.binary_path.is_some();
        let binary_label = if let Some(name) = &self.binary_path {
            let size = self
                .binary_bytes
                .as_ref()
                .map(|b| crate::entities::format_byte_size(b.len()))
                .unwrap_or_default();
            format!("{name}  ·  {size}")
        } else {
            "Drop a file or browse to attach raw bytes".to_string()
        };

        div()
            .id("ws-composer")
            .flex()
            .flex_col()
            .size_full()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .h_full()
                    .bg(theme.background)
                    .overflow_hidden()
                    .child(
                        PanelTabBar::new()
                            .child(
                                PanelTab::new("Text")
                                    .active(mode == ComposerMode::Text)
                                    .activation_progress(tab_transition_progress)
                                    .on_click({
                                        let this = this.clone();
                                        move |_, window, cx| {
                                            this.update(cx, |composer, cx| {
                                                composer.set_mode(ComposerMode::Text, window, cx);
                                            });
                                        }
                                    }),
                            )
                            .child(
                                PanelTab::new("JSON")
                                    .active(mode == ComposerMode::Json)
                                    .activation_progress(tab_transition_progress)
                                    .on_click({
                                        let this = this.clone();
                                        move |_, window, cx| {
                                            this.update(cx, |composer, cx| {
                                                composer.set_mode(ComposerMode::Json, window, cx);
                                            });
                                        }
                                    }),
                            )
                            .child(
                                PanelTab::new("Binary")
                                    .active(mode == ComposerMode::Binary)
                                    .activation_progress(tab_transition_progress)
                                    .on_click({
                                        let this = this.clone();
                                        move |_, window, cx| {
                                            this.update(cx, |composer, cx| {
                                                composer.set_mode(ComposerMode::Binary, window, cx);
                                            });
                                        }
                                    }),
                            ),
                    )
                    .child(match mode {
                        ComposerMode::Text | ComposerMode::Json => div()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .bg(theme.muted)
                            .when_some(self.text_input.as_ref(), |el, input| {
                                el.child(CompletionInput::new(
                                    input,
                                    Input::new(input).appearance(false).size_full().p_0(),
                                ))
                            })
                            .into_any_element(),
                        ComposerMode::Binary => {
                            let this = this.clone();
                            div()
                                .id("ws-binary-zone")
                                .w_full()
                                .flex_1()
                                .min_h_0()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .px(px(12.0))
                                .bg(theme.muted)
                                .cursor_pointer()
                                .hover(|style| style.bg(theme.list_hover))
                                .on_click(move |_, window, cx| {
                                    this.update(cx, |composer, cx| {
                                        composer.pick_binary_file(window, cx);
                                    });
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.0))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .w(px(32.0))
                                                .h(px(32.0))
                                                .child(
                                                    Icon::new(if binary_selected {
                                                        IconName::CircleCheck
                                                    } else {
                                                        IconName::FileUp
                                                    })
                                                    .size(px(15.0))
                                                    .text_color(if binary_selected {
                                                        theme.primary
                                                    } else {
                                                        theme.muted_foreground
                                                    }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.0))
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .child(binary_label),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(9.0))
                                                        .text_color(theme.muted_foreground)
                                                        .child(if binary_selected {
                                                            "Click anywhere to replace"
                                                        } else {
                                                            "Choose a file up to 16 MB"
                                                        }),
                                                ),
                                        ),
                                )
                                .child(
                                    Button::new("ws-browse-binary")
                                        .ghost()
                                        .xsmall()
                                        .label(if binary_selected { "Replace" } else { "Browse" }),
                                )
                                .into_any_element()
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .h(px(38.0))
                            .flex_shrink_0()
                            .px(px(12.0))
                            .border_t_1()
                            .border_color(theme.border)
                            .bg(theme.secondary)
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(9.0))
                                    .text_color(theme.muted_foreground)
                                    .child(if can_send {
                                        if has_payload {
                                            mode.hint()
                                        } else {
                                            "Write a message to send"
                                        }
                                    } else {
                                        "Connect to send"
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .when(mode == ComposerMode::Json, |element| {
                                        let this = this.clone();
                                        element.child(
                                            Button::new("ws-format-json-inline")
                                                .ghost()
                                                .xsmall()
                                                .icon(Icon::new(IconName::Sparkles).size(px(12.0)))
                                                .tooltip("Format JSON")
                                                .on_click(move |_, window, cx| {
                                                    let result = this.update(cx, |composer, cx| {
                                                        composer.format_json_content(window, cx)
                                                    });
                                                    if let Err(err) = result {
                                                        window.push_notification(
                                                            (
                                                                NotificationType::Warning,
                                                                SharedString::from(err),
                                                            ),
                                                            cx,
                                                        );
                                                    }
                                                }),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_size(px(9.0))
                                            .text_color(theme.muted_foreground)
                                            .child("⌘↵"),
                                    )
                                    .child({
                                        let this = this.clone();
                                        let button = Button::new("ws-send")
                                            .compact()
                                            .label("Send")
                                            .on_click(move |_, _window, cx| {
                                                this.update(cx, |composer, cx| {
                                                    composer.queue_send(cx);
                                                });
                                            });
                                        if send_enabled {
                                            button.custom(send_variant)
                                        } else {
                                            button.ghost().disabled(true)
                                        }
                                    }),
                            ),
                    ),
            )
    }
}
