use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, FocusHandle, Focusable, Image, ImageFormat,
    IntoElement, ListHorizontalSizingBehavior, PathPromptOptions, Pixels, Render, SharedString,
    Styled, UniformListScrollHandle, Window, div, img, px, uniform_list,
};
use gpui_component::Selectable;
use gpui_component::Sizable;
use gpui_component::WindowExt;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::notification::NotificationType;
use gpui_component::scroll::Scrollbar;
use gpui_component::spinner::Spinner;

use crate::components::audio_player::AudioPlayer;
use crate::components::{CodeEditorState, CodeLanguage, PreparedCodeDocument, StatusBadge};
use crate::entities::{
    ContentCategory, ResponseData, ResponseEntity, ResponseEvent, ResponseState,
    ResponseTextSnapshot,
};
use crate::icons::IconName;
use crate::motion::{self, TabTransition};
use gpui_component::ActiveTheme;
use gpui_component::Icon;

const LARGE_RESPONSE_THRESHOLD_BYTES: usize = 256 * 1024;
const LARGE_RESPONSE_MAX_EDITOR_LINES: usize = 20_000;
const VIRTUAL_TEXT_ROW_MAX_BYTES: usize = 384;
const VIRTUAL_TEXT_ROW_HEIGHT: Pixels = px(22.0);
const VIRTUAL_TEXT_ROW_WIDTH: Pixels = px(8192.0);
const LARGE_RESPONSE_DEBOUNCE: Duration = Duration::from_millis(16);

/// Visual grouping for response headers
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderCategory {
    General,
    Cache,
    Cors,
    Security,
    Other,
}

impl HeaderCategory {
    fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Cache => "Cache",
            Self::Cors => "CORS",
            Self::Security => "Security",
            Self::Other => "Other",
        }
    }

    fn all() -> [Self; 5] {
        [
            Self::General,
            Self::Cache,
            Self::Cors,
            Self::Security,
            Self::Other,
        ]
    }
}

fn classify_header(name: &str) -> HeaderCategory {
    let n = name.to_ascii_lowercase();

    if n.starts_with("access-control-") {
        return HeaderCategory::Cors;
    }

    if matches!(
        n.as_str(),
        "cache-control"
            | "etag"
            | "age"
            | "expires"
            | "last-modified"
            | "vary"
            | "pragma"
            | "cf-cache-status"
            | "cache-status"
    ) || n.contains("cache")
    {
        return HeaderCategory::Cache;
    }

    if matches!(
        n.as_str(),
        "strict-transport-security"
            | "content-security-policy"
            | "content-security-policy-report-only"
            | "x-frame-options"
            | "x-content-type-options"
            | "x-xss-protection"
            | "permissions-policy"
            | "referrer-policy"
            | "cross-origin-opener-policy"
            | "cross-origin-resource-policy"
            | "cross-origin-embedder-policy"
    ) {
        return HeaderCategory::Security;
    }

    if matches!(
        n.as_str(),
        "content-type"
            | "content-length"
            | "content-encoding"
            | "content-language"
            | "content-disposition"
            | "content-range"
            | "accept-ranges"
            | "connection"
            | "date"
            | "server"
            | "transfer-encoding"
            | "keep-alive"
            | "trailer"
            | "upgrade"
            | "via"
            | "warning"
            | "allow"
            | "location"
            | "retry-after"
            | "link"
            | "alt-svc"
    ) {
        return HeaderCategory::General;
    }

    HeaderCategory::Other
}

fn header_value_ci(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
}

/// Active tab in the response panel
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResponseTab {
    /// Formatted body based on content-type (JSON formatted, HTML, images, etc.)
    #[default]
    Body,
    /// Raw response body as-is
    Raw,
    /// Response headers
    Headers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ResponseTextKey {
    body_hash: u64,
    category: ContentCategory,
    language: CodeLanguage,
}

#[derive(Debug, Clone)]
struct VirtualTextRow {
    line_number: usize,
    continuation: bool,
    byte_range: Range<usize>,
}

struct VirtualTextDisplay {
    content: Arc<str>,
    rows: Arc<Vec<VirtualTextRow>>,
    scroll_handle: UniformListScrollHandle,
}

enum TextDisplay {
    Editor(Entity<CodeEditorState>),
    Virtual(VirtualTextDisplay),
}

enum PreparedTextModel {
    Editor(PreparedCodeDocument),
    Virtual {
        content: Arc<str>,
        rows: Arc<Vec<VirtualTextRow>>,
    },
}

struct PreparedTextDisplay {
    key: ResponseTextKey,
    display: TextDisplay,
}

fn virtual_text_rows(content: &str) -> Vec<VirtualTextRow> {
    if content.is_empty() {
        return vec![VirtualTextRow {
            line_number: 1,
            continuation: false,
            byte_range: 0..0,
        }];
    }

    let mut rows = Vec::new();
    let mut line_number = 1;
    let mut line_start = 0;

    while line_start < content.len() {
        let line_end_with_newline = content[line_start..]
            .find('\n')
            .map(|offset| line_start + offset + 1)
            .unwrap_or(content.len());
        let mut line_end = line_end_with_newline;
        if line_end > line_start && content.as_bytes()[line_end - 1] == b'\n' {
            line_end -= 1;
        }
        if line_end > line_start && content.as_bytes()[line_end - 1] == b'\r' {
            line_end -= 1;
        }

        if line_end == line_start {
            rows.push(VirtualTextRow {
                line_number,
                continuation: false,
                byte_range: line_start..line_start,
            });
        } else {
            let mut chunk_start = line_start;
            let mut continuation = false;
            while chunk_start < line_end {
                let mut chunk_end = (chunk_start + VIRTUAL_TEXT_ROW_MAX_BYTES).min(line_end);
                while chunk_end > chunk_start && !content.is_char_boundary(chunk_end) {
                    chunk_end -= 1;
                }
                if chunk_end == chunk_start {
                    chunk_end = line_end;
                }
                rows.push(VirtualTextRow {
                    line_number,
                    continuation,
                    byte_range: chunk_start..chunk_end,
                });
                continuation = true;
                chunk_start = chunk_end;
            }
        }

        line_number += 1;
        line_start = line_end_with_newline;
    }

    if content.ends_with('\n') {
        rows.push(VirtualTextRow {
            line_number,
            continuation: false,
            byte_range: content.len()..content.len(),
        });
    }
    rows
}

fn should_virtualize_response_text(content: &str) -> bool {
    content.len() >= LARGE_RESPONSE_THRESHOLD_BYTES
        || content
            .as_bytes()
            .iter()
            .filter(|&&byte| byte == b'\n')
            .take(LARGE_RESPONSE_MAX_EDITOR_LINES)
            .count()
            >= LARGE_RESPONSE_MAX_EDITOR_LINES
}

/// Response view
pub struct ResponseView {
    pub response: Entity<ResponseEntity>,
    active_tab: ResponseTab,
    tab_transition: TabTransition,
    body_display: Option<PreparedTextDisplay>,
    raw_display: Option<PreparedTextDisplay>,
    requested_body: Option<ResponseTextKey>,
    requested_raw: Option<ResponseTextKey>,
    body_generation: Arc<AtomicU64>,
    raw_generation: Arc<AtomicU64>,
    focus_handle: FocusHandle,
    /// Whether to wrap lines in the editor
    wrap_lines: bool,
    audio_player: Option<Entity<AudioPlayer>>,
    decoded_image: Option<(u64, Arc<Image>)>,
}

impl ResponseView {
    pub fn new(response: Entity<ResponseEntity>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&response, |this, _response, _event: &ResponseEvent, cx| {
            this.body_generation.fetch_add(1, Ordering::AcqRel);
            this.raw_generation.fetch_add(1, Ordering::AcqRel);
            this.requested_body = None;
            this.requested_raw = None;
            this.body_display = None;
            this.raw_display = None;
            this.audio_player = None;
            this.decoded_image = None;
            cx.notify();
        })
        .detach();

        Self {
            response,
            active_tab: ResponseTab::Body,
            tab_transition: TabTransition::default(),
            body_display: None,
            raw_display: None,
            requested_body: None,
            requested_raw: None,
            body_generation: Arc::new(AtomicU64::new(0)),
            raw_generation: Arc::new(AtomicU64::new(0)),
            focus_handle: cx.focus_handle(),
            wrap_lines: true,
            audio_player: None,
            decoded_image: None,
        }
    }

    fn ensure_body_display(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, snapshot)) = self.response.read(cx).data.as_ref().map(|data| {
            let category = data.content_category();
            let language = CodeLanguage::from_content_type(data.content_type.as_deref());
            (
                ResponseTextKey {
                    body_hash: data.body_hash(),
                    category,
                    language,
                },
                data.text_snapshot(),
            )
        }) else {
            return;
        };

        let needs_update = self
            .body_display
            .as_ref()
            .is_none_or(|display| display.key != key);

        if key.category == ContentCategory::Audio {
            if self.audio_player.is_none() || self.requested_body != Some(key) {
                let audio_bytes = self
                    .response
                    .read(cx)
                    .data
                    .as_ref()
                    .map(|d| d.body_bytes().clone())
                    .unwrap_or_default();
                let content_type_str = self
                    .response
                    .read(cx)
                    .data
                    .as_ref()
                    .and_then(|d| d.content_type.clone())
                    .unwrap_or_default();

                if !audio_bytes.is_empty() {
                    let player = cx.new(|cx| AudioPlayer::new(audio_bytes, content_type_str, cx));
                    self.audio_player = Some(player);
                }

                self.requested_body = Some(key);
            }
            return;
        }

        if key.category == ContentCategory::Image {
            if self.requested_body != Some(key) {
                let image_data = self.response.read(cx).data.as_ref().and_then(|data| {
                    if data.body_bytes().is_empty() {
                        return None;
                    }
                    let format = match data.content_type.as_deref() {
                        Some(ct) if ct.contains("jpeg") || ct.contains("jpg") => ImageFormat::Jpeg,
                        Some(ct) if ct.contains("gif") => ImageFormat::Gif,
                        Some(ct) if ct.contains("webp") => ImageFormat::Webp,
                        Some(ct) if ct.contains("bmp") => ImageFormat::Bmp,
                        Some(ct) if ct.contains("svg") => ImageFormat::Svg,
                        _ => ImageFormat::Png,
                    };
                    Some(Arc::new(Image::from_bytes(
                        format,
                        data.body_bytes().to_vec(),
                    )))
                });
                self.decoded_image = image_data.map(|image| (key.body_hash, image));
                self.requested_body = Some(key);
            }
            return;
        }

        // Clear audio player if switching away from audio
        if self.audio_player.is_some() && key.category != ContentCategory::Audio {
            self.audio_player = None;
        }
        if self.decoded_image.is_some() {
            self.decoded_image = None;
        }

        if needs_update && self.requested_body != Some(key) {
            self.body_display = None;
            self.requested_body = Some(key);
            self.schedule_text_display(key, snapshot, true, window, cx);
        }
    }

    fn ensure_raw_display(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, snapshot)) = self.response.read(cx).data.as_ref().map(|data| {
            (
                ResponseTextKey {
                    body_hash: data.body_hash(),
                    category: data.content_category(),
                    language: CodeLanguage::from_content_type(data.content_type.as_deref()),
                },
                data.text_snapshot(),
            )
        }) else {
            return;
        };

        let needs_update = self
            .raw_display
            .as_ref()
            .is_none_or(|display| display.key != key);
        if needs_update && self.requested_raw != Some(key) {
            self.raw_display = None;
            self.requested_raw = Some(key);
            self.schedule_text_display(key, snapshot, false, window, cx);
        }
    }

    fn schedule_text_display(
        &mut self,
        key: ResponseTextKey,
        snapshot: ResponseTextSnapshot,
        formatted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation_clock = if formatted {
            self.body_generation.clone()
        } else {
            self.raw_generation.clone()
        };
        let generation = generation_clock
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let worker_generation_clock = generation_clock.clone();
        let should_debounce = snapshot.source_len() >= LARGE_RESPONSE_THRESHOLD_BYTES;
        let (tx, rx) = tokio::sync::oneshot::channel();
        crate::utils::shared_tokio_runtime().spawn(async move {
            if should_debounce {
                tokio::time::sleep(LARGE_RESPONSE_DEBOUNCE).await;
            }
            if worker_generation_clock.load(Ordering::Acquire) != generation {
                return;
            }

            let blocking_generation_clock = worker_generation_clock.clone();
            let prepared = tokio::task::spawn_blocking(move || {
                if blocking_generation_clock.load(Ordering::Acquire) != generation {
                    return None;
                }
                let content = if formatted {
                    snapshot.formatted_body()
                } else {
                    snapshot.raw_body()
                };
                let model = if should_virtualize_response_text(&content) {
                    let rows = Arc::new(virtual_text_rows(&content));
                    PreparedTextModel::Virtual {
                        content: content.clone(),
                        rows,
                    }
                } else {
                    PreparedTextModel::Editor(CodeEditorState::prepare_with_language(
                        content.to_string(),
                        key.language,
                    ))
                };
                Some((content, model))
            })
            .await;

            if worker_generation_clock.load(Ordering::Acquire) == generation
                && let Ok(Some(prepared)) = prepared
            {
                let _ = tx.send(prepared);
            }
        });

        let response = self.response.clone();
        cx.spawn_in(window, async move |view, cx| {
            let result = rx.await;
            let _ = cx.update(|window, app| {
                if generation_clock.load(Ordering::Acquire) != generation {
                    return;
                }
                let Ok((content, model)) = result else {
                    let _ = view.update(app, |this, cx| {
                        if formatted && this.requested_body == Some(key) {
                            this.requested_body = None;
                        } else if !formatted && this.requested_raw == Some(key) {
                            this.requested_raw = None;
                        }
                        cx.notify();
                    });
                    return;
                };

                let is_current = response.read(app).data.as_ref().is_some_and(|data| {
                    data.body_hash() == key.body_hash && data.content_category() == key.category
                });
                if !is_current {
                    let _ = view.update(app, |this, cx| {
                        if formatted && this.requested_body == Some(key) {
                            this.requested_body = None;
                        } else if !formatted && this.requested_raw == Some(key) {
                            this.requested_raw = None;
                        }
                        cx.notify();
                    });
                    return;
                }

                response.update(app, |response, _cx| {
                    if let Some(data) = response.data.as_mut() {
                        data.cache_prepared_body(key.body_hash, formatted, content.clone());
                    }
                });

                let _ = view.update(app, |this, cx| {
                    let requested = if formatted {
                        this.requested_body
                    } else {
                        this.requested_raw
                    };
                    if requested != Some(key) {
                        return;
                    }

                    let display = match model {
                        PreparedTextModel::Editor(editor_document) => {
                            let wrap_lines = this.wrap_lines;
                            let editor = cx.new(move |cx| {
                                let mut editor =
                                    CodeEditorState::from_prepared(editor_document, window, cx);
                                editor.set_soft_wrap(wrap_lines, cx);
                                editor.set_read_only(true, cx);
                                editor
                            });
                            TextDisplay::Editor(editor)
                        }
                        PreparedTextModel::Virtual { content, rows } => {
                            TextDisplay::Virtual(VirtualTextDisplay {
                                content,
                                rows,
                                scroll_handle: UniformListScrollHandle::new(),
                            })
                        }
                    };

                    let prepared = PreparedTextDisplay { key, display };
                    if formatted {
                        this.body_display = Some(prepared);
                    } else {
                        this.raw_display = Some(prepared);
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub fn set_tab(&mut self, tab: ResponseTab, cx: &mut Context<Self>) {
        if self.active_tab == tab {
            return;
        }
        self.active_tab = tab;
        self.tab_transition.restart();
        cx.notify();
    }

    pub fn toggle_wrap_lines(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.wrap_lines = !self.wrap_lines;
        if let Some(PreparedTextDisplay {
            display: TextDisplay::Editor(editor),
            ..
        }) = &self.body_display
        {
            editor.update(cx, |state, cx| state.set_soft_wrap(self.wrap_lines, cx));
        }
        if let Some(PreparedTextDisplay {
            display: TextDisplay::Editor(editor),
            ..
        }) = &self.raw_display
        {
            editor.update(cx, |state, cx| state.set_soft_wrap(self.wrap_lines, cx));
        }
        cx.notify();
    }

    pub fn trigger_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = match self.active_tab {
            ResponseTab::Body => self.body_display.as_ref(),
            ResponseTab::Raw => self.raw_display.as_ref(),
            ResponseTab::Headers => None,
        }
        .and_then(|prepared| match &prepared.display {
            TextDisplay::Editor(editor) => Some(editor.clone()),
            TextDisplay::Virtual(_) => None,
        });
        if let Some(editor) = editor {
            editor.update(cx, |editor, cx| editor.trigger_search(window, cx));
        }
    }

    fn active_text_is_virtual(&self) -> bool {
        let display = match self.active_tab {
            ResponseTab::Body => self.body_display.as_ref(),
            ResponseTab::Raw => self.raw_display.as_ref(),
            ResponseTab::Headers => None,
        };
        display.is_some_and(|prepared| matches!(&prepared.display, TextDisplay::Virtual(_)))
    }

    fn prepared_text_for_tab(&self, tab: ResponseTab, cx: &App) -> Option<Arc<str>> {
        match tab {
            ResponseTab::Body => self.body_display.as_ref(),
            ResponseTab::Raw => self.raw_display.as_ref(),
            ResponseTab::Headers => None,
        }
        .map(|prepared| match &prepared.display {
            TextDisplay::Editor(editor) => Arc::from(editor.read(cx).text()),
            TextDisplay::Virtual(display) => display.content.clone(),
        })
    }

    fn copy_response(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active_tab = self.active_tab;
        if matches!(active_tab, ResponseTab::Body | ResponseTab::Raw) {
            if let Some(content) = self.prepared_text_for_tab(active_tab, cx)
                && content.len() < LARGE_RESPONSE_THRESHOLD_BYTES
            {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(content.to_string()));
                window.push_notification(
                    (NotificationType::Success, "Response copied to clipboard"),
                    cx,
                );
                return;
            }

            let prepared = self.prepared_text_for_tab(active_tab, cx);
            let snapshot = prepared.is_none().then(|| {
                self.response
                    .read(cx)
                    .data
                    .as_ref()
                    .map(ResponseData::text_snapshot)
            });
            let formatted = active_tab == ResponseTab::Body;
            let (tx, rx) = tokio::sync::oneshot::channel();
            crate::utils::shared_tokio_runtime().spawn_blocking(move || {
                let content = prepared.or_else(|| {
                    snapshot.flatten().map(|snapshot| {
                        if formatted {
                            snapshot.formatted_body()
                        } else {
                            snapshot.raw_body()
                        }
                    })
                });
                if let Some(content) = content {
                    let _ = tx.send(content.to_string());
                }
            });
            cx.spawn_in(window, async move |_view, cx| {
                if let Ok(content) = rx.await {
                    let _ = cx.update(|window, app| {
                        app.write_to_clipboard(gpui::ClipboardItem::new_string(content));
                        window.push_notification(
                            (NotificationType::Success, "Response copied to clipboard"),
                            app,
                        );
                    });
                }
            })
            .detach();
            return;
        }

        let content = self.response.read(cx).data.as_ref().map(|data| {
            let request_headers: Vec<serde_json::Value> = data
                .request_headers
                .iter()
                .map(|(key, value)| {
                    serde_json::json!({
                        "key": key,
                        "value": value
                    })
                })
                .collect();
            let response_headers: Vec<serde_json::Value> = data
                .headers
                .iter()
                .map(|(key, value)| {
                    serde_json::json!({
                        "key": key,
                        "value": value
                    })
                })
                .collect();
            serde_json::to_string(&serde_json::json!({
                "request": request_headers,
                "response": response_headers,
            }))
            .unwrap_or_else(|_| "{}".to_string())
        });

        if let Some(content) = content {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(content));
            window.push_notification(
                (NotificationType::Success, "Response copied to clipboard"),
                cx,
            );
        }
    }

    fn save_to_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        enum SaveContent {
            Text(String),
            SharedText(Arc<str>),
            Bytes(Bytes),
        }

        let active_tab = self.active_tab;
        let prepared_text = self.prepared_text_for_tab(active_tab, cx);
        let requires_prepared_text = matches!(active_tab, ResponseTab::Body | ResponseTab::Raw)
            && self.response.read(cx).data.as_ref().is_some_and(|data| {
                let category = data.content_category();
                let can_save_original_bytes = matches!(
                    category,
                    ContentCategory::Image | ContentCategory::Binary | ContentCategory::Audio
                ) && !data.body_bytes().is_empty();
                !can_save_original_bytes
            });
        if requires_prepared_text && prepared_text.is_none() {
            window.push_notification((NotificationType::Info, "Response is still preparing"), cx);
            return;
        }

        let Some((save_content, default_extension)) = self.response.update(cx, |resp, _cx| {
            let data = resp.data.as_mut()?;
            let content_category = data.content_category();
            let is_binary = matches!(
                content_category,
                ContentCategory::Image | ContentCategory::Binary | ContentCategory::Audio
            );

            let save_content = match active_tab {
                ResponseTab::Headers => {
                    let request_headers: Vec<serde_json::Value> = data
                        .request_headers
                        .iter()
                        .map(|(k, v)| {
                            serde_json::json!({
                                "key": k,
                                "value": v
                            })
                        })
                        .collect();
                    let response_headers: Vec<serde_json::Value> = data
                        .headers
                        .iter()
                        .map(|(k, v)| {
                            serde_json::json!({
                                "key": k,
                                "value": v
                            })
                        })
                        .collect();
                    SaveContent::Text(
                        serde_json::to_string_pretty(&serde_json::json!({
                            "request": request_headers,
                            "response": response_headers,
                        }))
                        .unwrap_or_else(|_| "{}".to_string()),
                    )
                }
                _ if is_binary && !data.body_bytes().is_empty() => {
                    SaveContent::Bytes(data.body_bytes().clone())
                }
                ResponseTab::Body | ResponseTab::Raw => SaveContent::SharedText(
                    prepared_text
                        .clone()
                        .expect("text response preparation was checked before saving"),
                ),
            };

            let default_extension = match active_tab {
                ResponseTab::Headers => "json",
                _ => match content_category {
                    ContentCategory::Json => "json",
                    ContentCategory::Xml => "xml",
                    ContentCategory::Html => "html",
                    ContentCategory::Image => {
                        let ct = data.content_type.as_deref().unwrap_or("");
                        if ct.contains("jpeg") || ct.contains("jpg") {
                            "jpg"
                        } else if ct.contains("gif") {
                            "gif"
                        } else if ct.contains("webp") {
                            "webp"
                        } else if ct.contains("bmp") {
                            "bmp"
                        } else if ct.contains("svg") {
                            "svg"
                        } else {
                            "png"
                        }
                    }
                    ContentCategory::Audio => {
                        let ct = data.content_type.as_deref().unwrap_or("");
                        if ct.contains("mp3") || ct.contains("mpeg") {
                            "mp3"
                        } else if ct.contains("wav") {
                            "wav"
                        } else if ct.contains("ogg") {
                            "ogg"
                        } else if ct.contains("flac") {
                            "flac"
                        } else if ct.contains("aac") {
                            "aac"
                        } else if ct.contains("webm") {
                            "webm"
                        } else {
                            "mp3"
                        }
                    }
                    ContentCategory::Binary => "bin",
                    _ => "txt",
                },
            };

            Some((save_content, default_extension))
        }) else {
            return;
        };

        let default_name = format!("response.{}", default_extension);
        let this = cx.entity().clone();

        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select folder to save response".into()),
        };

        let paths_receiver = cx.prompt_for_paths(options);

        cx.spawn_in(window, async move |_weak_this, cx| {
            let channel_result = paths_receiver.await;

            let Ok(platform_result) = channel_result else {
                log::error!("File picker channel closed unexpectedly");
                return;
            };

            let Ok(paths_opt) = platform_result else {
                log::error!("File picker failed");
                return;
            };

            let Some(paths) = paths_opt else {
                return;
            };

            let Some(dir_path) = paths.first() else {
                return;
            };

            let file_path = dir_path.join(&default_name);
            let file_path_for_worker = file_path.clone();
            let (write_tx, write_rx) = tokio::sync::oneshot::channel();
            crate::utils::shared_tokio_runtime().spawn_blocking(move || {
                let result = match save_content {
                    SaveContent::Text(text) => std::fs::write(&file_path_for_worker, text),
                    SaveContent::SharedText(text) => {
                        std::fs::write(&file_path_for_worker, text.as_bytes())
                    }
                    SaveContent::Bytes(bytes) => std::fs::write(&file_path_for_worker, bytes),
                };
                let _ = write_tx.send(result);
            });
            let write_result = write_rx.await.unwrap_or_else(|_| {
                Err(std::io::Error::other(
                    "response file writer stopped unexpectedly",
                ))
            });

            if let Err(e) = write_result {
                log::error!("Failed to save response: {}", e);
                let _ = cx.update(|window, app| {
                    window.push_notification(
                        (NotificationType::Error, "Failed to save response"),
                        app,
                    );
                });
                return;
            }

            log::info!("Response saved to: {}", file_path.display());
            let _ = cx.update(|window, app| {
                window.push_notification(
                    (NotificationType::Success, "Response saved successfully"),
                    app,
                );
                this.update(app, |_view, cx| {
                    cx.notify();
                });
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_rows_preserve_lines_and_mark_continuations() {
        let long_line = "x".repeat(VIRTUAL_TEXT_ROW_MAX_BYTES + 12);
        let content = format!("first\n{long_line}\nthird");

        let rows = virtual_text_rows(&content);

        assert_eq!(&content[rows[0].byte_range.clone()], "first");
        assert_eq!(rows[1].line_number, 2);
        assert!(!rows[1].continuation);
        assert_eq!(rows[2].line_number, 2);
        assert!(rows[2].continuation);
        assert_eq!(
            format!(
                "{}{}",
                &content[rows[1].byte_range.clone()],
                &content[rows[2].byte_range.clone()]
            ),
            long_line
        );
        assert_eq!(&content[rows[3].byte_range.clone()], "third");
    }

    #[test]
    fn virtual_rows_keep_utf8_ranges_on_character_boundaries() {
        let content = format!("{}\n", "🎉".repeat(VIRTUAL_TEXT_ROW_MAX_BYTES));

        let rows = virtual_text_rows(&content);

        for row in &rows {
            assert!(content.is_char_boundary(row.byte_range.start));
            assert!(content.is_char_boundary(row.byte_range.end));
        }
    }

    #[test]
    fn virtual_rows_include_trailing_empty_line() {
        let content = "first\n";

        let rows = virtual_text_rows(content);

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].line_number, 2);
        assert_eq!(rows[1].byte_range, content.len()..content.len());
    }

    #[test]
    fn large_or_many_line_responses_use_virtual_display() {
        assert!(!should_virtualize_response_text("small\nresponse"));
        assert!(should_virtualize_response_text(
            &"x".repeat(LARGE_RESPONSE_THRESHOLD_BYTES)
        ));
        assert!(should_virtualize_response_text(
            &"\n".repeat(LARGE_RESPONSE_MAX_EDITOR_LINES)
        ));
    }
}

impl Focusable for ResponseView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ResponseView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.response.read(cx).state.clone();

        if matches!(state, ResponseState::Success) {
            match self.active_tab {
                ResponseTab::Body => self.ensure_body_display(window, cx),
                ResponseTab::Raw => self.ensure_raw_display(window, cx),
                ResponseTab::Headers => {}
            }
        }

        let reduced_motion = motion::reduced_motion(cx);
        if self.tab_transition.active(reduced_motion) {
            window.request_animation_frame();
        }
        let theme = cx.theme();
        let response = self.response.read(cx);

        div()
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .w_full()
            .h_full()
            .child(self.render_content(&theme, &state, response.data.as_ref(), cx))
    }
}

impl ResponseView {
    fn render_content(
        &self,
        theme: &gpui_component::theme::ThemeColor,
        state: &ResponseState,
        data: Option<&ResponseData>,
        cx: &Context<Self>,
    ) -> AnyElement {
        match state {
            ResponseState::Idle => self.render_empty(theme).into_any_element(),
            ResponseState::Loading => self.render_loading(theme).into_any_element(),
            ResponseState::Cancelled => self.render_cancelled(theme).into_any_element(),
            ResponseState::Error(msg) => self.render_error(theme, msg).into_any_element(),
            ResponseState::Success => {
                if let Some(data) = data {
                    self.render_success(theme, data, cx).into_any_element()
                } else {
                    self.render_empty(theme).into_any_element()
                }
            }
        }
    }

    fn render_cancelled(&self, theme: &gpui_component::theme::ThemeColor) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .text_color(theme.muted_foreground)
            .child(Icon::new(IconName::CircleX).size(px(20.0)))
            .child(div().text_size(px(12.0)).child("Request cancelled"))
    }

    fn render_empty(&self, theme: &gpui_component::theme::ThemeColor) -> impl IntoElement {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .text_size(px(12.0))
                    .child("Response will appear here"),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .text_size(px(11.0))
                    .child("Send a request to get started"),
            )
    }

    fn render_loading(&self, theme: &gpui_component::theme::ThemeColor) -> impl IntoElement {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .child(Spinner::new().large())
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .text_size(px(12.0))
                    .child("Sending request..."),
            )
    }

    fn render_error(
        &self,
        theme: &gpui_component::theme::ThemeColor,
        message: &str,
    ) -> impl IntoElement {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .p(px(16.0))
            .child(
                div()
                    .text_color(theme.danger)
                    .text_size(px(12.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child("Request failed"),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .text_size(px(11.0))
                    .child(message.to_string()),
            )
    }

    fn render_success(
        &self,
        theme: &gpui_component::theme::ThemeColor,
        data: &ResponseData,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let this = cx.entity().clone();
        let activation_progress = self.tab_transition.progress(motion::reduced_motion(cx));

        div()
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            // Header with status + tabs
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(16.0))
                    .h(px(40.0))
                    .border_b_1()
                    .border_color(theme.border)
                    // Left: status + meta
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(StatusBadge::new(data.status_code))
                            .child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .text_size(px(11.0))
                                    .child(data.formatted_duration()),
                            )
                            .child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .text_size(px(11.0))
                                    .child(data.formatted_size()),
                            ),
                    )
                    .child(self.render_tabs(theme, this, activation_progress)),
            )
            // Content - fills remaining space
            .child(
                div()
                    .id("response-content-wrapper")
                    .flex_1()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(self.render_tab_content(theme, data, cx)),
            )
    }

    fn render_tabs(
        &self,
        _theme: &gpui_component::theme::ThemeColor,
        this: Entity<ResponseView>,
        activation_progress: f32,
    ) -> impl IntoElement {
        use crate::components::{PanelTab, PanelTabBar};

        PanelTabBar::new()
            .bordered(false)
            .align_end()
            .child(
                PanelTab::new("Body")
                    .active(self.active_tab == ResponseTab::Body)
                    .activation_progress(activation_progress)
                    .on_click({
                        let this = this.clone();
                        move |_event, _window, cx| {
                            this.update(cx, |view, cx| view.set_tab(ResponseTab::Body, cx));
                        }
                    }),
            )
            .child(
                PanelTab::new("Raw")
                    .active(self.active_tab == ResponseTab::Raw)
                    .activation_progress(activation_progress)
                    .on_click({
                        let this = this.clone();
                        move |_event, _window, cx| {
                            this.update(cx, |view, cx| view.set_tab(ResponseTab::Raw, cx));
                        }
                    }),
            )
            .child(
                PanelTab::new("Headers")
                    .active(self.active_tab == ResponseTab::Headers)
                    .activation_progress(activation_progress)
                    .on_click({
                        let this = this.clone();
                        move |_event, _window, cx| {
                            this.update(cx, |view, cx| view.set_tab(ResponseTab::Headers, cx));
                        }
                    }),
            )
    }

    fn render_tab_content(
        &self,
        theme: &gpui_component::theme::ThemeColor,
        data: &ResponseData,
        cx: &Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().clone();
        let this_save = cx.entity().clone();
        let this_wrap = cx.entity().clone();
        let this_search = cx.entity().clone();

        let header_count = data.headers.len() + data.request_headers.len();
        let tab_label = match self.active_tab {
            ResponseTab::Body => "Response Body".to_string(),
            ResponseTab::Raw => "Raw Response".to_string(),
            ResponseTab::Headers => "Headers".to_string(),
        };

        let wrap_lines = self.wrap_lines;
        let large_response_mode = self.active_text_is_virtual();
        let show_editor_tools = self.active_tab != ResponseTab::Headers && !large_response_mode;
        let show_header_count = self.active_tab == ResponseTab::Headers && header_count > 0;

        div()
            .id("response-tab-content")
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .child(
                div()
                    .id("response-tools-bar")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(12.0))
                    .py(px(6.0))
                    .bg(theme.secondary)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_color(theme.muted_foreground)
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(tab_label)
                            .when(show_header_count, |el| {
                                el.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(theme.muted)
                                        .text_color(theme.muted_foreground)
                                        .text_size(px(10.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .child(format!("{header_count}")),
                                )
                            })
                            .when(large_response_mode, |el| {
                                el.child(
                                    div()
                                        .font_weight(gpui::FontWeight::NORMAL)
                                        .text_size(px(10.0))
                                        .child("Large response mode"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .when(show_editor_tools, |el| {
                                el.child(
                                    Button::new("toggle-wrap-lines")
                                        .icon(Icon::new(IconName::TextWrap).size(px(14.0)))
                                        .ghost()
                                        .xsmall()
                                        .tooltip(if wrap_lines {
                                            "Disable word wrap"
                                        } else {
                                            "Enable word wrap"
                                        })
                                        .when(wrap_lines, |btn| btn.selected(true))
                                        .on_click(move |_, window, cx| {
                                            this_wrap.update(cx, |view, cx| {
                                                view.toggle_wrap_lines(window, cx);
                                            });
                                        }),
                                )
                            })
                            .when(show_editor_tools, |el| {
                                el.child(
                                    Button::new("find-in-response")
                                        .icon(Icon::new(IconName::Search).size(px(14.0)))
                                        .ghost()
                                        .xsmall()
                                        .tooltip("Find in response (Cmd+F)")
                                        .on_click(move |_, window, cx| {
                                            this_search.update(cx, |view, cx| {
                                                view.trigger_search(window, cx);
                                            });
                                        }),
                                )
                            })
                            .child(
                                Button::new("copy-response")
                                    .icon(Icon::new(IconName::Copy).size(px(14.0)))
                                    .ghost()
                                    .xsmall()
                                    .tooltip("Copy response")
                                    .on_click(move |_, window, cx| {
                                        this.update(cx, |view, cx| {
                                            view.copy_response(window, cx);
                                        });
                                    }),
                            )
                            .child(
                                Button::new("save-response")
                                    .icon(Icon::new(IconName::FileDown).size(px(14.0)))
                                    .ghost()
                                    .xsmall()
                                    .tooltip("Save to file")
                                    .on_click(move |_, window, cx| {
                                        this_save.update(cx, |view, cx| {
                                            view.save_to_file(window, cx);
                                        });
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .id("response-tab-body")
                    .flex_1()
                    .flex()
                    .flex_col()
                    .min_h(px(0.0))
                    .w_full()
                    .overflow_hidden()
                    .child(match self.active_tab {
                        ResponseTab::Body => {
                            self.render_body_tab(theme, data, cx).into_any_element()
                        }
                        ResponseTab::Raw => self.render_raw_tab(theme, data, cx).into_any_element(),
                        ResponseTab::Headers => {
                            self.render_headers_tab(theme, data, cx).into_any_element()
                        }
                    }),
            )
            .into_any_element()
    }

    fn render_body_tab(
        &self,
        theme: &gpui_component::theme::ThemeColor,
        data: &ResponseData,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let content_type = data.content_category();

        if content_type == ContentCategory::Image {
            // Only render image if we have bytes
            if !data.body_bytes().is_empty() {
                let Some(image) = self
                    .decoded_image
                    .as_ref()
                    .filter(|(hash, _)| *hash == data.body_hash())
                    .map(|(_, image)| image.clone())
                else {
                    return div().into_any_element();
                };

                return div()
                    .id("body-image-container")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .bg(theme.muted)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .p(px(16.0))
                            .child(img(image).max_w_full().object_fit(gpui::ObjectFit::Contain))
                            .child(
                                div()
                                    .pt(px(8.0))
                                    .text_color(theme.muted_foreground)
                                    .text_size(px(11.0))
                                    .child(format!(
                                        "{} • {} bytes",
                                        data.content_type.as_deref().unwrap_or("image"),
                                        data.body_size_bytes
                                    )),
                            ),
                    )
                    .into_any_element();
            } else {
                // No bytes available, show placeholder
                return div()
                    .id("body-image-placeholder")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .bg(theme.muted)
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .text_size(px(12.0))
                            .child(format!(
                                "Image ({}) - {} bytes",
                                data.content_type.as_deref().unwrap_or("unknown"),
                                data.body_size_bytes
                            )),
                    )
                    .into_any_element();
            }
        }

        if content_type == ContentCategory::Audio {
            if !data.body_bytes().is_empty()
                && let Some(ref player) = self.audio_player
            {
                return div()
                    .id("body-audio-container")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(player.clone())
                    .into_any_element();
            }

            return div()
                .id("body-audio-placeholder")
                .flex()
                .flex_col()
                .flex_1()
                .w_full()
                .h_full()
                .items_center()
                .justify_center()
                .bg(theme.muted)
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .text_size(px(12.0))
                        .child(format!(
                            "Audio ({}) - {} bytes",
                            data.content_type.as_deref().unwrap_or("unknown"),
                            data.body_size_bytes
                        )),
                )
                .into_any_element();
        }

        let key = ResponseTextKey {
            body_hash: data.body_hash(),
            category: content_type,
            language: CodeLanguage::from_content_type(data.content_type.as_deref()),
        };
        self.render_prepared_text(
            "body",
            self.body_display
                .as_ref()
                .filter(|display| display.key == key),
            theme,
            cx,
        )
    }

    fn render_raw_tab(
        &self,
        theme: &gpui_component::theme::ThemeColor,
        data: &ResponseData,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let key = ResponseTextKey {
            body_hash: data.body_hash(),
            category: data.content_category(),
            language: CodeLanguage::from_content_type(data.content_type.as_deref()),
        };
        self.render_prepared_text(
            "raw",
            self.raw_display
                .as_ref()
                .filter(|display| display.key == key),
            theme,
            cx,
        )
    }

    fn render_prepared_text(
        &self,
        id_prefix: &'static str,
        prepared: Option<&PreparedTextDisplay>,
        theme: &gpui_component::theme::ThemeColor,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(prepared) = prepared else {
            return div()
                .id(SharedString::from(format!(
                    "{id_prefix}-response-preparing"
                )))
                .flex()
                .flex_col()
                .flex_1()
                .w_full()
                .h_full()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .bg(theme.muted)
                .text_color(theme.muted_foreground)
                .text_size(px(11.0))
                .child(Spinner::new().small())
                .child("Preparing response...")
                .into_any_element();
        };

        match &prepared.display {
            TextDisplay::Editor(editor) => div()
                .id(SharedString::from(format!("{id_prefix}-scroll-container")))
                .flex()
                .flex_col()
                .flex_1()
                .w_full()
                .h_full()
                .overflow_hidden()
                .bg(theme.muted)
                .child(editor.clone())
                .into_any_element(),
            TextDisplay::Virtual(display) => {
                let content = display.content.clone();
                let rows = display.rows.clone();
                let scroll_handle = display.scroll_handle.clone();
                let line_number_color = theme.muted_foreground;
                let text_color = theme.foreground;
                let border_color = theme.border.opacity(0.25);
                let mono_font = cx.theme().mono_font_family.clone();
                let max_line_number = rows.last().map_or(1, |row| row.line_number);
                let gutter_width =
                    px(28.0 + max_line_number.to_string().len() as f32 * 8.0).max(px(58.0));

                div()
                    .id(SharedString::from(format!("{id_prefix}-virtual-container")))
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .h_full()
                    .overflow_hidden()
                    .bg(theme.muted)
                    .child(
                        uniform_list(
                            SharedString::from(format!("{id_prefix}-virtual-list")),
                            rows.len(),
                            move |visible_range, _window, _cx| {
                                visible_range
                                    .map(|index| {
                                        let row = &rows[index];
                                        let text = content[row.byte_range.clone()].to_string();
                                        let line_number = if row.continuation {
                                            String::new()
                                        } else {
                                            row.line_number.to_string()
                                        };

                                        div()
                                            .id(ElementId::from(SharedString::from(format!(
                                                "{id_prefix}-virtual-row-{index}"
                                            ))))
                                            .flex()
                                            .items_center()
                                            .w(VIRTUAL_TEXT_ROW_WIDTH)
                                            .min_w(VIRTUAL_TEXT_ROW_WIDTH)
                                            .h(VIRTUAL_TEXT_ROW_HEIGHT)
                                            .border_b_1()
                                            .border_color(border_color)
                                            .font_family(mono_font.clone())
                                            .text_size(px(12.0))
                                            .whitespace_nowrap()
                                            .child(
                                                div()
                                                    .w(gutter_width)
                                                    .min_w(gutter_width)
                                                    .pr(px(10.0))
                                                    .text_align(gpui::TextAlign::Right)
                                                    .text_color(line_number_color)
                                                    .child(line_number),
                                            )
                                            .child(
                                                div().flex_1().text_color(text_color).child(text),
                                            )
                                    })
                                    .collect()
                            },
                        )
                        .flex_1()
                        .with_horizontal_sizing_behavior(
                            ListHorizontalSizingBehavior::Unconstrained,
                        )
                        .track_scroll(&scroll_handle),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom(px(8.0))
                            .w(px(8.0))
                            .child(Scrollbar::vertical(&scroll_handle)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right(px(8.0))
                            .bottom_0()
                            .h(px(8.0))
                            .child(Scrollbar::horizontal(&scroll_handle)),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_headers_tab(
        &self,
        theme: &gpui_component::theme::ThemeColor,
        data: &ResponseData,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let mut response_headers: Vec<(String, String)> = data
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        response_headers.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));

        let mut request_headers: Vec<(String, String)> = data
            .request_headers
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        request_headers.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));

        if response_headers.is_empty() && request_headers.is_empty() {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .flex_1()
                .w_full()
                .text_color(theme.muted_foreground)
                .text_size(px(12.0))
                .child("No headers")
                .into_any_element();
        }

        let mono_font = cx.theme().mono_font_family.clone();

        // Useful summary fields for the top Info card
        let mut info_rows: Vec<(String, String)> = Vec::new();
        if !data.request_url.is_empty() {
            info_rows.push(("Request URL".into(), data.request_url.clone()));
        }
        let content_type = data
            .content_type
            .clone()
            .or_else(|| header_value_ci(&response_headers, "content-type"));
        if let Some(ct) = content_type {
            info_rows.push(("Content-Type".into(), ct));
        }
        info_rows.push(("Size".into(), data.formatted_size()));
        if let Some(server) = header_value_ci(&response_headers, "server") {
            info_rows.push(("Server".into(), server));
        }
        if let Some(date) = header_value_ci(&response_headers, "date") {
            info_rows.push(("Date".into(), date));
        }
        if let Some(cache) = header_value_ci(&response_headers, "cache-control") {
            info_rows.push(("Cache".into(), cache));
        }

        // Bucket response headers into categories
        let mut groups: Vec<(HeaderCategory, Vec<(String, String)>)> = HeaderCategory::all()
            .into_iter()
            .map(|cat| (cat, Vec::new()))
            .collect();
        for (key, value) in response_headers {
            let cat = classify_header(&key);
            if let Some((_, bucket)) = groups.iter_mut().find(|(c, _)| *c == cat) {
                bucket.push((key, value));
            }
        }

        let mut content = div()
            .id("headers-scroll-content")
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(12.0))
            .w_full();

        if !info_rows.is_empty() {
            content = content.child(
                self.render_header_section("info", "Info", None, &info_rows, theme, &mono_font),
            );
        }

        if !request_headers.is_empty() {
            let count = request_headers.len();
            content = content.child(self.render_header_section(
                "request",
                "Request Headers",
                Some(count),
                &request_headers,
                theme,
                &mono_font,
            ));
        }

        for (category, rows) in groups {
            if rows.is_empty() {
                continue;
            }
            let count = rows.len();
            // Prefix response groups so they read as response-side categories
            let title = match category {
                HeaderCategory::General => "Response · General",
                HeaderCategory::Cache => "Response · Cache",
                HeaderCategory::Cors => "Response · CORS",
                HeaderCategory::Security => "Response · Security",
                HeaderCategory::Other => "Response · Other",
            };
            content = content.child(self.render_header_section(
                &format!("response-{}", category.label().to_ascii_lowercase()),
                title,
                Some(count),
                &rows,
                theme,
                &mono_font,
            ));
        }

        // Absolute fill so the scroll region is height-constrained inside flex layouts
        div()
            .id("headers-container")
            .relative()
            .flex_1()
            .w_full()
            .h_full()
            .overflow_hidden()
            .bg(theme.background)
            .child(
                div()
                    .id("headers-scroll")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .child(content),
            )
            .into_any_element()
    }

    fn render_header_section(
        &self,
        id: &str,
        title: &str,
        count: Option<usize>,
        rows: &[(String, String)],
        theme: &gpui_component::theme::ThemeColor,
        mono_font: &SharedString,
    ) -> impl IntoElement {
        let card_border = theme.border.opacity(0.65);
        let badge_bg = theme.muted;
        let muted = theme.muted_foreground;
        let title_color = theme.foreground;
        // All keys use teal for a consistent look across Info / Request / Response
        let key_color = theme.primary;
        let value_color = theme.foreground;
        let divider = theme.border.opacity(0.4);
        let hover_bg = theme.secondary.opacity(0.55);

        let mut section = div()
            .id(SharedString::from(format!("header-section-{id}")))
            .flex()
            .flex_col()
            .w_full()
            .rounded(px(8.0))
            .border_1()
            .border_dashed()
            .border_color(card_border)
            .bg(theme.secondary.opacity(0.35))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(14.0))
                    .pt(px(10.0))
                    .pb(px(6.0))
                    .child(
                        div()
                            .text_color(title_color)
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(title.to_string()),
                    )
                    .when_some(count, |el, n| {
                        el.child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded_full()
                                .bg(badge_bg)
                                .text_color(muted)
                                .text_size(px(10.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child(format!("{n}")),
                        )
                    }),
            );

        let total = rows.len();
        for (idx, (key, value)) in rows.iter().enumerate() {
            let is_last = idx + 1 == total;
            let value_for_copy = value.clone();
            let row_id = format!("header-row-{id}-{idx}");
            let copy_id = format!("copy-header-{id}-{idx}");
            let group_name = format!("header-row-{id}-{idx}");

            section = section.child(
                div()
                    .id(SharedString::from(row_id))
                    .group(SharedString::from(group_name.clone()))
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_start()
                    .px(px(14.0))
                    .py(px(8.0))
                    .gap(px(16.0))
                    .when(!is_last, |el| el.border_b_1().border_color(divider))
                    .hover(move |s| s.bg(hover_bg))
                    // Key — teal, wraps if needed
                    .child(
                        div()
                            .w(px(160.0))
                            .min_w(px(120.0))
                            .max_w(px(220.0))
                            .pt(px(1.0))
                            .font_family(mono_font.clone())
                            .text_color(key_color)
                            .text_size(px(12.0))
                            .whitespace_normal()
                            .child(key.clone()),
                    )
                    // Value — full text, multiline wrap (no truncation)
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(mono_font.clone())
                                    .text_color(value_color)
                                    .text_size(px(12.0))
                                    .whitespace_normal()
                                    .child(value.clone()),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{copy_id}-wrap")))
                                    .flex_shrink_0()
                                    .invisible()
                                    .group_hover(SharedString::from(group_name), |s| s.visible())
                                    .child(
                                        Button::new(SharedString::from(copy_id))
                                            .icon(Icon::new(IconName::Copy).size(px(13.0)))
                                            .ghost()
                                            .xsmall()
                                            .rounded(px(4.0))
                                            .cursor_pointer()
                                            .tooltip("Copy value")
                                            .on_click(move |_event, window, cx| {
                                                cx.write_to_clipboard(
                                                    gpui::ClipboardItem::new_string(
                                                        value_for_copy.clone(),
                                                    ),
                                                );
                                                window.push_notification(
                                                    (
                                                        NotificationType::Success,
                                                        "Copied to clipboard",
                                                    ),
                                                    cx,
                                                );
                                            }),
                                    ),
                            ),
                    ),
            );
        }

        // Bottom padding so last row isn't flush against the card edge
        section.child(div().h(px(4.0)))
    }
}
