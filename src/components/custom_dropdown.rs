use gpui::prelude::*;
use gpui::{
    App, Corner, Entity, IntoElement, SharedString, Styled, Window, anchored, deferred, div, px,
};
use gpui_component::ActiveTheme;

use crate::entities::HttpMethod;
use crate::icons::IconName;
use crate::motion;
use crate::theme::method_color;

/// State for the method dropdown
pub struct MethodDropdownState {
    pub selected: HttpMethod,
    pub is_open: bool,
    /// Tracks when the dropdown was last closed (to prevent immediate reopen on trigger click)
    close_time: Option<std::time::Instant>,
    closing_at: Option<std::time::Instant>,
    close_epoch: u64,
}

impl MethodDropdownState {
    pub fn new(method: HttpMethod) -> Self {
        Self {
            selected: method,
            is_open: false,
            close_time: None,
            closing_at: None,
            close_epoch: 0,
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        // If we just closed (within 100ms), don't reopen
        if let Some(close_time) = self.close_time
            && close_time.elapsed() < std::time::Duration::from_millis(100)
        {
            self.close_time = None;
            return;
        }
        if self.is_open {
            self.begin_close(cx);
            return;
        }
        self.close_epoch = self.close_epoch.wrapping_add(1);
        self.is_open = true;
        self.closing_at = None;
        self.close_time = None;
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.begin_close(cx);
    }

    fn begin_close(&mut self, cx: &mut Context<Self>) {
        if !self.is_open || self.closing_at.is_some() {
            return;
        }
        self.is_open = false;
        self.close_time = Some(std::time::Instant::now());
        if motion::reduced_motion(cx) {
            self.closing_at = None;
            self.close_epoch = self.close_epoch.wrapping_add(1);
            cx.notify();
            return;
        }

        self.closing_at = Some(std::time::Instant::now());
        self.close_epoch = self.close_epoch.wrapping_add(1);
        let epoch = self.close_epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(motion::MENU_OUT.duration)
                .await;
            if let Some(this) = this.upgrade() {
                this.update(cx, |state, cx| {
                    if state.close_epoch == epoch {
                        state.closing_at = None;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub fn select(&mut self, method: HttpMethod, cx: &mut Context<Self>) {
        self.selected = method;
        self.begin_close(cx);
    }

    #[allow(dead_code)]
    pub fn selected(&self) -> HttpMethod {
        self.selected
    }

    pub fn set_method(&mut self, method: HttpMethod, cx: &mut Context<Self>) {
        self.selected = method;
        cx.notify();
    }

    #[allow(dead_code)]
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    fn is_mounted(&self) -> bool {
        self.is_open || self.closing_at.is_some()
    }

    fn closing_progress(&self, reduced_motion: bool) -> Option<f32> {
        self.closing_at.map(|started| {
            if reduced_motion {
                1.0
            } else {
                motion::MENU_OUT.elapsed_progress(started)
            }
        })
    }
}

/// Unified Method Dropdown component (Trigger + Menu)
#[derive(IntoElement)]
pub struct MethodDropdown {
    state: Entity<MethodDropdownState>,
    request: Entity<crate::entities::RequestEntity>,
}

impl MethodDropdown {
    pub fn new(
        state: Entity<MethodDropdownState>,
        request: Entity<crate::entities::RequestEntity>,
    ) -> Self {
        Self { state, request }
    }
}

impl RenderOnce for MethodDropdown {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let state = self.state.read(cx);
        let selected = state.selected;
        let is_open = state.is_open;
        let is_mounted = state.is_mounted();
        let closing_progress = state.closing_progress(motion::reduced_motion(cx));
        let color = method_color(&selected, cx);

        // Clones for trigger and menu
        let state_ref = self.state.clone();
        let state_for_trigger = state_ref.clone();
        let state_for_menu = state_ref.clone();
        let request_ref = self.request.clone();
        let trigger_hover_key = "method-dropdown-trigger-hover";

        let trigger = div()
            .id("method-dropdown-trigger")
            .flex()
            .items_center()
            .gap(px(4.0))
            .px(px(10.0))
            .h(px(32.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .bg(motion::hover_blend(
                trigger_hover_key,
                gpui::transparent_black(),
                theme.muted,
            ))
            .on_hover(motion::hover_listener(trigger_hover_key))
            .active(|style| style.bg(theme.muted.opacity(0.8)))
            .on_click(move |_event, _window, cx| {
                state_for_trigger.update(cx, |s, cx| s.toggle(cx));
            })
            .child(
                div()
                    .text_color(color)
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_size(px(11.0))
                    .child(selected.as_str()),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .text_size(px(10.0))
                    .child(if is_open {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    }),
            );

        if !is_mounted {
            return trigger.into_any_element();
        }

        let state_for_close = state_for_menu.clone();

        let menu = div()
            .mt(px(4.0))
            .min_w(px(120.0))
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .rounded(px(6.0))
            .shadow_lg()
            .overflow_hidden()
            .occlude()
            .id("method-dropdown-menu")
            .on_mouse_down_out(move |_event, _window, cx| {
                state_for_close.update(cx, |s, cx| s.close(cx));
            })
            .children(
                [
                    HttpMethod::Get,
                    HttpMethod::Post,
                    HttpMethod::Put,
                    HttpMethod::Delete,
                    HttpMethod::Patch,
                    HttpMethod::Head,
                    HttpMethod::Options,
                ]
                .into_iter()
                .map(|method| {
                    let color = method_color(&method, cx);
                    let is_selected = method == selected;
                    let state = state_for_menu.clone();
                    let request = request_ref.clone();
                    let hover_key =
                        SharedString::from(format!("method-dropdown-row-{}", method.as_str()));
                    let rest = if is_selected {
                        theme.muted
                    } else {
                        gpui::transparent_black()
                    };

                    div()
                        .id(SharedString::from(format!("method-{}", method.as_str())))
                        .flex()
                        .items_center()
                        .px(px(14.0))
                        .py(px(10.0))
                        .cursor_pointer()
                        .text_color(color)
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_size(px(12.0))
                        .bg(motion::hover_blend(&hover_key, rest, theme.muted))
                        .on_hover(motion::hover_listener(hover_key))
                        .on_click(move |_event, _window, cx| {
                            request.update(cx, |req, cx| {
                                req.set_method(method, cx);
                            });
                            state.update(cx, |s, cx| s.select(method, cx));
                        })
                        .child(method.as_str())
                }),
            );

        let menu = if let Some(progress) = closing_progress {
            motion::menu_out("method-dropdown-menu-exit", progress, menu).into_any_element()
        } else {
            motion::menu_in("method-dropdown-menu-enter", menu).into_any_element()
        };

        div()
            .child(trigger)
            .child(deferred(
                anchored()
                    .snap_to_window_with_margin(px(8.0))
                    .anchor(Corner::TopLeft)
                    .child(menu),
            ))
            .into_any_element()
    }
}
