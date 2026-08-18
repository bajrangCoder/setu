use gpui::prelude::*;
use gpui::{App, IntoElement, Styled, Window, div, px};
use gpui_component::ActiveTheme;
use std::rc::Rc;

use crate::motion;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProtocolType {
    #[default]
    Rest,
    WebSocket,
    GraphQL,
    Sse,
}

impl ProtocolType {
    fn label(self) -> &'static str {
        match self {
            Self::Rest => "REST",
            Self::WebSocket => "WebSocket",
            Self::GraphQL => "GraphQL",
            Self::Sse => "SSE",
        }
    }

    fn is_available(self) -> bool {
        matches!(self, Self::Rest | Self::WebSocket)
    }
}

pub type OnProtocolChange = Rc<dyn Fn(ProtocolType, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct ProtocolSelector {
    selected: ProtocolType,
    on_change: Option<OnProtocolChange>,
}

impl ProtocolSelector {
    pub fn new(selected: ProtocolType) -> Self {
        Self {
            selected,
            on_change: None,
        }
    }

    pub fn on_change(
        mut self,
        callback: impl Fn(ProtocolType, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(callback));
        self
    }
}

impl RenderOnce for ProtocolSelector {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let protocols = [
            ProtocolType::Rest,
            ProtocolType::WebSocket,
            ProtocolType::GraphQL,
            ProtocolType::Sse,
        ];
        let on_change = self.on_change;
        let selected = self.selected;

        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .bg(theme.muted)
            .rounded(px(6.0))
            .children(protocols.into_iter().map(move |protocol| {
                let is_selected = protocol == selected;
                let is_available = protocol.is_available();
                let on_change = on_change.clone();
                let hover_key = format!("protocol-selector-{}", protocol.label());
                let rest_color = if is_selected {
                    theme.foreground
                } else {
                    theme.muted_foreground
                };
                let hover_color = if is_available && !is_selected {
                    theme.secondary_foreground
                } else {
                    rest_color
                };

                div()
                    .id(protocol.label())
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .cursor(if is_available {
                        gpui::CursorStyle::PointingHand
                    } else {
                        gpui::CursorStyle::Arrow
                    })
                    .when(is_selected, |style| style.bg(theme.popover))
                    .when(!is_available, |style| style.opacity(0.6))
                    .text_color(motion::hover_blend(&hover_key, rest_color, hover_color))
                    .on_hover(motion::hover_listener(hover_key))
                    .text_size(px(11.0))
                    .font_weight(if is_selected {
                        gpui::FontWeight::MEDIUM
                    } else {
                        gpui::FontWeight::NORMAL
                    })
                    .when(is_available, |el| {
                        el.on_click(move |_, window, cx| {
                            if let Some(ref callback) = on_change {
                                callback(protocol, window, cx);
                            }
                        })
                    })
                    .child(protocol.label())
                    .when(!is_available, |style| {
                        style.child(
                            div()
                                .px(px(4.0))
                                .py(px(1.0))
                                .bg(theme.primary.opacity(0.2))
                                .rounded(px(3.0))
                                .text_color(theme.primary)
                                .text_size(px(8.0))
                                .font_weight(gpui::FontWeight::BOLD)
                                .child("SOON"),
                        )
                    })
            }))
    }
}
