use gpui::prelude::*;
use gpui::{
    App, BorderStyle, Bounds, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId,
    MouseButton, PaintQuad, Pixels, Point, ShapedLine, Style, TextAlign, TextRun, Window, div,
    fill, point, px, quad, relative, size,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::scroll::Scrollbar;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use std::ops::Range;

use super::document::{DisplayLine, DisplaySegment, EditorDocument, SyntaxKind};
use super::state::{
    CodeEditorState, EDITOR_CONTEXT, EDITOR_LINE_HEIGHT, FoldHitbox, TAB_SIZE, VisibleLineLayout,
};
use crate::icons::IconName;

const MIN_GUTTER_WIDTH: Pixels = px(58.0);
const GUTTER_LEFT_PADDING: Pixels = px(8.0);
const LINE_NUMBER_FOLD_GAP: Pixels = px(8.0);
const FOLD_RIGHT_PADDING: Pixels = px(3.0);
const TEXT_LEFT_PADDING: Pixels = px(8.0);
const RIGHT_PADDING: Pixels = px(24.0);
const FOLD_ICON_SIZE: Pixels = px(16.0);
const BADGE_VERTICAL_INSET: Pixels = px(2.0);
const OVERSCAN_ROWS: usize = 6;

pub(super) struct EditorElement {
    state: Entity<CodeEditorState>,
}

impl EditorElement {
    pub fn new(state: Entity<CodeEditorState>) -> Self {
        Self { state }
    }
}

struct PaintedLine {
    is_text: bool,
    display_row: usize,
    display_range: Range<usize>,
    text_bounds: Bounds<Pixels>,
    line_number: ShapedLine,
    line_number_origin: Point<Pixels>,
    text: ShapedLine,
    text_origin: Point<Pixels>,
}

#[derive(Clone)]
struct VisualRow {
    display_row: usize,
    display_range: Range<usize>,
    continuation: bool,
}

pub(super) struct LayoutState {
    rows: LayoutRows,
    gutter_width: Pixels,
}

enum LayoutRows {
    Logical,
    Wrapped(Vec<VisualRow>),
}

impl LayoutRows {
    fn len(&self, document: &EditorDocument) -> usize {
        match self {
            Self::Logical => document.display_lines().len(),
            Self::Wrapped(rows) => rows.len(),
        }
    }

    fn row(&self, index: usize, document: &EditorDocument) -> VisualRow {
        match self {
            Self::Logical => VisualRow {
                display_row: index,
                display_range: 0..document.display_lines()[index].text.len(),
                continuation: false,
            },
            Self::Wrapped(rows) => rows[index].clone(),
        }
    }
}

pub(super) struct PrepaintState {
    lines: Vec<PaintedLine>,
    gutter_quads: Vec<PaintQuad>,
    background_quads: Vec<PaintQuad>,
    indent_guide_quads: Vec<PaintQuad>,
    search_quads: Vec<PaintQuad>,
    selection_quads: Vec<PaintQuad>,
    fold_quads: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
    fold_hitboxes: Vec<FoldHitbox>,
    fold_cursor_hitboxes: Vec<Hitbox>,
    gutter_cursor_hitbox: Hitbox,
    gutter_bounds: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
}

impl IntoElement for EditorElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = LayoutState;
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Some("setu-code-editor-content".into())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let state = self.state.read(cx);
        let line_height = window.line_height();
        let max_columns = state.document.max_display_columns();
        let estimated_character_width =
            window.text_style().font_size.to_pixels(window.rem_size()) * 0.62;
        let gutter_width = gutter_width_for_line_count(
            state.document.line_count(),
            window.text_style().font_size.to_pixels(window.rem_size()),
        );
        let tracked_width = state.scroll_handle.bounds().size.width;
        let viewport_width = if tracked_width > px(100.0) {
            tracked_width
        } else {
            px(800.0)
        };
        let wrap_columns = (((viewport_width - gutter_width - TEXT_LEFT_PADDING - RIGHT_PADDING)
            / estimated_character_width)
            .floor()
            .max(1.0)) as usize;
        let rows = if state.soft_wrap {
            LayoutRows::Wrapped(visual_rows(&state.document, Some(wrap_columns)))
        } else {
            LayoutRows::Logical
        };
        let content_width = if state.soft_wrap {
            viewport_width
        } else {
            gutter_width
                + TEXT_LEFT_PADDING
                + estimated_character_width * max_columns as f32
                + RIGHT_PADDING
        };
        let content_height = line_height * rows.len(&state.document).max(1) as f32;
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.min_size.width = content_width.into();
        style.size.height = content_height.into();
        (
            window.request_layout(style, [], cx),
            LayoutState { rows, gutter_width },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let state = self.state.read(cx);
        let theme = cx.theme();
        let line_height = window.line_height();
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let viewport = {
            let tracked = state.scroll_handle.bounds();
            if tracked.size.width > px(0.) && tracked.size.height > px(0.) {
                tracked
            } else {
                bounds
            }
        };
        let gutter_bounds = Bounds::new(
            point(viewport.left(), viewport.top()),
            size(layout.gutter_width, viewport.size.height),
        );
        let gutter_cursor_hitbox = window.insert_hitbox(gutter_bounds, HitboxBehavior::Normal);
        let mut gutter_quads = vec![
            fill(gutter_bounds, theme.background.opacity(0.38)),
            fill(
                Bounds::new(
                    point(gutter_bounds.right() - px(1.0), gutter_bounds.top()),
                    size(px(1.0), gutter_bounds.size.height),
                ),
                theme.border.opacity(0.65),
            ),
        ];
        let mouse_position = window.mouse_position();
        let first_visible = (((viewport.top() - bounds.top()) / line_height)
            .floor()
            .max(0.0) as usize)
            .saturating_sub(OVERSCAN_ROWS);
        let visible_count =
            ((viewport.size.height / line_height).ceil().max(1.0) as usize) + OVERSCAN_ROWS * 2;
        let last_visible = (first_visible + visible_count).min(layout.rows.len(&state.document));

        let cursor_display = state
            .document
            .display_point_for_offset(state.cursor(), state.selection.reversed);
        let cursor_source_row = state.document.point_for_offset(state.cursor()).row;
        let active_indent = indentation_columns(
            &state.document.text()[state.document.line_range(cursor_source_row)],
        );
        let selection_start = state
            .document
            .display_point_for_offset(state.selected_range().start, false);
        let selection_end = state
            .document
            .display_point_for_offset(state.selected_range().end, true);

        let mut painted_lines = Vec::with_capacity(last_visible.saturating_sub(first_visible));
        let mut background_quads = Vec::new();
        let mut indent_guide_quads = Vec::new();
        let mut search_quads = Vec::new();
        let mut selection_quads = Vec::new();
        let mut fold_quads = Vec::new();
        let mut fold_hitboxes = Vec::new();
        let mut fold_cursor_hitboxes = Vec::new();
        let mut cursor_quad = None;

        for visual_row in first_visible..last_visible {
            let row = layout.rows.row(visual_row, &state.document);
            let source_line = &state.document.display_lines()[row.display_row];
            let display_line = cropped_display_line(source_line, row.display_range.clone());
            let display_row = row.display_row;
            let y = bounds.top() + line_height * visual_row as f32;
            let text_origin = point(bounds.left() + layout.gutter_width + TEXT_LEFT_PADDING, y);
            let text_bounds = Bounds::new(
                text_origin,
                size((bounds.right() - text_origin.x).max(px(1.0)), line_height),
            );
            let runs = text_runs_for_line(
                &display_line,
                &state.document,
                text_style.font(),
                theme.foreground,
                theme.muted_foreground,
                &theme.highlight_theme,
            );
            let shaped = window.text_system().shape_line(
                display_line.text.clone().into(),
                font_size,
                &runs,
                None,
            );

            let source_indent = indentation_columns(
                &state.document.text()[state.document.line_range(display_line.source_row)],
            );
            let character_width = font_size * 0.62;
            for column in (TAB_SIZE..=source_indent).step_by(TAB_SIZE) {
                let x = text_origin.x + character_width * column as f32;
                indent_guide_quads.push(fill(
                    Bounds::new(point(x, y), size(px(1.0), line_height)),
                    if column == active_indent {
                        theme.accent.opacity(0.65)
                    } else {
                        theme.border.opacity(0.55)
                    },
                ));
            }

            for (match_index, matched) in state.search_matches.iter().enumerate() {
                let start = state
                    .document
                    .display_point_for_offset(matched.start, false);
                let end = state.document.display_point_for_offset(matched.end, true);
                if display_row < start.0 || display_row > end.0 {
                    continue;
                }
                let match_start = if display_row == start.0 {
                    start.1
                } else {
                    row.display_range.start
                };
                let match_end = if display_row == end.0 {
                    end.1
                } else {
                    row.display_range.end
                };
                let local_start = match_start
                    .max(row.display_range.start)
                    .saturating_sub(row.display_range.start)
                    .min(display_line.text.len());
                let local_end = match_end
                    .min(row.display_range.end)
                    .saturating_sub(row.display_range.start)
                    .min(display_line.text.len());
                let x_start = shaped.x_for_index(local_start);
                let x_end = shaped.x_for_index(local_end);
                if x_end > x_start {
                    search_quads.push(
                        fill(
                            Bounds::from_corners(
                                point(text_origin.x + x_start, y + px(2.0)),
                                point(text_origin.x + x_end, y + line_height - px(2.0)),
                            ),
                            if state.active_search_match == Some(match_index) {
                                theme.info
                            } else {
                                theme.accent
                            },
                        )
                        .corner_radii(px(2.0)),
                    );
                }
            }

            let cursor_on_row = cursor_display.0 == display_row
                && visual_row_contains(&row, cursor_display.1, source_line.text.len());
            let gutter_hovered = gutter_bounds.contains(&mouse_position)
                && y <= mouse_position.y
                && mouse_position.y <= y + line_height;
            if cursor_on_row || gutter_hovered {
                gutter_quads.push(fill(
                    Bounds::new(
                        point(gutter_bounds.left(), y),
                        size(gutter_bounds.size.width, line_height),
                    ),
                    if gutter_hovered {
                        theme.accent.opacity(0.16)
                    } else {
                        theme.accent.opacity(0.09)
                    },
                ));
            }
            if cursor_on_row {
                background_quads.push(fill(
                    Bounds::new(
                        point(bounds.left(), y),
                        size(bounds.size.width, line_height),
                    ),
                    theme
                        .highlight_theme
                        .style
                        .editor_active_line
                        .unwrap_or(theme.muted),
                ));
            }

            if !state.selected_range().is_empty()
                && display_row >= selection_start.0
                && display_row <= selection_end.0
            {
                let selection_row_start = if display_row == selection_start.0 {
                    selection_start.1
                } else {
                    row.display_range.start
                };
                let selection_row_end = if display_row == selection_end.0 {
                    selection_end.1
                } else {
                    row.display_range.end
                };
                let local_start = selection_row_start
                    .max(row.display_range.start)
                    .saturating_sub(row.display_range.start)
                    .min(display_line.text.len());
                let local_end = selection_row_end
                    .min(row.display_range.end)
                    .saturating_sub(row.display_range.start)
                    .min(display_line.text.len());
                let start = shaped.x_for_index(local_start);
                let end = shaped.x_for_index(local_end);
                if end > start {
                    selection_quads.push(fill(
                        Bounds::from_corners(
                            point(text_origin.x + start, y),
                            point(text_origin.x + end, y + line_height),
                        ),
                        theme.selection,
                    ));
                }
            }

            for segment in &display_line.segments {
                if let DisplaySegment::Fold {
                    display_range,
                    fold_start,
                    ..
                } = segment
                {
                    let x_start = text_origin.x + shaped.x_for_index(display_range.start);
                    let x_end = text_origin.x + shaped.x_for_index(display_range.end);
                    let badge_bounds = Bounds::from_corners(
                        point(x_start, y + BADGE_VERTICAL_INSET),
                        point(x_end, y + line_height - BADGE_VERTICAL_INSET),
                    );
                    fold_quads.push(quad(
                        badge_bounds,
                        px(4.0),
                        theme.accent,
                        px(1.0),
                        theme.border,
                        BorderStyle::Solid,
                    ));
                    fold_hitboxes.push(FoldHitbox {
                        bounds: badge_bounds,
                        fold_start: *fold_start,
                    });
                    fold_cursor_hitboxes
                        .push(window.insert_hitbox(badge_bounds, HitboxBehavior::Normal));
                }
            }

            if state.focus_handle.is_focused(window) && cursor_on_row {
                let local_cursor = cursor_display.1.saturating_sub(row.display_range.start);
                let cursor_x = text_origin.x + shaped.x_for_index(local_cursor);
                cursor_quad = Some(fill(
                    Bounds::new(
                        point(cursor_x, y + px(2.0)),
                        size(px(1.5), line_height - px(4.0)),
                    ),
                    theme.caret,
                ));
            }

            // Like Zed, wrapped continuation rows leave the line-number column blank.
            let line_number = if row.continuation {
                ShapedLine::default()
            } else {
                let line_number = (display_line.source_row + 1).to_string();
                let line_number_run = TextRun {
                    len: line_number.len(),
                    font: text_style.font(),
                    color: if cursor_on_row || gutter_hovered {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    },
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                window.text_system().shape_line(
                    line_number.into(),
                    font_size,
                    &[line_number_run],
                    None,
                )
            };
            let line_number_origin = point(
                gutter_bounds.right() - FOLD_ICON_SIZE - LINE_NUMBER_FOLD_GAP - line_number.width,
                y,
            );

            if !row.continuation
                && let Some(fold) = state.document.fold_starting_on_row(display_line.source_row)
            {
                let icon_bounds = Bounds::new(
                    point(
                        gutter_bounds.right() - FOLD_ICON_SIZE - FOLD_RIGHT_PADDING,
                        y,
                    ),
                    size(FOLD_ICON_SIZE, line_height),
                );
                fold_hitboxes.push(FoldHitbox {
                    bounds: icon_bounds,
                    fold_start: fold.range.start,
                });
                fold_cursor_hitboxes
                    .push(window.insert_hitbox(icon_bounds, HitboxBehavior::Normal));
                let glyph = if state.document.is_collapsed(fold.range.start) {
                    "›"
                } else {
                    "⌄"
                };
                let glyph_run = TextRun {
                    len: glyph.len(),
                    font: text_style.font(),
                    color: if icon_bounds.contains(&mouse_position) {
                        theme.accent_foreground
                    } else {
                        theme.muted_foreground
                    },
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let glyph =
                    window
                        .text_system()
                        .shape_line(glyph.into(), font_size, &[glyph_run], None);
                // Fold glyphs are painted as ordinary lines and share the line-number origin.
                painted_lines.push(PaintedLine {
                    is_text: false,
                    display_row,
                    display_range: row.display_range.clone(),
                    text_bounds: icon_bounds,
                    line_number: glyph,
                    line_number_origin: icon_bounds.origin,
                    text: ShapedLine::default(),
                    text_origin: icon_bounds.origin,
                });
            }

            painted_lines.push(PaintedLine {
                is_text: true,
                display_row,
                display_range: row.display_range.clone(),
                text_bounds,
                line_number,
                line_number_origin,
                text: shaped,
                text_origin,
            });
        }
        PrepaintState {
            lines: painted_lines,
            gutter_quads,
            background_quads,
            indent_guide_quads,
            search_quads,
            selection_quads,
            fold_quads,
            cursor: cursor_quad,
            fold_hitboxes,
            fold_cursor_hitboxes,
            gutter_cursor_hitbox,
            gutter_bounds,
            viewport,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.state.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(prepaint.viewport, self.state.clone()),
            cx,
        );

        window.set_cursor_style(CursorStyle::Arrow, &prepaint.gutter_cursor_hitbox);
        for hitbox in &prepaint.fold_cursor_hitboxes {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
        }

        for quad in prepaint.background_quads.drain(..) {
            window.paint_quad(quad);
        }
        for quad in prepaint.gutter_quads.drain(..) {
            window.paint_quad(quad);
        }
        for quad in prepaint.indent_guide_quads.drain(..) {
            window.paint_quad(quad);
        }
        for quad in prepaint.search_quads.drain(..) {
            window.paint_quad(quad);
        }
        for quad in prepaint.selection_quads.drain(..) {
            window.paint_quad(quad);
        }
        for quad in prepaint.fold_quads.drain(..) {
            window.paint_quad(quad);
        }

        let line_height = window.line_height();
        for line in &prepaint.lines {
            if !line.line_number.text.is_empty() {
                line.line_number
                    .paint(
                        line.line_number_origin,
                        line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    )
                    .ok();
            }
            if !line.text.text.is_empty() {
                line.text
                    .paint(
                        line.text_origin,
                        line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    )
                    .ok();
            }
        }

        if let Some(cursor) = prepaint.cursor.take() {
            window.paint_quad(cursor);
        }

        let layouts = prepaint
            .lines
            .iter()
            .filter(|line| line.is_text)
            .map(|line| VisibleLineLayout {
                display_row: line.display_row,
                display_start: line.display_range.start,
                display_end: line.display_range.end,
                text_bounds: line.text_bounds,
                line: line.text.clone(),
            })
            .collect();
        let fold_hitboxes = std::mem::take(&mut prepaint.fold_hitboxes);
        let viewport = prepaint.viewport;
        let gutter_bounds = prepaint.gutter_bounds;
        self.state.update(cx, |state, _| {
            state.visible_layouts = layouts;
            state.fold_hitboxes = fold_hitboxes;
            state.viewport_bounds = Some(viewport);
            state.gutter_bounds = Some(gutter_bounds);
        });
    }
}

fn gutter_width_for_line_count(line_count: usize, font_size: Pixels) -> Pixels {
    let digits = line_count.max(1).to_string().len() as f32;
    let line_number_width = font_size * 0.62 * digits;
    MIN_GUTTER_WIDTH.max(
        GUTTER_LEFT_PADDING
            + line_number_width
            + LINE_NUMBER_FOLD_GAP
            + FOLD_ICON_SIZE
            + FOLD_RIGHT_PADDING,
    )
}

fn visual_rows(document: &EditorDocument, wrap_columns: Option<usize>) -> Vec<VisualRow> {
    let mut rows = Vec::new();
    for (display_row, line) in document.display_lines().iter().enumerate() {
        let Some(wrap_columns) = wrap_columns else {
            rows.push(VisualRow {
                display_row,
                display_range: 0..line.text.len(),
                continuation: false,
            });
            continue;
        };
        if line.text.is_empty() {
            rows.push(VisualRow {
                display_row,
                display_range: 0..0,
                continuation: false,
            });
            continue;
        }

        let mut start = 0;
        while start < line.text.len() {
            let mut end = line.text[start..]
                .char_indices()
                .nth(wrap_columns)
                .map_or(line.text.len(), |(offset, _)| start + offset);
            for segment in &line.segments {
                if let DisplaySegment::Fold { display_range, .. } = segment
                    && display_range.start < end
                    && end < display_range.end
                {
                    end = display_range.end;
                    break;
                }
            }
            rows.push(VisualRow {
                display_row,
                display_range: start..end,
                continuation: start > 0,
            });
            start = end;
        }
    }
    rows
}

fn indentation_columns(line: &str) -> usize {
    line.chars()
        .take_while(|character| matches!(character, ' ' | '\t'))
        .fold(0, |columns, character| {
            if character == '\t' {
                columns + TAB_SIZE
            } else {
                columns + 1
            }
        })
}

fn visual_row_contains(row: &VisualRow, offset: usize, line_len: usize) -> bool {
    row.display_range.start <= offset
        && (offset < row.display_range.end
            || (offset == row.display_range.end && row.display_range.end == line_len))
}

fn cropped_display_line(line: &DisplayLine, range: Range<usize>) -> DisplayLine {
    let mut cropped = DisplayLine {
        text: line.text[range.clone()].to_string(),
        source_row: line.source_row,
        segments: Vec::new(),
    };
    for segment in &line.segments {
        let display_range = segment.display_range();
        let start = display_range.start.max(range.start);
        let end = display_range.end.min(range.end);
        if start >= end {
            continue;
        }
        let local_display = start - range.start..end - range.start;
        match segment {
            DisplaySegment::Source { source_range, .. } => {
                let source_start = source_range.start + start - display_range.start;
                cropped.segments.push(DisplaySegment::Source {
                    display_range: local_display,
                    source_range: source_start..source_start + (end - start),
                });
            }
            DisplaySegment::Fold {
                source_range,
                fold_start,
                ..
            } => cropped.segments.push(DisplaySegment::Fold {
                display_range: local_display,
                source_range: source_range.clone(),
                fold_start: *fold_start,
            }),
        }
    }
    cropped
}

fn text_runs_for_line(
    line: &DisplayLine,
    document: &EditorDocument,
    font: gpui::Font,
    foreground: Hsla,
    placeholder_color: Hsla,
    highlight_theme: &gpui_component::highlighter::HighlightTheme,
) -> Vec<TextRun> {
    let mut runs = Vec::new();
    for segment in &line.segments {
        match segment {
            DisplaySegment::Fold { display_range, .. } => push_run(
                &mut runs,
                display_range.len(),
                font.clone(),
                placeholder_color,
            ),
            DisplaySegment::Source {
                display_range: _,
                source_range,
            } => {
                let syntax_spans = document
                    .syntax_spans_for_row(document.point_for_offset(source_range.start).row);
                let mut boundaries = vec![source_range.start, source_range.end];
                for span in syntax_spans.iter().filter(|span| {
                    span.range.start < source_range.end && span.range.end > source_range.start
                }) {
                    boundaries.push(span.range.start.max(source_range.start));
                    boundaries.push(span.range.end.min(source_range.end));
                }
                boundaries.sort_unstable();
                boundaries.dedup();
                for pair in boundaries.windows(2) {
                    let range = pair[0]..pair[1];
                    if range.is_empty() {
                        continue;
                    }
                    let syntax = syntax_at(syntax_spans, range.start);
                    let color = syntax
                        .and_then(|kind| highlight_theme.style(kind.theme_name()))
                        .and_then(|style| style.color)
                        .unwrap_or(foreground);
                    push_run(&mut runs, range.len(), font.clone(), color);
                }
            }
        }
    }
    if runs.is_empty() && !line.text.is_empty() {
        push_run(&mut runs, line.text.len(), font, foreground);
    }
    runs
}

fn syntax_at(syntax_spans: &[super::document::SyntaxSpan], offset: usize) -> Option<SyntaxKind> {
    syntax_spans
        .iter()
        .filter(|span| span.range.start <= offset && offset < span.range.end)
        .min_by_key(|span| span.range.len())
        .map(|span| span.kind)
}

fn push_run(runs: &mut Vec<TextRun>, len: usize, font: gpui::Font, color: Hsla) {
    if len == 0 {
        return;
    }
    runs.push(TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    });
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::{DisplaySegment, EditorDocument, gutter_width_for_line_count, visual_rows};

    #[test]
    fn gutter_grows_to_fit_large_line_numbers() {
        let small = gutter_width_for_line_count(999, px(12.0));
        let large = gutter_width_for_line_count(24_586, px(12.0));

        assert_eq!(small, super::MIN_GUTTER_WIDTH);
        assert!(large > small);
    }

    #[test]
    fn wrapped_rows_cover_each_display_line_without_splitting_utf8() {
        let document = EditorDocument::new(r#"{"message":"💝💝💝💝💝💝"}"#);
        let line = &document.display_lines()[0];
        let rows = visual_rows(&document, Some(5));

        assert!(rows.len() > 1);
        assert_eq!(rows.first().unwrap().display_range.start, 0);
        assert_eq!(rows.last().unwrap().display_range.end, line.text.len());
        assert!(
            rows.windows(2)
                .all(|rows| { rows[0].display_range.end == rows[1].display_range.start })
        );
        assert!(rows.iter().all(|row| {
            line.text.is_char_boundary(row.display_range.start)
                && line.text.is_char_boundary(row.display_range.end)
        }));
    }

    #[test]
    fn wrapped_rows_keep_fold_placeholders_atomic() {
        let mut document =
            EditorDocument::new("{\n  \"headers\": {\n    \"a\": 1,\n    \"b\": 2\n  }\n}");
        let start = document
            .folds()
            .iter()
            .find(|fold| fold.child_count == 2)
            .unwrap()
            .range
            .start;
        assert!(document.collapse(start));
        let rows = visual_rows(&document, Some(4));
        let folded_line = document
            .display_lines()
            .iter()
            .position(|line| {
                line.segments
                    .iter()
                    .any(|segment| matches!(segment, DisplaySegment::Fold { .. }))
            })
            .unwrap();
        let fold_range = document.display_lines()[folded_line]
            .segments
            .iter()
            .find_map(|segment| match segment {
                DisplaySegment::Fold { display_range, .. } => Some(display_range.clone()),
                _ => None,
            })
            .unwrap();

        assert!(rows.iter().any(|row| {
            row.display_row == folded_line
                && row.display_range.start <= fold_range.start
                && row.display_range.end >= fold_range.end
        }));
    }
}

impl Render for CodeEditorState {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll_handle = self.scroll_handle.clone();
        let editor_entity = cx.entity();
        let previous_match_editor = editor_entity.clone();
        let next_match_editor = editor_entity.clone();
        let close_search_editor = editor_entity.clone();
        let match_status = if self.search_matches.is_empty() {
            "No results".to_string()
        } else {
            format!(
                "{} / {}",
                self.active_search_match.unwrap_or(0) + 1,
                self.search_matches.len()
            )
        };
        let editor_viewport = div()
            .id("setu-code-editor-viewport")
            .absolute()
            .inset_0()
            .overflow_scroll()
            .track_scroll(&scroll_handle)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(EditorElement::new(cx.entity()));

        div()
            .id("setu-code-editor")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .key_context(EDITOR_CONTEXT)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::delete_to_line_end))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::move_page_up))
            .on_action(cx.listener(Self::move_page_down))
            .on_action(cx.listener(Self::move_home))
            .on_action(cx.listener(Self::move_end))
            .on_action(cx.listener(Self::move_to_start))
            .on_action(cx.listener(Self::move_to_end))
            .on_action(cx.listener(Self::move_word_left))
            .on_action(cx.listener(Self::move_word_right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_page_up))
            .on_action(cx.listener(Self::select_page_down))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::select_to_start))
            .on_action(cx.listener(Self::select_to_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::expand_all_action))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::find_action))
            .on_action(cx.listener(Self::find_next_action))
            .on_action(cx.listener(Self::find_previous_action))
            .on_action(cx.listener(Self::close_search_action))
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(px(12.0))
            .line_height(EDITOR_LINE_HEIGHT)
            .bg(cx.theme().muted)
            .child(editor_viewport)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom(px(8.0))
                    .w(px(8.0))
                    .child(Scrollbar::vertical(&scroll_handle)),
            )
            .when(!self.soft_wrap, |editor| {
                editor.child(
                    div()
                        .id("setu-code-editor-search")
                        .absolute()
                        .left_0()
                        .right(px(8.0))
                        .bottom_0()
                        .h(px(8.0))
                        .child(Scrollbar::horizontal(&scroll_handle)),
                )
            })
            .when(self.search_open, |editor| {
                editor.child(
                    div()
                        .absolute()
                        .top(px(8.0))
                        .right(px(16.0))
                        .w(px(370.0))
                        .h(px(34.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().popover)
                        .cursor(CursorStyle::Arrow)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.search_input).appearance(false).small()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .child(
                                    Button::new("setu-code-editor-search-previous")
                                        .icon(Icon::new(IconName::ChevronUp).size(px(12.0)))
                                        .ghost()
                                        .xsmall()
                                        .tooltip("Previous match (Shift+Enter)")
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            previous_match_editor.update(cx, |editor, cx| {
                                                editor.activate_search_match(-1, cx);
                                            });
                                        }),
                                )
                                .child(
                                    Button::new("setu-code-editor-search-next")
                                        .icon(Icon::new(IconName::ChevronDown).size(px(12.0)))
                                        .ghost()
                                        .xsmall()
                                        .tooltip("Next match (Enter)")
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            next_match_editor.update(cx, |editor, cx| {
                                                editor.activate_search_match(1, cx);
                                            });
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(cx.theme().muted_foreground)
                                .child(match_status),
                        )
                        .child(
                            div()
                                .id("setu-code-editor-search-close")
                                .flex_none()
                                .w(px(20.0))
                                .h(px(20.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .text_color(cx.theme().muted_foreground)
                                .hover(|style| {
                                    style
                                        .bg(cx.theme().secondary)
                                        .text_color(cx.theme().foreground)
                                })
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    close_search_editor.update(cx, |editor, cx| {
                                        editor.close_search(window, cx);
                                    });
                                })
                                .child(IconName::Close),
                        ),
                )
            })
    }
}
