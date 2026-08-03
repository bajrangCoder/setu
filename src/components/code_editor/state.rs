use std::ops::Range;

use gpui::{
    App, AppContext as _, Bounds, ClipboardItem, Context, Entity, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, KeyBinding, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollHandle, ShapedLine, Subscription, UTF16Selection, Window, actions,
};
use gpui_component::input::{InputEvent, InputState};
use unicode_segmentation::UnicodeSegmentation as _;

use super::document::{CodeLanguage, EditorDocument};

pub(super) const EDITOR_CONTEXT: &str = "SetuCodeEditor";
pub(super) const TAB_SIZE: usize = 2;
pub(super) const EDITOR_LINE_HEIGHT: Pixels = gpui::px(20.0);
const MAX_EDIT_HISTORY_ENTRIES: usize = 300;

actions!(
    setu_code_editor,
    [
        Backspace,
        Delete,
        DeleteToLineStart,
        DeleteToLineEnd,
        DeleteWordLeft,
        DeleteWordRight,
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        MoveHome,
        MoveEnd,
        MoveToStart,
        MoveToEnd,
        MoveWordLeft,
        MoveWordRight,
        MovePageUp,
        MovePageDown,
        SelectLeft,
        SelectRight,
        SelectWordLeft,
        SelectWordRight,
        SelectUp,
        SelectDown,
        SelectPageUp,
        SelectPageDown,
        SelectHome,
        SelectEnd,
        SelectToStart,
        SelectToEnd,
        SelectAll,
        Enter,
        Tab,
        Outdent,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        ExpandAllFolds,
        ShowCharacterPalette,
        Find,
        FindNext,
        FindPrevious,
        CloseSearch,
    ]
);

pub fn init_code_editor(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some(EDITOR_CONTEXT)),
        KeyBinding::new("delete", Delete, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-backspace", DeleteToLineStart, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-delete", DeleteToLineEnd, Some(EDITOR_CONTEXT)),
        KeyBinding::new("alt-backspace", DeleteWordLeft, Some(EDITOR_CONTEXT)),
        KeyBinding::new("alt-delete", DeleteWordRight, Some(EDITOR_CONTEXT)),
        KeyBinding::new("left", MoveLeft, Some(EDITOR_CONTEXT)),
        KeyBinding::new("right", MoveRight, Some(EDITOR_CONTEXT)),
        KeyBinding::new("up", MoveUp, Some(EDITOR_CONTEXT)),
        KeyBinding::new("down", MoveDown, Some(EDITOR_CONTEXT)),
        KeyBinding::new("pageup", MovePageUp, Some(EDITOR_CONTEXT)),
        KeyBinding::new("pagedown", MovePageDown, Some(EDITOR_CONTEXT)),
        KeyBinding::new("home", MoveHome, Some(EDITOR_CONTEXT)),
        KeyBinding::new("end", MoveEnd, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-left", MoveHome, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-right", MoveEnd, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-up", MoveToStart, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-down", MoveToEnd, Some(EDITOR_CONTEXT)),
        KeyBinding::new("alt-left", MoveWordLeft, Some(EDITOR_CONTEXT)),
        KeyBinding::new("alt-right", MoveWordRight, Some(EDITOR_CONTEXT)),
        KeyBinding::new("ctrl-left", MoveWordLeft, Some(EDITOR_CONTEXT)),
        KeyBinding::new("ctrl-right", MoveWordRight, Some(EDITOR_CONTEXT)),
        KeyBinding::new("shift-left", SelectLeft, Some(EDITOR_CONTEXT)),
        KeyBinding::new("shift-right", SelectRight, Some(EDITOR_CONTEXT)),
        KeyBinding::new("alt-shift-left", SelectWordLeft, Some(EDITOR_CONTEXT)),
        KeyBinding::new("alt-shift-right", SelectWordRight, Some(EDITOR_CONTEXT)),
        KeyBinding::new("shift-up", SelectUp, Some(EDITOR_CONTEXT)),
        KeyBinding::new("shift-down", SelectDown, Some(EDITOR_CONTEXT)),
        KeyBinding::new("shift-pageup", SelectPageUp, Some(EDITOR_CONTEXT)),
        KeyBinding::new("shift-pagedown", SelectPageDown, Some(EDITOR_CONTEXT)),
        KeyBinding::new("shift-home", SelectHome, Some(EDITOR_CONTEXT)),
        KeyBinding::new("shift-end", SelectEnd, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-shift-left", SelectHome, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-shift-right", SelectEnd, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-shift-up", SelectToStart, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-shift-down", SelectToEnd, Some(EDITOR_CONTEXT)),
        KeyBinding::new("enter", Enter, Some(EDITOR_CONTEXT)),
        KeyBinding::new("tab", Tab, Some(EDITOR_CONTEXT)),
        KeyBinding::new("shift-tab", Outdent, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-a", SelectAll, Some(EDITOR_CONTEXT)),
        KeyBinding::new("ctrl-a", SelectAll, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-c", Copy, Some(EDITOR_CONTEXT)),
        KeyBinding::new("ctrl-c", Copy, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-x", Cut, Some(EDITOR_CONTEXT)),
        KeyBinding::new("ctrl-x", Cut, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-v", Paste, Some(EDITOR_CONTEXT)),
        KeyBinding::new("ctrl-v", Paste, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-z", Undo, Some(EDITOR_CONTEXT)),
        KeyBinding::new("ctrl-z", Undo, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-shift-z", Redo, Some(EDITOR_CONTEXT)),
        KeyBinding::new("ctrl-y", Redo, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-alt-]", ExpandAllFolds, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-f", Find, Some(EDITOR_CONTEXT)),
        KeyBinding::new("ctrl-f", Find, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-g", FindNext, Some(EDITOR_CONTEXT)),
        KeyBinding::new("cmd-shift-g", FindPrevious, Some(EDITOR_CONTEXT)),
        KeyBinding::new("escape", CloseSearch, Some(EDITOR_CONTEXT)),
    ]);
}

#[derive(Clone, Debug)]
pub enum CodeEditorEvent {
    Change,
}

#[derive(Clone, Debug)]
pub(super) struct Selection {
    pub range: Range<usize>,
    pub reversed: bool,
}

impl Selection {
    fn cursor(&self) -> usize {
        if self.reversed {
            self.range.start
        } else {
            self.range.end
        }
    }
}

#[derive(Clone)]
pub(super) struct VisibleLineLayout {
    pub display_row: usize,
    pub display_start: usize,
    pub display_end: usize,
    pub text_bounds: Bounds<Pixels>,
    pub line: ShapedLine,
}

#[derive(Clone, Debug)]
pub(super) struct FoldHitbox {
    pub bounds: Bounds<Pixels>,
    pub fold_start: usize,
}

#[derive(Clone, Debug)]
struct Edit {
    start: usize,
    old_text: String,
    new_text: String,
    before: Selection,
    after: Selection,
}

fn push_edit_history(history: &mut Vec<Edit>, edit: Edit) {
    let excess = history
        .len()
        .saturating_add(1)
        .saturating_sub(MAX_EDIT_HISTORY_ENTRIES);
    if excess > 0 {
        history.drain(..excess);
    }
    history.push(edit);
}

pub struct CodeEditorState {
    pub(super) document: EditorDocument,
    pub(super) focus_handle: FocusHandle,
    pub(super) selection: Selection,
    pub(super) marked_range: Option<Range<usize>>,
    pub(super) scroll_handle: ScrollHandle,
    pub(super) visible_layouts: Vec<VisibleLineLayout>,
    pub(super) fold_hitboxes: Vec<FoldHitbox>,
    pub(super) viewport_bounds: Option<Bounds<Pixels>>,
    pub(super) gutter_bounds: Option<Bounds<Pixels>>,
    pub(super) selecting: bool,
    pub(super) preferred_column: Option<usize>,
    pub(super) soft_wrap: bool,
    pub(super) read_only: bool,
    pub(super) search_input: Entity<InputState>,
    pub(super) search_open: bool,
    pub(super) search_matches: Vec<Range<usize>>,
    pub(super) active_search_match: Option<usize>,
    _search_subscription: Option<Subscription>,
    undo_stack: Vec<Edit>,
    redo_stack: Vec<Edit>,
}

pub struct PreparedCodeDocument {
    document: EditorDocument,
}

impl CodeEditorState {
    pub fn prepare_with_language(
        text: impl Into<String>,
        language: CodeLanguage,
    ) -> PreparedCodeDocument {
        PreparedCodeDocument {
            document: EditorDocument::with_language(text, language),
        }
    }

    pub fn from_prepared(
        prepared: PreparedCodeDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Find in response…"));
        let mut this = Self {
            document: prepared.document,
            focus_handle: cx.focus_handle(),
            selection: Selection {
                range: 0..0,
                reversed: false,
            },
            marked_range: None,
            scroll_handle: ScrollHandle::new(),
            visible_layouts: Vec::new(),
            fold_hitboxes: Vec::new(),
            viewport_bounds: None,
            gutter_bounds: None,
            selecting: false,
            preferred_column: None,
            soft_wrap: false,
            read_only: false,
            search_input: search_input.clone(),
            search_open: false,
            search_matches: Vec::new(),
            active_search_match: None,
            _search_subscription: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        };
        this._search_subscription = Some(cx.subscribe_in(
            &search_input,
            window,
            |this, input, event, _window, cx| match event {
                InputEvent::Change => {
                    let query = input.read(cx).value();
                    this.refresh_search(query.as_ref(), cx);
                }
                InputEvent::PressEnter { secondary } => {
                    this.activate_search_match(if *secondary { -1 } else { 1 }, cx);
                }
                _ => {}
            },
        ));
        this
    }

    pub fn text(&self) -> &str {
        self.document.text()
    }

    pub fn set_soft_wrap(&mut self, soft_wrap: bool, cx: &mut Context<Self>) {
        if self.soft_wrap != soft_wrap {
            self.soft_wrap = soft_wrap;
            cx.notify();
        }
    }

    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        if self.read_only != read_only {
            self.read_only = read_only;
            self.marked_range = None;
            cx.notify();
        }
    }

    pub fn trigger_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search_open && !self.selection.range.is_empty() {
            let selected = self.document.text()[self.selection.range.clone()].to_string();
            if !selected.contains('\n') {
                self.search_input.update(cx, |input, cx| {
                    input.set_value(selected.clone(), window, cx)
                });
                self.refresh_search(&selected, cx);
            }
        }
        self.search_open = true;
        self.search_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_open {
            self.search_open = false;
            self.focus_handle.focus(window, cx);
            cx.notify();
        }
    }

    fn refresh_search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.search_matches = find_matches(self.document.text(), query);
        self.active_search_match = (!self.search_matches.is_empty()).then_some(0);
        if !self.search_matches.is_empty() {
            self.select_active_search_match(cx);
        }
        cx.notify();
    }

    fn refresh_search_matches(&mut self, cx: &App) {
        let query = self.search_input.read(cx).value();
        self.search_matches = find_matches(self.document.text(), query.as_ref());
        if self.search_matches.is_empty() {
            self.active_search_match = None;
        } else {
            self.active_search_match = Some(
                self.active_search_match
                    .unwrap_or(0)
                    .min(self.search_matches.len() - 1),
            );
        }
    }

    pub(super) fn activate_search_match(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.search_matches.is_empty() {
            return;
        }
        let current = self.active_search_match.unwrap_or(0) as isize;
        let len = self.search_matches.len() as isize;
        self.active_search_match = Some((current + delta).rem_euclid(len) as usize);
        self.select_active_search_match(cx);
    }

    fn select_active_search_match(&mut self, cx: &mut Context<Self>) {
        let Some(range) = self
            .active_search_match
            .and_then(|index| self.search_matches.get(index))
            .cloned()
        else {
            return;
        };
        self.document.expand_all();
        self.selection = Selection {
            range,
            reversed: false,
        };
        self.reveal_cursor();
        cx.notify();
    }

    pub fn toggle_fold(&mut self, fold_start: usize, cx: &mut Context<Self>) {
        if self.document.toggle_fold(fold_start) {
            self.normalize_selection_for_folds();
            cx.notify();
        }
    }

    pub fn expand_all_folds(&mut self, cx: &mut Context<Self>) {
        self.document.expand_all();
        cx.notify();
    }

    pub(super) fn cursor(&self) -> usize {
        self.selection.cursor()
    }

    pub(super) fn selected_range(&self) -> Range<usize> {
        self.selection.range.clone()
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = self.visible_offset(offset, false);
        self.selection = Selection {
            range: offset..offset,
            reversed: false,
        };
        self.preferred_column = None;
        self.reveal_cursor();
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = self.visible_offset(offset, self.selection.reversed);
        if self.selection.reversed {
            self.selection.range.start = offset;
        } else {
            self.selection.range.end = offset;
        }
        if self.selection.range.end < self.selection.range.start {
            self.selection.reversed = !self.selection.reversed;
            self.selection.range = self.selection.range.end..self.selection.range.start;
        }
        self.reveal_cursor();
        cx.notify();
    }

    fn visible_offset(&self, offset: usize, trailing: bool) -> usize {
        let offset = self.document.clamp_offset(offset);
        self.document
            .containing_collapsed_fold(offset)
            .map(|fold| {
                if trailing {
                    fold.hidden_range.end
                } else {
                    fold.hidden_range.start
                }
            })
            .unwrap_or(offset)
    }

    fn normalize_selection_for_folds(&mut self) {
        let cursor = self.visible_offset(self.cursor(), false);
        if self.selection.range.is_empty() {
            self.selection.range = cursor..cursor;
            return;
        }
        self.selection.range.start = self.visible_offset(self.selection.range.start, false);
        self.selection.range.end = self.visible_offset(self.selection.range.end, true);
    }

    fn reveal_cursor(&self) {
        let Some(viewport) = self.viewport_bounds else {
            return;
        };
        let (display_row, display_offset) = self
            .document
            .display_point_for_offset(self.cursor(), self.selection.reversed);
        let mut scroll_offset = self.scroll_handle.offset();
        if let Some(layout) = self.visible_layouts.iter().find(|layout| {
            layout.display_row == display_row
                && layout.display_start <= display_offset
                && display_offset <= layout.display_end
        }) {
            if layout.text_bounds.top() < viewport.top() {
                scroll_offset.y += viewport.top() - layout.text_bounds.top();
            } else if layout.text_bounds.bottom() > viewport.bottom() {
                scroll_offset.y -= layout.text_bounds.bottom() - viewport.bottom();
            }
            let cursor_x = layout.text_bounds.left()
                + layout
                    .line
                    .x_for_index(display_offset.saturating_sub(layout.display_start));
            let text_viewport_left = self
                .gutter_bounds
                .map_or(viewport.left(), |gutter| gutter.right());
            if cursor_x < text_viewport_left {
                scroll_offset.x += text_viewport_left - cursor_x;
            } else if cursor_x > viewport.right() - gpui::px(20.0) {
                scroll_offset.x -= cursor_x - (viewport.right() - gpui::px(20.0));
            }
        } else {
            let target_y = EDITOR_LINE_HEIGHT * display_row as f32;
            scroll_offset.y = -(target_y - viewport.size.height / 2.0);
        }
        let max = self.scroll_handle.max_offset();
        scroll_offset.x = scroll_offset.x.clamp(-max.width, gpui::px(0.0));
        scroll_offset.y = scroll_offset.y.clamp(-max.height, gpui::px(0.0));
        self.scroll_handle.set_offset(scroll_offset);
    }

    fn replace_selection(&mut self, text: &str, cx: &mut Context<Self>) {
        let range = self.selection.range.clone();
        self.replace_range(range, text, true, cx);
    }

    fn replace_typed_text(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if self.marked_range.is_none() && range.is_empty() && text.chars().count() == 1 {
            let typed = text.chars().next().unwrap();
            if is_closing_delimiter(typed) && self.document.text()[range.start..].starts_with(typed)
            {
                self.move_to(range.start + typed.len_utf8(), cx);
                return;
            }
            if matches!(typed, '}' | ']') {
                let row = self.document.point_for_offset(range.start).row;
                let line_start = self.document.line_starts()[row];
                let prefix = &self.document.text()[line_start..range.start];
                if !prefix.is_empty()
                    && prefix
                        .chars()
                        .all(|character| matches!(character, ' ' | '\t'))
                {
                    let keep = if prefix.ends_with('\t') {
                        prefix.len() - 1
                    } else {
                        prefix.len().saturating_sub(TAB_SIZE)
                    };
                    let replacement = format!("{}{typed}", &prefix[..keep]);
                    self.replace_range(line_start..range.start, &replacement, true, cx);
                    return;
                }
            }
        }

        if self.marked_range.is_none()
            && text.chars().count() == 1
            && let Some(close) = text.chars().next().and_then(closing_delimiter)
        {
            let start = range.start;
            let selected = self.document.text()[range.clone()].to_string();
            let replacement = format!("{text}{selected}{close}");
            self.replace_range(range, &replacement, true, cx);
            self.selection = if selected.is_empty() {
                Selection {
                    range: start + text.len()..start + text.len(),
                    reversed: false,
                }
            } else {
                Selection {
                    range: start + text.len()..start + text.len() + selected.len(),
                    reversed: false,
                }
            };
            if let Some(edit) = self.undo_stack.last_mut() {
                edit.after = self.selection.clone();
            }
            cx.notify();
            return;
        }

        self.replace_range(range, text, true, cx);
    }

    fn replace_range(
        &mut self,
        range: Range<usize>,
        text: &str,
        record_undo: bool,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let before = self.selection.clone();
        let start = range.start;
        let old_text = self.document.replace(range, text);
        let cursor = start + text.len();
        self.selection = Selection {
            range: cursor..cursor,
            reversed: false,
        };
        self.marked_range = None;
        self.preferred_column = None;
        if record_undo {
            push_edit_history(
                &mut self.undo_stack,
                Edit {
                    start,
                    old_text,
                    new_text: text.to_string(),
                    before,
                    after: self.selection.clone(),
                },
            );
            self.redo_stack.clear();
        }
        self.refresh_search_matches(cx);
        self.reveal_cursor();
        cx.notify();
        cx.emit(CodeEditorEvent::Change);
    }

    fn previous_grapheme(&self, offset: usize) -> usize {
        self.document.text()[..offset]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn next_grapheme(&self, offset: usize) -> usize {
        let text = self.document.text();
        text[offset..]
            .grapheme_indices(true)
            .find_map(|(index, _)| (index > 0).then_some(offset + index))
            .unwrap_or(text.len())
    }

    fn previous_word(&self, offset: usize) -> usize {
        let prefix = &self.document.text()[..offset];
        let mut boundary = 0;
        for (index, word) in prefix.split_word_bound_indices() {
            if !word.trim().is_empty() {
                boundary = index;
            }
        }
        boundary
    }

    fn next_word(&self, offset: usize) -> usize {
        let text = self.document.text();
        let suffix = &text[offset..];
        let mut saw_word = false;
        for (index, word) in suffix.split_word_bound_indices() {
            if word.trim().is_empty() {
                if saw_word {
                    return offset + index;
                }
            } else {
                saw_word = true;
            }
        }
        text.len()
    }

    fn vertical_offset(&mut self, delta: isize) -> usize {
        let display_point = self
            .document
            .display_point_for_offset(self.cursor(), self.selection.reversed);
        if let Some(current_index) = self.visible_layouts.iter().position(|layout| {
            layout.display_row == display_point.0
                && layout.display_start <= display_point.1
                && display_point.1 <= layout.display_end
        }) {
            let preferred = *self
                .preferred_column
                .get_or_insert(display_point.1 - self.visible_layouts[current_index].display_start);
            let target_index = (current_index as isize + delta)
                .clamp(0, self.visible_layouts.len().saturating_sub(1) as isize)
                as usize;
            if target_index != current_index {
                let target = &self.visible_layouts[target_index];
                let display_offset = target.display_start
                    + preferred.min(target.display_end.saturating_sub(target.display_start));
                return self.document.source_offset_for_display_point(
                    target.display_row,
                    display_offset,
                    false,
                );
            }
        }

        let point = self.document.point_for_offset(self.cursor());
        let preferred = *self.preferred_column.get_or_insert(point.column);
        let target_row = (point.row as isize + delta)
            .clamp(0, self.document.line_count().saturating_sub(1) as isize)
            as usize;
        self.document.offset_for_point(target_row, preferred)
    }

    fn page_row_count(&self) -> isize {
        self.viewport_bounds
            .map(|bounds| (bounds.size.height / EDITOR_LINE_HEIGHT).floor().max(1.0) as isize)
            .unwrap_or(20)
    }

    fn indentation_for_newline(&self) -> String {
        let point = self.document.point_for_offset(self.cursor());
        let line = &self.document.text()[self.document.line_range(point.row)];
        let indent: String = line
            .chars()
            .take_while(|character| matches!(character, ' ' | '\t'))
            .collect();
        let before_cursor = &self.document.text()[..self.cursor()];
        let extra = before_cursor
            .chars()
            .next_back()
            .is_some_and(|character| matches!(character, '{' | '['));
        if extra {
            format!("{indent}{}", " ".repeat(TAB_SIZE))
        } else {
            indent
        }
    }

    fn edit_selected_lines(&mut self, outdent: bool, cx: &mut Context<Self>) {
        let before = self.selection.clone();
        let cursor = self.cursor();
        let start_row = self.document.point_for_offset(before.range.start).row;
        let end_probe = if !before.range.is_empty()
            && before.range.end > 0
            && self
                .document
                .line_starts()
                .binary_search(&before.range.end)
                .is_ok()
        {
            self.previous_grapheme(before.range.end)
        } else {
            before.range.end
        };
        let end_row = self.document.point_for_offset(end_probe).row;
        let edit_start = self.document.line_starts()[start_row];
        let edit_end = self
            .document
            .line_starts()
            .get(end_row + 1)
            .copied()
            .unwrap_or(self.document.text().len());
        let source = &self.document.text()[edit_start..edit_end];
        let (replacement, first_removed) = transform_line_indentation(source, outdent);

        if replacement == source {
            return;
        }
        let had_selection = !before.range.is_empty();
        let replacement_len = replacement.len();
        self.replace_range(edit_start..edit_end, &replacement, true, cx);
        self.selection = if had_selection {
            Selection {
                range: edit_start..edit_start + replacement_len,
                reversed: before.reversed,
            }
        } else {
            let adjusted = if outdent {
                cursor.saturating_sub(first_removed.min(cursor - edit_start))
            } else {
                cursor + TAB_SIZE
            };
            Selection {
                range: adjusted..adjusted,
                reversed: false,
            }
        };
        if let Some(edit) = self.undo_stack.last_mut() {
            edit.after = self.selection.clone();
        }
        cx.notify();
    }

    pub(super) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(fold_start) = self
            .fold_hitboxes
            .iter()
            .find(|hitbox| hitbox.bounds.contains(&event.position))
            .map(|hitbox| hitbox.fold_start)
        {
            self.toggle_fold(fold_start, cx);
            cx.stop_propagation();
            return;
        }

        self.focus_handle.focus(window, cx);
        let offset = self.index_for_mouse_position(event.position);
        let clicked_gutter = self
            .gutter_bounds
            .is_some_and(|gutter| gutter.contains(&event.position));
        if clicked_gutter {
            self.selection = Selection {
                range: line_range_at(&self.document, offset),
                reversed: false,
            };
            self.selecting = true;
            self.preferred_column = None;
            cx.notify();
            return;
        }
        match event.click_count {
            1 if event.modifiers.shift => self.select_to(offset, cx),
            1 => self.move_to(offset, cx),
            2 => {
                self.selection = Selection {
                    range: word_range_at(self.document.text(), offset),
                    reversed: false,
                };
                self.preferred_column = None;
                cx.notify();
            }
            3 => {
                self.selection = Selection {
                    range: line_range_at(&self.document, offset),
                    reversed: false,
                };
                self.preferred_column = None;
                cx.notify();
            }
            4.. => self.select_all(&SelectAll, window, cx),
            _ => self.move_to(offset, cx),
        }
        self.selecting = true;
    }

    pub(super) fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selecting {
            if let Some(viewport) = self.viewport_bounds {
                let delta = selection_autoscroll_delta(event.position, viewport);
                if delta.x != gpui::px(0.0) || delta.y != gpui::px(0.0) {
                    let mut offset = self.scroll_handle.offset();
                    offset.x -= delta.x;
                    offset.y -= delta.y;
                    let max = self.scroll_handle.max_offset();
                    offset.x = offset.x.clamp(-max.width, gpui::px(0.0));
                    offset.y = offset.y.clamp(-max.height, gpui::px(0.0));
                    self.scroll_handle.set_offset(offset);
                }
            }
            self.select_to(self.index_for_mouse_position(event.position), cx);
        }
    }

    pub(super) fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        let Some(layout) = self
            .visible_layouts
            .iter()
            .find(|layout| {
                position.y >= layout.text_bounds.top() && position.y <= layout.text_bounds.bottom()
            })
            .or_else(|| {
                self.visible_layouts.iter().min_by(|a, b| {
                    let a_distance = (position.y - a.text_bounds.top()).abs();
                    let b_distance = (position.y - b.text_bounds.top()).abs();
                    a_distance
                        .partial_cmp(&b_distance)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
            })
        else {
            return 0;
        };
        let display_offset = layout
            .line
            .closest_index_for_x(position.x - layout.text_bounds.left())
            + layout.display_start;
        self.document
            .source_offset_for_display_point(layout.display_row, display_offset, false)
    }

    pub(super) fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.selection.range.is_empty() {
            let cursor = self.cursor();
            if cursor > 0
                && cursor < self.document.text().len()
                && matching_pair(
                    self.document.text()[..cursor].chars().next_back(),
                    self.document.text()[cursor..].chars().next(),
                )
            {
                let start = self.previous_grapheme(cursor);
                let end = self.next_grapheme(cursor);
                self.selection.range = start..end;
                self.replace_selection("", cx);
                return;
            }

            let point = self.document.point_for_offset(cursor);
            let line_start = self.document.line_starts()[point.row];
            if self.document.text()[line_start..cursor]
                .chars()
                .all(|character| character == ' ')
            {
                let remove = (cursor - line_start).min(TAB_SIZE);
                self.selection.range = cursor - remove..cursor;
                self.replace_selection("", cx);
                return;
            }
            self.selection.range = self.previous_grapheme(cursor)..cursor;
        }
        self.replace_selection("", cx);
    }

    pub(super) fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.selection.range.is_empty() {
            let cursor = self.cursor();
            self.selection.range = cursor..self.next_grapheme(cursor);
        }
        self.replace_selection("", cx);
    }

    pub(super) fn delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        if self.selection.range.is_empty() {
            let cursor = self.cursor();
            let row = self.document.point_for_offset(cursor).row;
            let line_start = self.document.line_starts()[row];
            self.selection.range = if cursor == line_start && cursor > 0 {
                self.previous_grapheme(cursor)..cursor
            } else {
                line_start..cursor
            };
        }
        self.replace_selection("", cx);
    }

    pub(super) fn delete_to_line_end(
        &mut self,
        _: &DeleteToLineEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        if self.selection.range.is_empty() {
            let cursor = self.cursor();
            let row = self.document.point_for_offset(cursor).row;
            let line_end = self.document.line_end(row);
            self.selection.range = if cursor == line_end && cursor < self.document.text().len() {
                cursor..self.next_grapheme(cursor)
            } else {
                cursor..line_end
            };
        }
        self.replace_selection("", cx);
    }

    pub(super) fn delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        if self.selection.range.is_empty() {
            let cursor = self.cursor();
            self.selection.range = self.previous_word(cursor)..cursor;
        }
        self.replace_selection("", cx);
    }

    pub(super) fn delete_word_right(
        &mut self,
        _: &DeleteWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        if self.selection.range.is_empty() {
            let cursor = self.cursor();
            self.selection.range = cursor..self.next_word(cursor);
        }
        self.replace_selection("", cx);
    }

    pub(super) fn move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        let offset = if self.selection.range.is_empty() {
            self.previous_grapheme(self.cursor())
        } else {
            self.selection.range.start
        };
        self.move_to(offset, cx);
    }

    pub(super) fn move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        let offset = if self.selection.range.is_empty() {
            self.next_grapheme(self.cursor())
        } else {
            self.selection.range.end
        };
        self.move_to(offset, cx);
    }

    pub(super) fn move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self.vertical_offset(-1);
        self.move_to(offset, cx);
    }

    pub(super) fn move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self.vertical_offset(1);
        self.move_to(offset, cx);
    }

    pub(super) fn move_page_up(&mut self, _: &MovePageUp, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self.vertical_offset(-self.page_row_count());
        self.move_to(offset, cx);
    }

    pub(super) fn move_page_down(
        &mut self,
        _: &MovePageDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.vertical_offset(self.page_row_count());
        self.move_to(offset, cx);
    }

    pub(super) fn move_home(&mut self, _: &MoveHome, _: &mut Window, cx: &mut Context<Self>) {
        let point = self.document.point_for_offset(self.cursor());
        let line_start = self.document.line_starts()[point.row];
        let first_content = first_non_whitespace_offset(&self.document, point.row);
        self.move_to(
            if self.cursor() == first_content {
                line_start
            } else {
                first_content
            },
            cx,
        );
    }

    pub(super) fn move_end(&mut self, _: &MoveEnd, _: &mut Window, cx: &mut Context<Self>) {
        let point = self.document.point_for_offset(self.cursor());
        self.move_to(self.document.line_end(point.row), cx);
    }

    pub(super) fn move_to_start(
        &mut self,
        _: &MoveToStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(0, cx);
    }

    pub(super) fn move_to_end(&mut self, _: &MoveToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.document.text().len(), cx);
    }

    pub(super) fn move_word_left(
        &mut self,
        _: &MoveWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(self.previous_word(self.cursor()), cx);
    }

    pub(super) fn move_word_right(
        &mut self,
        _: &MoveWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(self.next_word(self.cursor()), cx);
    }

    pub(super) fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_grapheme(self.cursor()), cx);
    }

    pub(super) fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_grapheme(self.cursor()), cx);
    }

    pub(super) fn select_word_left(
        &mut self,
        _: &SelectWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.previous_word(self.cursor()), cx);
    }

    pub(super) fn select_word_right(
        &mut self,
        _: &SelectWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.next_word(self.cursor()), cx);
    }

    pub(super) fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self.vertical_offset(-1);
        self.select_to(offset, cx);
    }

    pub(super) fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self.vertical_offset(1);
        self.select_to(offset, cx);
    }

    pub(super) fn select_page_up(
        &mut self,
        _: &SelectPageUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.vertical_offset(-self.page_row_count());
        self.select_to(offset, cx);
    }

    pub(super) fn select_page_down(
        &mut self,
        _: &SelectPageDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.vertical_offset(self.page_row_count());
        self.select_to(offset, cx);
    }

    pub(super) fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        let row = self.document.point_for_offset(self.cursor()).row;
        let line_start = self.document.line_starts()[row];
        let first_content = first_non_whitespace_offset(&self.document, row);
        self.select_to(
            if self.cursor() == first_content {
                line_start
            } else {
                first_content
            },
            cx,
        );
    }

    pub(super) fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        let row = self.document.point_for_offset(self.cursor()).row;
        self.select_to(self.document.line_end(row), cx);
    }

    pub(super) fn select_to_start(
        &mut self,
        _: &SelectToStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(0, cx);
    }

    pub(super) fn select_to_end(
        &mut self,
        _: &SelectToEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.document.text().len(), cx);
    }

    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selection = Selection {
            range: 0..self.document.text().len(),
            reversed: false,
        };
        cx.notify();
    }

    pub(super) fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let indent = self.indentation_for_newline();
        let cursor = self.cursor();
        let current_indent: String = indent
            .chars()
            .take(indent.len().saturating_sub(TAB_SIZE))
            .collect();
        let between_pair = self.selection.range.is_empty()
            && cursor > 0
            && cursor < self.document.text().len()
            && matching_pair(
                self.document.text()[..cursor].chars().next_back(),
                self.document.text()[cursor..].chars().next(),
            );
        if between_pair {
            let insertion = format!("\n{indent}\n{current_indent}");
            let inner_cursor = cursor + 1 + indent.len();
            self.replace_selection(&insertion, cx);
            self.selection = Selection {
                range: inner_cursor..inner_cursor,
                reversed: false,
            };
            if let Some(edit) = self.undo_stack.last_mut() {
                edit.after = self.selection.clone();
            }
            cx.notify();
        } else {
            self.replace_selection(&format!("\n{indent}"), cx);
        }
    }

    pub(super) fn tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.selection.range.is_empty() {
            self.replace_selection(&" ".repeat(TAB_SIZE), cx);
        } else {
            self.edit_selected_lines(false, cx);
        }
    }

    pub(super) fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.edit_selected_lines(true, cx);
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.document.text()[self.selection.range.clone()].to_string(),
            ));
        }
    }

    pub(super) fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if !self.selection.range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.document.text()[self.selection.range.clone()].to_string(),
            ));
            self.replace_selection("", cx);
        }
    }

    pub(super) fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_selection(&text, cx);
        }
    }

    pub(super) fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(edit) = self.undo_stack.pop() else {
            return;
        };
        self.document
            .replace(edit.start..edit.start + edit.new_text.len(), &edit.old_text);
        self.selection = edit.before.clone();
        push_edit_history(&mut self.redo_stack, edit);
        self.refresh_search_matches(cx);
        cx.notify();
        cx.emit(CodeEditorEvent::Change);
    }

    pub(super) fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(edit) = self.redo_stack.pop() else {
            return;
        };
        self.document
            .replace(edit.start..edit.start + edit.old_text.len(), &edit.new_text);
        self.selection = edit.after.clone();
        push_edit_history(&mut self.undo_stack, edit);
        self.refresh_search_matches(cx);
        cx.notify();
        cx.emit(CodeEditorEvent::Change);
    }

    pub(super) fn expand_all_action(
        &mut self,
        _: &ExpandAllFolds,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.expand_all_folds(cx);
    }

    pub(super) fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        window.show_character_palette();
    }

    pub(super) fn find_action(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.trigger_search(window, cx);
    }

    pub(super) fn find_next_action(
        &mut self,
        _: &FindNext,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_search_match(1, cx);
    }

    pub(super) fn find_previous_action(
        &mut self,
        _: &FindPrevious,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_search_match(-1, cx);
    }

    pub(super) fn close_search_action(
        &mut self,
        _: &CloseSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_search(window, cx);
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for character in self.document.text().chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += character.len_utf16();
            utf8_offset += character.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        self.document.text()[..self.document.clamp_offset(offset)]
            .chars()
            .map(char::len_utf16)
            .sum()
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }
}

fn find_matches(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    text.match_indices(query)
        .map(|(start, matched)| start..start + matched.len())
        .collect()
}

fn word_range_at(text: &str, offset: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let offset = offset.min(text.len());
    let probe = if offset == text.len() {
        text[..offset]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index)
    } else {
        offset
    };
    text.split_word_bound_indices()
        .find_map(|(start, segment)| {
            let end = start + segment.len();
            (start <= probe && probe < end).then_some(start..end)
        })
        .unwrap_or(offset..offset)
}

fn line_range_at(document: &EditorDocument, offset: usize) -> Range<usize> {
    let row = document.point_for_offset(offset).row;
    let start = document.line_starts()[row];
    let end = document
        .line_starts()
        .get(row + 1)
        .copied()
        .unwrap_or(document.text().len());
    start..end
}

fn first_non_whitespace_offset(document: &EditorDocument, row: usize) -> usize {
    let range = document.line_range(row);
    range.start
        + document.text()[range.clone()]
            .char_indices()
            .find_map(|(offset, character)| (!character.is_whitespace()).then_some(offset))
            .unwrap_or(range.len())
}

fn closing_delimiter(open: char) -> Option<char> {
    match open {
        '{' => Some('}'),
        '[' => Some(']'),
        '(' => Some(')'),
        '"' => Some('"'),
        '\'' => Some('\''),
        '`' => Some('`'),
        _ => None,
    }
}

fn is_closing_delimiter(character: char) -> bool {
    matches!(character, '}' | ']' | ')' | '"' | '\'' | '`')
}

fn matching_pair(left: Option<char>, right: Option<char>) -> bool {
    left.and_then(closing_delimiter) == right
}

fn transform_line_indentation(source: &str, outdent: bool) -> (String, usize) {
    let mut replacement = String::with_capacity(source.len() + TAB_SIZE * source.lines().count());
    let mut first_removed = 0;
    for (index, line) in source.split_inclusive('\n').enumerate() {
        if outdent {
            let remove = if line.starts_with('\t') {
                1
            } else {
                line.bytes()
                    .take(TAB_SIZE)
                    .take_while(|byte| *byte == b' ')
                    .count()
            };
            if index == 0 {
                first_removed = remove;
            }
            replacement.push_str(&line[remove..]);
        } else {
            replacement.push_str(&" ".repeat(TAB_SIZE));
            replacement.push_str(line);
        }
    }
    (replacement, first_removed)
}

fn selection_autoscroll_delta(position: Point<Pixels>, viewport: Bounds<Pixels>) -> Point<Pixels> {
    let vertical_margin = gpui::px(20.0).min(viewport.size.height / 3.0);
    let horizontal_margin = gpui::px(28.0).min(viewport.size.width / 3.0);
    let top = viewport.top() + vertical_margin;
    let bottom = viewport.bottom() - vertical_margin;
    let left = viewport.left() + horizontal_margin;
    let right = viewport.right() - horizontal_margin;
    let scale = |distance: Pixels| (distance * 0.35).clamp(gpui::px(1.0), gpui::px(42.0));

    Point::new(
        if position.x < left {
            -scale(left - position.x)
        } else if position.x > right {
            scale(position.x - right)
        } else {
            gpui::px(0.0)
        },
        if position.y < top {
            -scale(top - position.y)
        } else if position.y > bottom {
            scale(position.y - bottom)
        } else {
            gpui::px(0.0)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{
        Edit, EditorDocument, MAX_EDIT_HISTORY_ENTRIES, Selection, find_matches, line_range_at,
        push_edit_history, selection_autoscroll_delta, transform_line_indentation, word_range_at,
    };
    use gpui::{Bounds, point, px, size};

    #[test]
    fn search_ranges_are_utf8_byte_offsets() {
        assert_eq!(find_matches("💝 key 💝", "key"), vec![5..8]);
        assert_eq!(find_matches("💝 key 💝", "💝"), vec![0..4, 9..13]);
    }

    #[test]
    fn double_click_ranges_select_words_and_punctuation() {
        let text = "alpha: 💝value";
        assert_eq!(word_range_at(text, 2), 0..5);
        assert_eq!(word_range_at(text, 5), 5..6);
        assert_eq!(word_range_at(text, 11), 11..16);
    }

    #[test]
    fn triple_click_range_includes_the_line_ending() {
        let document = EditorDocument::new("first\nsecond\nthird");
        assert_eq!(line_range_at(&document, 8), 6..13);
        assert_eq!(line_range_at(&document, 14), 13..18);
    }

    #[test]
    fn delimiter_pairs_cover_json_and_common_code_text() {
        assert!(super::matching_pair(Some('{'), Some('}')));
        assert!(super::matching_pair(Some('"'), Some('"')));
        assert!(!super::matching_pair(Some('['), Some('}')));
    }

    #[test]
    fn selected_lines_indent_and_outdent_as_one_edit() {
        let source = "alpha\n  beta\n";
        let (indented, _) = transform_line_indentation(source, false);
        assert_eq!(indented, "  alpha\n    beta\n");
        let (outdented, first_removed) = transform_line_indentation(&indented, true);
        assert_eq!(outdented, source);
        assert_eq!(first_removed, 2);
    }

    #[test]
    fn edit_history_drops_oldest_entries_at_the_limit() {
        let mut history = Vec::new();
        for start in 0..MAX_EDIT_HISTORY_ENTRIES + 5 {
            push_edit_history(
                &mut history,
                Edit {
                    start,
                    old_text: String::new(),
                    new_text: "x".to_string(),
                    before: Selection {
                        range: start..start,
                        reversed: false,
                    },
                    after: Selection {
                        range: start + 1..start + 1,
                        reversed: false,
                    },
                },
            );
        }

        assert_eq!(history.len(), MAX_EDIT_HISTORY_ENTRIES);
        assert_eq!(history.first().unwrap().start, 5);
        assert_eq!(history.last().unwrap().start, MAX_EDIT_HISTORY_ENTRIES + 4);
    }

    #[test]
    fn drag_selection_scrolls_near_and_beyond_viewport_edges() {
        let viewport = Bounds::new(point(px(0.0), px(0.0)), size(px(400.0), px(300.0)));
        assert_eq!(
            selection_autoscroll_delta(point(px(200.0), px(150.0)), viewport),
            point(px(0.0), px(0.0))
        );
        let below = selection_autoscroll_delta(point(px(200.0), px(340.0)), viewport);
        assert!(below.y > px(0.0));
        let above = selection_autoscroll_delta(point(px(200.0), px(-40.0)), viewport);
        assert!(above.y < px(0.0));
    }
}

impl Focusable for CodeEditorState {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<CodeEditorEvent> for CodeEditorState {}

impl EntityInputHandler for CodeEditorState {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.document.text()[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selection.range),
            reversed: self.selection.reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selection.range.clone());
        self.replace_typed_text(range, new_text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selection.range.clone());
        let start = range.start;
        self.replace_range(range, new_text, true, cx);
        self.marked_range = (!new_text.is_empty()).then_some(start..start + new_text.len());
        if let Some(selected) = new_selected_range_utf16 {
            let selected = self.range_from_utf16(&selected);
            self.selection.range = start + selected.start..start + selected.end;
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let (row, offset) = self.document.display_point_for_offset(range.start, false);
        let layout = self.visible_layouts.iter().find(|layout| {
            layout.display_row == row
                && layout.display_start <= offset
                && offset <= layout.display_end
        })?;
        let local_offset = offset.saturating_sub(layout.display_start);
        let x = layout.text_bounds.left() + layout.line.x_for_index(local_offset);
        Some(Bounds::new(
            Point::new(x, layout.text_bounds.top()),
            gpui::size(gpui::px(1.), layout.text_bounds.size.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.offset_to_utf16(self.index_for_mouse_position(point)))
    }
}
