//! Full WebSocket request panel: URL bar, config tabs, status, timeline, composer.

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, IntoElement, Render, SharedString, Styled,
    UniformListScrollHandle, Window, div, px,
};
use gpui_component::ActiveTheme;
use gpui_component::Icon;
use gpui_component::Sizable;
use gpui_component::WindowExt;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputState};
use gpui_component::notification::NotificationType;
use gpui_component::resizable::{ResizableState, resizable_panel, v_resizable};
use tokio::sync::mpsc;

use crate::completion::{
    CompletionContext, CompletionEngine, CompletionInput, configure_completion,
};
use crate::components::{
    AuthConfig, AuthEditor, AuthType, ComposerPayload, HeaderEditor, PanelTab, PanelTabBar,
    ParamsEditor, QueryParam, WebSocketComposer, WebSocketComposerEvent, WebSocketMessageList,
    WebSocketStatusBar,
};
use crate::entities::{
    AuthConfigData, AuthTypeData, EnvironmentsEntity, Header, HistoryEntity, QueryParamData,
    WebSocketConnectionState, WebSocketHistoryResult, WebSocketRequestData, WebSocketSessionState,
    append_query_params, parse_subprotocols, validate_ws_url,
};
use crate::icons::IconName;
use crate::motion::{self, TabTransition};
use crate::websocket::{WebSocketClient, WebSocketConnectConfig, WebSocketEvent, WebSocketSession};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum WebSocketTab {
    #[default]
    Messages,
    Params,
    Headers,
    Auth,
    Settings,
}

struct ResolvedWebSocketRequest {
    url: String,
    headers: Vec<Header>,
    params: Vec<QueryParamData>,
    auth: AuthConfigData,
    subprotocols: Vec<String>,
}

pub struct WebSocketView {
    request: WebSocketRequestData,
    url_input: Option<Entity<InputState>>,
    subprotocol_input: Option<Entity<InputState>>,
    active_tab: WebSocketTab,
    tab_transition: TabTransition,
    params_editor: Option<Entity<ParamsEditor>>,
    header_editor: Option<Entity<HeaderEditor>>,
    auth_editor: Option<Entity<AuthEditor>>,
    composer: Entity<WebSocketComposer>,
    session: WebSocketSessionState,
    connection: Option<WebSocketSession>,
    message_scroll: UniformListScrollHandle,
    message_composer_split: Entity<ResizableState>,
    focus_handle: FocusHandle,
    completion_engine: CompletionEngine,
    environments: Entity<EnvironmentsEntity>,
    history: Entity<HistoryEntity>,
    collection_id: Option<uuid::Uuid>,
    pending_history_request: Option<(u64, WebSocketRequestData)>,
    active_history_entry: Option<(u64, uuid::Uuid)>,
    history_start_sequence: u64,
    history_unsaved_messages: usize,
    last_error_banner: Option<String>,
    pending_composer_flush: bool,
}

impl WebSocketView {
    pub fn new(
        request: WebSocketRequestData,
        environments: Entity<EnvironmentsEntity>,
        history: Entity<HistoryEntity>,
        collection_id: Option<uuid::Uuid>,
        completion_engine: CompletionEngine,
        initial_history: Option<WebSocketHistoryResult>,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| WebSocketComposer::new(Some(completion_engine.clone()), cx));
        let message_composer_split = cx.new(|_| ResizableState::default());
        cx.subscribe(&composer, |this, _composer, event, cx| {
            if matches!(event, WebSocketComposerEvent::SendRequested) {
                // Flush is done on next render with window access.
                this.pending_composer_flush = true;
                cx.notify();
            }
        })
        .detach();
        let mut session = WebSocketSessionState::default();
        if let Some(result) = initial_history.as_ref() {
            session.restore_history(result);
        }
        Self {
            request,
            url_input: None,
            subprotocol_input: None,
            active_tab: WebSocketTab::Messages,
            tab_transition: TabTransition::default(),
            params_editor: None,
            header_editor: None,
            auth_editor: None,
            composer,
            session,
            connection: None,
            message_scroll: UniformListScrollHandle::new(),
            message_composer_split,
            focus_handle: cx.focus_handle(),
            completion_engine,
            environments,
            history,
            collection_id,
            pending_history_request: None,
            active_history_entry: None,
            history_start_sequence: 1,
            history_unsaved_messages: 0,
            last_error_banner: None,
            pending_composer_flush: false,
        }
    }

    pub fn connection_state(&self) -> WebSocketConnectionState {
        self.session.connection_state
    }

    fn set_tab(&mut self, tab: WebSocketTab, cx: &mut Context<Self>) {
        if self.active_tab == tab {
            return;
        }
        self.active_tab = tab;
        self.tab_transition.restart();
        cx.notify();
    }

    pub fn current_url(&self, cx: &App) -> String {
        self.url_input
            .as_ref()
            .map(|input| input.read(cx).text().to_string())
            .unwrap_or_else(|| self.request.url.clone())
    }

    pub fn display_name(&self, cx: &App) -> String {
        let mut request = self.request.clone();
        request.url = self.current_url(cx);
        request.display_name()
    }

    pub fn focus_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_url_input(window, cx);
        if let Some(input) = self.url_input.as_ref() {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
    }

    /// Snapshot current editor state into the persisted request config.
    pub fn snapshot_request(&mut self, cx: &App) -> WebSocketRequestData {
        if let Some(url) = &self.url_input {
            self.request.url = url.read(cx).text().to_string();
        }
        if let Some(params) = &self.params_editor {
            self.request.params = params
                .read(cx)
                .get_params(cx)
                .into_iter()
                .map(|p: QueryParam| QueryParamData {
                    key: p.key,
                    value: p.value,
                    enabled: p.enabled,
                })
                .collect();
        }
        if let Some(headers) = &self.header_editor {
            self.request.headers = headers.read(cx).get_headers(cx);
        }
        if let Some(auth) = &self.auth_editor {
            self.request.auth = auth_config_to_data(&auth.read(cx).get_config(cx));
        }
        if let Some(sub) = &self.subprotocol_input {
            self.request.subprotocols =
                crate::entities::parse_subprotocols(&sub.read(cx).text().to_string());
        }
        self.request.clone()
    }

    pub fn primary_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.session.connection_state {
            WebSocketConnectionState::Disconnected => self.connect(window, cx),
            WebSocketConnectionState::Connecting => self.cancel_connect(cx),
            WebSocketConnectionState::Connected | WebSocketConnectionState::Closing => {
                self.disconnect(cx)
            }
        }
    }

    pub fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.session.connection_state.can_connect() {
            return;
        }

        let request = self.snapshot_request(cx);
        let base_url = request.url.trim().to_string();
        if let Err(err) = validate_ws_url(&base_url) {
            self.last_error_banner = Some(err.clone());
            window.push_notification((NotificationType::Warning, SharedString::from(err)), cx);
            cx.notify();
            return;
        }

        // Resolve environment variables just-in-time (never persist resolved secrets).
        let resolved = match self.resolve_for_connect(&request, cx) {
            Ok(v) => v,
            Err(err) => {
                self.last_error_banner = Some(err.clone());
                window.push_notification((NotificationType::Error, SharedString::from(err)), cx);
                cx.notify();
                return;
            }
        };

        let generation = self.session.begin_connect();
        self.pending_history_request = Some((generation, request.clone()));
        self.active_history_entry = None;
        self.history_start_sequence = self.session.next_sequence;
        self.history_unsaved_messages = 0;
        self.last_error_banner = None;
        // Drop any previous session.
        if let Some(mut old) = self.connection.take() {
            old.abort();
        }

        let config = WebSocketConnectConfig {
            url: resolved.url,
            headers: resolved.headers,
            params: resolved.params,
            auth: resolved.auth,
            subprotocols: resolved.subprotocols,
            generation,
            ..Default::default()
        };

        let (session, event_rx) = WebSocketClient::connect(config);
        self.connection = Some(session);
        self.composer.update(cx, |c, cx| c.set_can_send(false, cx));
        self.spawn_event_loop(generation, event_rx, cx);
        cx.notify();
    }

    fn resolve_for_connect(
        &self,
        request: &WebSocketRequestData,
        cx: &App,
    ) -> Result<ResolvedWebSocketRequest, String> {
        let env = self.environments.read(cx);
        let url = env
            .resolve_value(self.collection_id, &request.url)
            .map_err(|e| e.user_message())?;
        let headers = env
            .resolve_headers(self.collection_id, &request.headers)
            .map_err(|e| e.user_message())?;

        let mut params = Vec::new();
        for p in &request.params {
            let key = env
                .resolve_value(self.collection_id, &p.key)
                .map_err(|e| e.user_message())?;
            let value = env
                .resolve_value(self.collection_id, &p.value)
                .map_err(|e| e.user_message())?;
            params.push(QueryParamData {
                key,
                value,
                enabled: p.enabled,
            });
        }

        let auth = resolve_auth(&env, self.collection_id, &request.auth)?;
        let subprotocols = resolve_subprotocol_templates(&request.subprotocols, |protocol| {
            env.resolve_value(self.collection_id, protocol)
                .map_err(|e| e.user_message())
        })?;
        // Build full URL for validation display (transport also appends params).
        let _full = append_query_params(url.trim(), &params);
        Ok(ResolvedWebSocketRequest {
            url,
            headers,
            params,
            auth,
            subprotocols,
        })
    }

    fn spawn_event_loop(
        &self,
        generation: u64,
        mut event_rx: mpsc::Receiver<WebSocketEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |view, cx| {
            while let Some(event) = event_rx.recv().await {
                let should_continue = cx.update(|app| {
                    view.update(app, |this, cx| {
                        if !this.session.is_current_generation(generation) {
                            return false;
                        }
                        this.handle_event(event, cx);
                        true
                    })
                    .unwrap_or(false)
                });
                // `AsyncApp::update` yields the closure result directly in this GPUI version.
                if !should_continue {
                    break;
                }
            }
        })
        .detach();
    }

    fn handle_event(&mut self, event: WebSocketEvent, cx: &mut Context<Self>) {
        let generation = self.session.generation;
        let message_count_before = self.session.messages.len();
        let should_scroll = matches!(
            event,
            WebSocketEvent::Connected(_)
                | WebSocketEvent::Sent(_)
                | WebSocketEvent::Message(_)
                | WebSocketEvent::Pong(_)
                | WebSocketEvent::Closed(_)
                | WebSocketEvent::Error(_)
        );
        let was_near_bottom = if message_count_before == 0 || !self.message_scroll.is_scrollable() {
            true
        } else {
            self.message_scroll
                .0
                .borrow()
                .base_handle
                .bottom_item()
                .saturating_add(2)
                >= message_count_before
        };
        match event {
            WebSocketEvent::Connected(meta) => {
                let mut result = WebSocketHistoryResult::connected(&meta);
                self.session.on_connected(generation, meta);
                self.copy_current_transcript(&mut result);
                self.record_history(generation, result, cx);
                self.set_tab(WebSocketTab::Messages, cx);
                self.composer.update(cx, |c, cx| c.set_can_send(true, cx));
            }
            WebSocketEvent::Sent(payload) => {
                self.session.on_sent(generation, payload);
                self.append_latest_history_message(false, cx);
            }
            WebSocketEvent::Message(payload) => {
                self.session.on_message(generation, payload);
                self.append_latest_history_message(false, cx);
            }
            WebSocketEvent::Pong(data) => {
                self.session.on_pong(generation, data);
                self.append_latest_history_message(false, cx);
            }
            WebSocketEvent::Closed(meta) => {
                self.session.on_closed(generation, meta);
                self.append_latest_history_message(true, cx);
                self.connection = None;
                self.composer.update(cx, |c, cx| c.set_can_send(false, cx));
            }
            WebSocketEvent::Error(err) => {
                if err.kind == crate::websocket::WebSocketErrorKind::Cancelled {
                    self.discard_pending_history(generation);
                    self.session.on_cancelled(generation);
                } else {
                    let is_connect_failure = self
                        .pending_history_request
                        .as_ref()
                        .is_some_and(|(pending_generation, _)| *pending_generation == generation);
                    self.session.on_error(generation, err.message.clone());
                    if is_connect_failure {
                        let mut result = WebSocketHistoryResult::failed(err.message.clone());
                        self.copy_current_transcript(&mut result);
                        self.record_history(generation, result, cx);
                    } else {
                        self.append_latest_history_message(true, cx);
                    }
                    self.last_error_banner = Some(err.message);
                }
                self.connection = None;
                self.composer.update(cx, |c, cx| c.set_can_send(false, cx));
            }
        }
        if should_scroll && was_near_bottom {
            self.message_scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    pub fn cancel_connect(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &self.connection {
            let _ = session.disconnect();
        }
        // Advance generation so late connect results are ignored.
        let generation = self.session.generation;
        self.discard_pending_history(generation);
        self.session.on_cancelled(generation);
        self.session.generation = self.session.generation.wrapping_add(1);
        if let Some(mut session) = self.connection.take() {
            session.abort();
        }
        self.composer.update(cx, |c, cx| c.set_can_send(false, cx));
        cx.notify();
    }

    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        let generation = self.session.generation;
        self.session.on_closing(generation);
        let disconnect_result = self
            .connection
            .as_ref()
            .map(WebSocketSession::disconnect)
            .unwrap_or_else(|| {
                Err(crate::websocket::WebSocketError::connection(
                    "Session ended",
                ))
            });
        if let Err(error) = disconnect_result {
            if let Some(mut session) = self.connection.take() {
                session.abort();
            }
            self.session.on_error(generation, error.message);
            self.composer
                .update(cx, |composer, cx| composer.set_can_send(false, cx));
        }
        cx.notify();
    }

    pub fn clear_messages(&mut self, cx: &mut Context<Self>) {
        self.session.clear_messages();
        if let Some((_, entry_id)) = self.active_history_entry {
            self.history.update(cx, |history, cx| {
                history.clear_websocket_messages(entry_id, cx);
            });
            self.history_unsaved_messages = 0;
        }
        cx.notify();
    }

    fn record_history(
        &mut self,
        generation: u64,
        result: WebSocketHistoryResult,
        cx: &mut Context<Self>,
    ) {
        let Some((pending_generation, _)) = self.pending_history_request.as_ref() else {
            return;
        };
        if *pending_generation != generation {
            return;
        }
        let Some((_, request)) = self.pending_history_request.take() else {
            return;
        };
        let entry_id = self.history.update(cx, |history, cx| {
            history.add_websocket_entry(request, result, cx)
        });
        self.active_history_entry = Some((generation, entry_id));
        self.history_unsaved_messages = 0;
    }

    fn copy_current_transcript(&self, result: &mut WebSocketHistoryResult) {
        for message in self
            .session
            .messages
            .iter()
            .filter(|message| message.sequence >= self.history_start_sequence)
        {
            result.append_message(message);
        }
    }

    fn append_latest_history_message(&mut self, terminal: bool, cx: &mut Context<Self>) {
        let Some((generation, entry_id)) = self.active_history_entry else {
            return;
        };
        if generation != self.session.generation {
            return;
        }
        let Some(message) = self.session.messages.back().cloned() else {
            return;
        };
        if message.sequence < self.history_start_sequence {
            return;
        }

        let persist = terminal || self.history_unsaved_messages >= 9;
        let appended = self.history.update(cx, |history, cx| {
            history.append_websocket_message(entry_id, &message, persist, cx)
        });
        if persist {
            self.history_unsaved_messages = 0;
        } else if appended {
            self.history_unsaved_messages += 1;
        }
    }

    fn flush_history(&mut self, cx: &mut Context<Self>) {
        if self.history_unsaved_messages == 0 {
            return;
        }
        let Some((_, entry_id)) = self.active_history_entry else {
            return;
        };
        self.history.update(cx, |history, cx| {
            history.persist_websocket_entry(entry_id, cx);
        });
        self.history_unsaved_messages = 0;
    }

    fn discard_pending_history(&mut self, generation: u64) {
        if self
            .pending_history_request
            .as_ref()
            .is_some_and(|(pending_generation, _)| *pending_generation == generation)
        {
            self.pending_history_request = None;
        }
    }

    pub fn send_from_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.queue_send(cx));
        self.flush_composer(window, cx);
    }

    fn flush_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(payload) = self.composer.update(cx, |c, _| c.take_pending_send()) else {
            return;
        };

        if !self.session.connection_state.can_send() {
            return;
        }

        match payload {
            ComposerPayload::Invalid(err) => {
                window.push_notification((NotificationType::Warning, SharedString::from(err)), cx);
            }
            ComposerPayload::Text(text) => {
                let resolved = self
                    .environments
                    .read(cx)
                    .resolve_value(self.collection_id, &text)
                    .map_err(|e| e.user_message());
                match resolved {
                    Ok(resolved_text) => {
                        if let Some(session) = &self.connection {
                            match session.send_text(resolved_text) {
                                Ok(()) => self.composer.update(cx, |composer, cx| {
                                    composer.mark_send_accepted(window, cx);
                                }),
                                Err(err) => window.push_notification(
                                    (NotificationType::Error, SharedString::from(err.message)),
                                    cx,
                                ),
                            }
                        }
                    }
                    Err(err) => {
                        window.push_notification(
                            (NotificationType::Error, SharedString::from(err)),
                            cx,
                        );
                    }
                }
            }
            ComposerPayload::Binary(bytes) => {
                if let Some(session) = &self.connection {
                    match session.send_binary(bytes) {
                        Ok(()) => self.composer.update(cx, |composer, cx| {
                            composer.mark_send_accepted(window, cx);
                        }),
                        Err(err) => window.push_notification(
                            (NotificationType::Error, SharedString::from(err.message)),
                            cx,
                        ),
                    }
                }
            }
        }
    }

    pub fn terminate(&mut self, cx: &mut Context<Self>) {
        self.flush_history(cx);
        self.abort_connection();
    }

    fn abort_connection(&mut self) {
        if let Some(mut session) = self.connection.take() {
            session.abort();
        }
    }

    fn ensure_url_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.url_input.is_none() {
            let completion_engine = self.completion_engine.clone();
            let url = self.request.url.clone();
            self.url_input = Some(cx.new(|cx| {
                configure_completion(
                    InputState::new(window, cx)
                        .placeholder("ws://localhost:9001/socket")
                        .default_value(&url),
                    Some(&completion_engine),
                    CompletionContext::Url,
                )
            }));
        }
    }

    fn ensure_config_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let completion_engine = self.completion_engine.clone();
        if self.params_editor.is_none() {
            let params = self.request.params.clone();
            self.params_editor = Some(cx.new(|cx| {
                let mut editor = ParamsEditor::new(Some(completion_engine.clone()), cx);
                if !params.is_empty() {
                    let list: Vec<(String, String, bool)> = params
                        .iter()
                        .map(|p| (p.key.clone(), p.value.clone(), p.enabled))
                        .collect();
                    editor.set_params(&list, window, cx);
                }
                editor
            }));
        }
        if self.header_editor.is_none() {
            let headers = self.request.headers.clone();
            self.header_editor = Some(cx.new(|cx| {
                HeaderEditor::new_standalone(headers, Some(completion_engine.clone()), cx)
            }));
        }
        if self.auth_editor.is_none() {
            let auth = auth_data_to_config(&self.request.auth);
            self.auth_editor = Some(cx.new(|cx| {
                let mut editor = AuthEditor::new(window, Some(completion_engine.clone()), cx);
                editor.load_config(&auth, window, cx);
                editor
            }));
        }
        if self.subprotocol_input.is_none() {
            let value = self.request.subprotocols.join(", ");
            self.subprotocol_input = Some(cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("graphql-ws, chat")
                    .default_value(&value)
            }));
        }
    }
}

impl Drop for WebSocketView {
    fn drop(&mut self) {
        self.abort_connection();
    }
}

impl Focusable for WebSocketView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for WebSocketView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_url_input(window, cx);
        self.ensure_config_editors(window, cx);

        if self.pending_composer_flush {
            self.pending_composer_flush = false;
            self.flush_composer(window, cx);
        }

        let reduced_motion = motion::reduced_motion(cx);
        let tab_transition_progress = self.tab_transition.progress(reduced_motion);
        if self.tab_transition.active(reduced_motion) {
            window.request_animation_frame();
        }
        let theme = cx.theme();
        let state = self.session.connection_state;
        let this = cx.entity().clone();
        let this_connect = this.clone();
        let this_clear = this.clone();
        let has_messages = !self.session.messages.is_empty();
        let active_tab = self.active_tab;

        let tab_content = match active_tab {
            WebSocketTab::Messages => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(34.0))
                        .px(px(12.0))
                        .flex_shrink_0()
                        .bg(theme.secondary)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(WebSocketStatusBar::new(&self.session))
                        .when(has_messages, |el| {
                            el.child(
                                Button::new("ws-clear")
                                    .ghost()
                                    .xsmall()
                                    .label("Clear")
                                    .icon(Icon::new(IconName::Trash).size(px(12.0)))
                                    .tooltip("Clear message timeline")
                                    .on_click(move |_, _window, cx| {
                                        this_clear.update(cx, |view, cx| view.clear_messages(cx));
                                    }),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .child(
                            v_resizable("websocket-message-composer-split")
                                .with_state(&self.message_composer_split)
                                .child(
                                    resizable_panel()
                                        .size_range(px(120.0)..gpui::Pixels::MAX)
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .size_full()
                                                .overflow_hidden()
                                                .child(WebSocketMessageList::new(
                                                    self.session.messages.clone(),
                                                    self.message_scroll.clone(),
                                                )),
                                        ),
                                )
                                .child(
                                    resizable_panel()
                                        .size(px(178.0))
                                        .size_range(px(110.0)..px(420.0))
                                        .child(self.composer.clone()),
                                ),
                        ),
                )
                .into_any_element(),
            WebSocketTab::Params => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .when_some(self.params_editor.as_ref(), |el, editor| {
                    el.child(editor.clone())
                })
                .into_any_element(),
            WebSocketTab::Headers => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .when_some(self.header_editor.as_ref(), |el, editor| {
                    el.child(editor.clone())
                })
                .into_any_element(),
            WebSocketTab::Auth => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .when_some(self.auth_editor.as_ref(), |el, editor| {
                    el.child(editor.clone())
                })
                .into_any_element(),
            WebSocketTab::Settings => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .p(px(16.0))
                .child(
                    div()
                        .w_full()
                        .max_w(px(680.0))
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child("WebSocket subprotocols"),
                        )
                        .child(
                            div()
                                .h(px(36.0))
                                .px(px(9.0))
                                .bg(theme.muted)
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .when_some(self.subprotocol_input.as_ref(), |el, input| {
                                    el.child(Input::new(input).appearance(false).size_full())
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(9.0))
                                .text_color(theme.muted_foreground)
                                .child("Comma-separated, for example: graphql-ws, chat"),
                        ),
                )
                .into_any_element(),
        };

        div()
            .id("websocket-view")
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(theme.background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .items_center()
                            .h(px(36.0))
                            .px(px(4.0))
                            .bg(theme.muted)
                            .rounded(px(6.0))
                            .child(
                                div()
                                    .px(px(10.0))
                                    .text_size(px(10.0))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme.primary)
                                    .child("WS"),
                            )
                            .child(div().w(px(1.0)).h(px(18.0)).bg(theme.border))
                            .child(div().flex_1().px(px(8.0)).when_some(
                                self.url_input.as_ref(),
                                |el, input| {
                                    el.child(CompletionInput::new(
                                        input,
                                        Input::new(input).appearance(false).size_full(),
                                    ))
                                },
                            )),
                    )
                    .child({
                        let button = Button::new("ws-connect")
                            .w(px(104.0))
                            .label(state.button_label())
                            .on_click(move |_, window, cx| {
                                this_connect.update(cx, |view, cx| {
                                    view.primary_action(window, cx);
                                });
                            });
                        match state {
                            WebSocketConnectionState::Disconnected => button.primary(),
                            WebSocketConnectionState::Connecting => button.danger(),
                            WebSocketConnectionState::Connected
                            | WebSocketConnectionState::Closing => button,
                        }
                    }),
            )
            .when_some(self.last_error_banner.clone(), |el, error| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .mx(px(12.0))
                        .mb(px(8.0))
                        .px(px(9.0))
                        .py(px(6.0))
                        .rounded(px(5.0))
                        .bg(theme.danger.opacity(0.1))
                        .border_1()
                        .border_color(theme.danger.opacity(0.35))
                        .text_color(theme.danger)
                        .child(Icon::new(IconName::TriangleAlert).size(px(13.0)))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(10.0))
                                .child(error),
                        ),
                )
            })
            .child(
                PanelTabBar::new()
                    .child({
                        let this = this.clone();
                        PanelTab::new("Messages")
                            .active(active_tab == WebSocketTab::Messages)
                            .activation_progress(tab_transition_progress)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |view, cx| {
                                    view.set_tab(WebSocketTab::Messages, cx);
                                });
                            })
                    })
                    .child({
                        let this = this.clone();
                        PanelTab::new("Params")
                            .active(active_tab == WebSocketTab::Params)
                            .activation_progress(tab_transition_progress)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |view, cx| {
                                    view.set_tab(WebSocketTab::Params, cx);
                                });
                            })
                    })
                    .child({
                        let this = this.clone();
                        PanelTab::new("Headers")
                            .active(active_tab == WebSocketTab::Headers)
                            .activation_progress(tab_transition_progress)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |view, cx| {
                                    view.set_tab(WebSocketTab::Headers, cx);
                                });
                            })
                    })
                    .child({
                        let this = this.clone();
                        PanelTab::new("Auth")
                            .active(active_tab == WebSocketTab::Auth)
                            .activation_progress(tab_transition_progress)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |view, cx| {
                                    view.set_tab(WebSocketTab::Auth, cx);
                                });
                            })
                    })
                    .child({
                        let this = this.clone();
                        PanelTab::new("Settings")
                            .active(active_tab == WebSocketTab::Settings)
                            .activation_progress(tab_transition_progress)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |view, cx| {
                                    view.set_tab(WebSocketTab::Settings, cx);
                                });
                            })
                    }),
            )
            .child(tab_content)
    }
}

fn auth_config_to_data(config: &AuthConfig) -> AuthConfigData {
    AuthConfigData {
        auth_type: match config.auth_type {
            AuthType::None => AuthTypeData::None,
            AuthType::Basic => AuthTypeData::Basic,
            AuthType::Bearer => AuthTypeData::Bearer,
            AuthType::ApiKey => AuthTypeData::ApiKey,
        },
        username: config.username.clone(),
        password: config.password.clone(),
        token: config.token.clone(),
        api_key_name: config.api_key_name.clone(),
        api_key_value: config.api_key_value.clone(),
        api_key_in_header: config.api_key_in_header,
    }
}

fn auth_data_to_config(data: &AuthConfigData) -> AuthConfig {
    AuthConfig {
        auth_type: match data.auth_type {
            AuthTypeData::None => AuthType::None,
            AuthTypeData::Basic => AuthType::Basic,
            AuthTypeData::Bearer => AuthType::Bearer,
            AuthTypeData::ApiKey => AuthType::ApiKey,
        },
        username: data.username.clone(),
        password: data.password.clone(),
        token: data.token.clone(),
        api_key_name: data.api_key_name.clone(),
        api_key_value: data.api_key_value.clone(),
        api_key_in_header: data.api_key_in_header,
    }
}

fn resolve_auth(
    env: &EnvironmentsEntity,
    collection_id: Option<uuid::Uuid>,
    auth: &AuthConfigData,
) -> Result<AuthConfigData, String> {
    Ok(AuthConfigData {
        auth_type: auth.auth_type,
        username: env
            .resolve_value(collection_id, &auth.username)
            .map_err(|e| e.user_message())?,
        password: env
            .resolve_value(collection_id, &auth.password)
            .map_err(|e| e.user_message())?,
        token: env
            .resolve_value(collection_id, &auth.token)
            .map_err(|e| e.user_message())?,
        api_key_name: env
            .resolve_value(collection_id, &auth.api_key_name)
            .map_err(|e| e.user_message())?,
        api_key_value: env
            .resolve_value(collection_id, &auth.api_key_value)
            .map_err(|e| e.user_message())?,
        api_key_in_header: auth.api_key_in_header,
    })
}

fn resolve_subprotocol_templates<E>(
    templates: &[String],
    mut resolve: impl FnMut(&str) -> Result<String, E>,
) -> Result<Vec<String>, E> {
    let resolved = templates
        .iter()
        .map(|template| resolve(template))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(parse_subprotocols(&resolved.join(",")))
}

#[cfg(test)]
mod tests {
    use super::resolve_subprotocol_templates;

    #[test]
    fn resolves_subprotocol_templates_before_parsing() {
        let templates = vec!["{{ws_protocols}}".to_string(), "chat".to_string()];

        let protocols = resolve_subprotocol_templates(&templates, |template| match template {
            "{{ws_protocols}}" => Ok::<_, String>("graphql-ws, chat".to_string()),
            value => Ok(value.to_string()),
        })
        .expect("subprotocol templates should resolve");

        assert_eq!(protocols, vec!["graphql-ws", "chat"]);
    }

    #[test]
    fn rejects_unresolved_subprotocol_templates() {
        let templates = vec!["{{missing_protocol}}".to_string()];

        let error = resolve_subprotocol_templates(&templates, |_| {
            Err::<String, _>("Unresolved variable: missing_protocol".to_string())
        })
        .expect_err("resolution errors must be returned before transport validation");

        assert_eq!(error, "Unresolved variable: missing_protocol");
    }
}
