use std::collections::HashSet;
use std::ops::Range;

use tree_sitter::{
    InputEdit, Language, Node, Parser, Point, Query, QueryCursor, StreamingIterator, Tree,
};

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CodeLanguage {
    #[default]
    PlainText,
    Json,
    Html,
    Xml,
    Css,
    JavaScript,
}

impl CodeLanguage {
    pub fn from_content_type(content_type: Option<&str>) -> Self {
        let mime = content_type
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();

        if mime == "application/json" || mime == "text/json" || mime.ends_with("+json") {
            Self::Json
        } else if mime == "text/html" || mime == "application/xhtml+xml" {
            Self::Html
        } else if mime == "application/xml" || mime == "text/xml" || mime.ends_with("+xml") {
            Self::Xml
        } else if mime == "text/css" {
            Self::Css
        } else if mime.contains("javascript") || mime.contains("ecmascript") {
            Self::JavaScript
        } else {
            Self::PlainText
        }
    }

    fn grammar(self) -> Option<(Language, &'static str)> {
        match self {
            Self::PlainText => None,
            Self::Json => Some((
                tree_sitter_json::LANGUAGE.into(),
                tree_sitter_json::HIGHLIGHTS_QUERY,
            )),
            Self::Html => Some((
                tree_sitter_html::LANGUAGE.into(),
                tree_sitter_html::HIGHLIGHTS_QUERY,
            )),
            Self::Xml => Some((
                tree_sitter_xml::LANGUAGE_XML.into(),
                tree_sitter_xml::XML_HIGHLIGHT_QUERY,
            )),
            Self::Css => Some((
                tree_sitter_css::LANGUAGE.into(),
                tree_sitter_css::HIGHLIGHTS_QUERY,
            )),
            Self::JavaScript => Some((
                tree_sitter_javascript::LANGUAGE.into(),
                tree_sitter_javascript::HIGHLIGHT_QUERY,
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SyntaxKind {
    Property,
    Attribute,
    String,
    Number,
    Boolean,
    Constant,
    Escape,
    Comment,
    Keyword,
    Tag,
    Function,
    Type,
    Variable,
    Operator,
    Punctuation,
    Embedded,
    TextLiteral,
}

impl SyntaxKind {
    pub fn theme_name(self) -> &'static str {
        match self {
            Self::Property => "property",
            Self::Attribute => "attribute",
            Self::String => "string",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Constant => "constant",
            Self::Escape => "string.escape",
            Self::Comment => "comment",
            Self::Keyword => "keyword",
            Self::Tag => "tag",
            Self::Function => "function",
            Self::Type => "type",
            Self::Variable => "variable",
            Self::Operator => "operator",
            Self::Punctuation => "punctuation",
            Self::Embedded => "embedded",
            Self::TextLiteral => "text.literal",
        }
    }

    fn from_capture(capture: &str) -> Option<Self> {
        let kind = if capture == "string.special.key" || capture.starts_with("property") {
            Self::Property
        } else if capture.starts_with("attribute") {
            Self::Attribute
        } else if capture == "boolean" {
            Self::Boolean
        } else if capture.starts_with("comment") {
            Self::Comment
        } else if capture.starts_with("constant") {
            Self::Constant
        } else if capture.starts_with("constructor") || capture.starts_with("function") {
            Self::Function
        } else if capture.starts_with("embedded") {
            Self::Embedded
        } else if capture == "escape" || capture.starts_with("string.escape") {
            Self::Escape
        } else if capture.starts_with("string") {
            Self::String
        } else if capture.starts_with("keyword") || capture.starts_with("preproc") {
            Self::Keyword
        } else if capture.starts_with("number") {
            Self::Number
        } else if capture.starts_with("operator") {
            Self::Operator
        } else if capture.starts_with("punctuation") {
            Self::Punctuation
        } else if capture.starts_with("tag") {
            Self::Tag
        } else if capture.starts_with("type") {
            Self::Type
        } else if capture.starts_with("variable") {
            Self::Variable
        } else if capture.starts_with("markup") || capture == "text.literal" {
            Self::TextLiteral
        } else {
            return None;
        };
        Some(kind)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyntaxSpan {
    pub range: Range<usize>,
    pub kind: SyntaxKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FoldKind {
    Object,
    Array,
    Element,
    Block,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FoldRegion {
    /// The complete JSON object/array, including its delimiters.
    pub range: Range<usize>,
    /// The range replaced by the inline placeholder. Delimiters remain visible.
    pub hidden_range: Range<usize>,
    pub start_row: usize,
    pub end_row: usize,
    pub kind: FoldKind,
    pub child_count: usize,
    pub placeholder: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DisplaySegment {
    Source {
        display_range: Range<usize>,
        source_range: Range<usize>,
    },
    Fold {
        display_range: Range<usize>,
        source_range: Range<usize>,
        fold_start: usize,
    },
}

impl DisplaySegment {
    pub fn display_range(&self) -> &Range<usize> {
        match self {
            Self::Source { display_range, .. } | Self::Fold { display_range, .. } => display_range,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisplayLine {
    pub text: String,
    pub source_row: usize,
    pub segments: Vec<DisplaySegment>,
}

impl DisplayLine {
    fn new(source_row: usize) -> Self {
        Self {
            text: String::new(),
            source_row,
            segments: Vec::new(),
        }
    }
}

/// Editable, tree-sitter-backed document model.
///
/// Source positions always use UTF-8 byte offsets. Tree-sitter, syntax spans, folds,
/// selections, and display mappings therefore share one coordinate system.
pub struct EditorDocument {
    language: CodeLanguage,
    parser: Option<Parser>,
    highlight_query: Option<Query>,
    tree: Option<Tree>,
    text: String,
    line_starts: Vec<usize>,
    folds: Vec<FoldRegion>,
    syntax_spans: Vec<SyntaxSpan>,
    syntax_spans_by_row: Vec<Vec<SyntaxSpan>>,
    collapsed_starts: HashSet<usize>,
    display_lines: Vec<DisplayLine>,
    max_display_columns: usize,
}

impl EditorDocument {
    #[cfg(test)]
    pub fn new(text: impl Into<String>) -> Self {
        Self::with_language(text, CodeLanguage::Json)
    }

    pub fn with_language(text: impl Into<String>, language: CodeLanguage) -> Self {
        let (parser, highlight_query) = if let Some((grammar, highlights)) = language.grammar() {
            let mut parser = Parser::new();
            parser
                .set_language(&grammar)
                .expect("bundled tree-sitter grammar should load");
            let query = Query::new(&grammar, highlights)
                .expect("bundled tree-sitter highlight query should compile");
            (Some(parser), Some(query))
        } else {
            (None, None)
        };
        let mut document = Self {
            language,
            parser,
            highlight_query,
            tree: None,
            text: text.into(),
            line_starts: vec![0],
            folds: Vec::new(),
            syntax_spans: Vec::new(),
            syntax_spans_by_row: Vec::new(),
            collapsed_starts: HashSet::new(),
            display_lines: Vec::new(),
            max_display_columns: 0,
        };
        document.reparse(None);
        document
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn line_starts(&self) -> &[usize] {
        &self.line_starts
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    #[cfg(test)]
    pub fn folds(&self) -> &[FoldRegion] {
        &self.folds
    }

    #[cfg(test)]
    pub fn syntax_spans(&self) -> &[SyntaxSpan] {
        &self.syntax_spans
    }

    pub fn syntax_spans_for_row(&self, row: usize) -> &[SyntaxSpan] {
        self.syntax_spans_by_row.get(row).map_or(&[], Vec::as_slice)
    }

    pub fn display_lines(&self) -> &[DisplayLine] {
        &self.display_lines
    }

    pub fn max_display_columns(&self) -> usize {
        self.max_display_columns
    }

    pub fn is_collapsed(&self, fold_start: usize) -> bool {
        self.collapsed_starts.contains(&fold_start)
    }

    pub fn fold_at_start(&self, fold_start: usize) -> Option<&FoldRegion> {
        self.folds
            .iter()
            .find(|fold| fold.range.start == fold_start)
    }

    pub fn fold_starting_on_row(&self, row: usize) -> Option<&FoldRegion> {
        self.folds
            .iter()
            .filter(|fold| fold.start_row == row)
            .max_by_key(|fold| fold.range.end - fold.range.start)
    }

    pub fn toggle_fold(&mut self, fold_start: usize) -> bool {
        if self.fold_at_start(fold_start).is_none() {
            return false;
        }
        if !self.collapsed_starts.remove(&fold_start) {
            self.collapsed_starts.insert(fold_start);
        }
        self.rebuild_display_lines();
        true
    }

    #[cfg(test)]
    pub fn collapse(&mut self, fold_start: usize) -> bool {
        if self.fold_at_start(fold_start).is_none() {
            return false;
        }
        let changed = self.collapsed_starts.insert(fold_start);
        if changed {
            self.rebuild_display_lines();
        }
        changed
    }

    pub fn expand_all(&mut self) {
        if !self.collapsed_starts.is_empty() {
            self.collapsed_starts.clear();
            self.rebuild_display_lines();
        }
    }

    pub fn replace(&mut self, range: Range<usize>, replacement: &str) -> String {
        let range = self.clamp_range_to_char_boundaries(range);
        let start_position = self.point_for_offset(range.start);
        let old_end_position = self.point_for_offset(range.end);
        let new_end_position = point_after_insert(start_position, replacement);
        let removed = self.text[range.clone()].to_string();
        let old_len = range.end - range.start;
        let delta = replacement.len() as isize - old_len as isize;

        let mut adjusted_collapsed = HashSet::new();
        for start in self.collapsed_starts.drain() {
            let Some(fold) = self.folds.iter().find(|fold| fold.range.start == start) else {
                continue;
            };
            if fold.range.end <= range.start {
                adjusted_collapsed.insert(start);
            } else if fold.range.start >= range.end {
                adjusted_collapsed.insert((start as isize + delta).max(0) as usize);
            }
        }
        self.collapsed_starts = adjusted_collapsed;

        let mut old_tree = self.tree.take();
        if let Some(tree) = &mut old_tree {
            tree.edit(&InputEdit {
                start_byte: range.start,
                old_end_byte: range.end,
                new_end_byte: range.start + replacement.len(),
                start_position,
                old_end_position,
                new_end_position,
            });
        }
        self.text.replace_range(range, replacement);
        self.reparse(old_tree.as_ref());
        removed
    }

    pub fn point_for_offset(&self, offset: usize) -> Point {
        let offset = self.clamp_offset(offset);
        let row = self
            .line_starts
            .partition_point(|line_start| *line_start <= offset)
            .saturating_sub(1);
        Point::new(row, offset - self.line_starts[row])
    }

    pub fn offset_for_point(&self, row: usize, column: usize) -> usize {
        let row = row.min(self.line_starts.len().saturating_sub(1));
        let line_start = self.line_starts[row];
        let line_end = self.line_end(row);
        self.floor_char_boundary((line_start + column).min(line_end))
    }

    pub fn line_range(&self, row: usize) -> Range<usize> {
        let row = row.min(self.line_starts.len().saturating_sub(1));
        self.line_starts[row]..self.line_end(row)
    }

    pub fn line_end(&self, row: usize) -> usize {
        self.line_starts
            .get(row + 1)
            .copied()
            .map(|offset| offset.saturating_sub(1))
            .unwrap_or(self.text.len())
    }

    pub fn clamp_offset(&self, offset: usize) -> usize {
        self.floor_char_boundary(offset.min(self.text.len()))
    }

    pub fn containing_collapsed_fold(&self, offset: usize) -> Option<&FoldRegion> {
        self.folds.iter().find(|fold| {
            self.collapsed_starts.contains(&fold.range.start)
                && fold.hidden_range.start < offset
                && offset < fold.hidden_range.end
        })
    }

    pub fn display_point_for_offset(&self, offset: usize, trailing_bias: bool) -> (usize, usize) {
        let offset = self.clamp_offset(offset);
        for (display_row, line) in self.display_lines.iter().enumerate() {
            for segment in &line.segments {
                match segment {
                    DisplaySegment::Source {
                        display_range,
                        source_range,
                    } if source_range.start <= offset && offset <= source_range.end => {
                        let local = offset.saturating_sub(source_range.start);
                        return (
                            display_row,
                            display_range.start + local.min(display_range.len()),
                        );
                    }
                    DisplaySegment::Fold {
                        display_range,
                        source_range,
                        ..
                    } if source_range.start <= offset && offset <= source_range.end => {
                        return (
                            display_row,
                            if trailing_bias {
                                display_range.end
                            } else {
                                display_range.start
                            },
                        );
                    }
                    _ => {}
                }
            }
        }

        let row = self.display_lines.len().saturating_sub(1);
        (
            row,
            self.display_lines
                .get(row)
                .map_or(0, |line| line.text.len()),
        )
    }

    pub fn source_offset_for_display_point(
        &self,
        display_row: usize,
        display_offset: usize,
        trailing_bias: bool,
    ) -> usize {
        let Some(line) = self.display_lines.get(display_row) else {
            return self.text.len();
        };
        let display_offset = display_offset.min(line.text.len());
        for segment in &line.segments {
            match segment {
                DisplaySegment::Source {
                    display_range,
                    source_range,
                } if display_range.start <= display_offset
                    && display_offset <= display_range.end =>
                {
                    let local = display_offset.saturating_sub(display_range.start);
                    return self.clamp_offset(source_range.start + local.min(source_range.len()));
                }
                DisplaySegment::Fold {
                    display_range,
                    source_range,
                    ..
                } if display_range.start <= display_offset
                    && display_offset <= display_range.end =>
                {
                    return if trailing_bias {
                        source_range.end
                    } else {
                        source_range.start
                    };
                }
                _ => {}
            }
        }
        self.line_end(line.source_row)
    }

    fn reparse(&mut self, old_tree: Option<&Tree>) {
        self.rebuild_line_starts();
        self.tree = self
            .parser
            .as_mut()
            .and_then(|parser| parser.parse(&self.text, old_tree));
        self.folds.clear();
        self.syntax_spans.clear();
        if let Some(tree) = &self.tree {
            collect_folds(tree.root_node(), &self.text, self.language, &mut self.folds);
            if let Some(query) = &self.highlight_query {
                collect_highlights(tree, query, &self.text, &mut self.syntax_spans);
            }
        }
        self.folds
            .sort_by_key(|fold| (fold.range.start, fold.range.end));
        self.syntax_spans
            .sort_by_key(|span| (span.range.start, span.range.end));
        self.syntax_spans.dedup();
        self.rebuild_syntax_rows();
        self.collapsed_starts
            .retain(|start| self.folds.iter().any(|fold| fold.range.start == *start));
        self.rebuild_display_lines();
    }

    fn rebuild_line_starts(&mut self) {
        self.line_starts.clear();
        self.line_starts.push(0);
        self.line_starts.extend(
            self.text
                .bytes()
                .enumerate()
                .filter_map(|(ix, byte)| (byte == b'\n').then_some(ix + 1)),
        );
    }

    fn rebuild_syntax_rows(&mut self) {
        self.syntax_spans_by_row = vec![Vec::new(); self.line_count()];
        for span in &self.syntax_spans {
            let start_row = self
                .line_starts
                .partition_point(|line_start| *line_start <= span.range.start)
                .saturating_sub(1);
            let inclusive_end = span.range.end.saturating_sub(1);
            let end_row = self
                .line_starts
                .partition_point(|line_start| *line_start <= inclusive_end)
                .saturating_sub(1);
            for row in start_row..=end_row.min(self.line_count().saturating_sub(1)) {
                self.syntax_spans_by_row[row].push(span.clone());
            }
        }
    }

    fn rebuild_display_lines(&mut self) {
        let collapsed = self.visible_collapsed_folds();
        let mut lines = vec![DisplayLine::new(0)];
        let mut source_cursor = 0;

        for fold in collapsed {
            append_source(
                &self.text,
                &self.line_starts,
                source_cursor..fold.hidden_range.start,
                &mut lines,
            );
            let line = lines.last_mut().expect("display always has a line");
            let display_start = line.text.len();
            line.text.push_str(&fold.placeholder);
            let display_end = line.text.len();
            line.segments.push(DisplaySegment::Fold {
                display_range: display_start..display_end,
                source_range: fold.hidden_range.clone(),
                fold_start: fold.range.start,
            });
            source_cursor = fold.hidden_range.end;
        }

        append_source(
            &self.text,
            &self.line_starts,
            source_cursor..self.text.len(),
            &mut lines,
        );
        self.display_lines = lines;
        self.max_display_columns = self
            .display_lines
            .iter()
            .map(|line| line.text.chars().count())
            .max()
            .unwrap_or(0);
    }

    fn visible_collapsed_folds(&self) -> Vec<FoldRegion> {
        let mut folds: Vec<_> = self
            .folds
            .iter()
            .filter(|fold| self.collapsed_starts.contains(&fold.range.start))
            .cloned()
            .collect();
        folds.sort_by_key(|fold| (fold.hidden_range.start, usize::MAX - fold.hidden_range.end));

        let mut visible: Vec<FoldRegion> = Vec::new();
        for fold in folds {
            if visible
                .last()
                .is_some_and(|outer| fold.hidden_range.start < outer.hidden_range.end)
            {
                continue;
            }
            visible.push(fold);
        }
        visible
    }

    fn clamp_range_to_char_boundaries(&self, range: Range<usize>) -> Range<usize> {
        let start = self.floor_char_boundary(range.start.min(self.text.len()));
        let end = self.ceil_char_boundary(range.end.min(self.text.len()));
        start.min(end)..end
    }

    fn floor_char_boundary(&self, mut offset: usize) -> usize {
        while offset > 0 && !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    fn ceil_char_boundary(&self, mut offset: usize) -> usize {
        while offset < self.text.len() && !self.text.is_char_boundary(offset) {
            offset += 1;
        }
        offset
    }
}

fn point_after_insert(start: Point, replacement: &str) -> Point {
    let newline_count = replacement.bytes().filter(|byte| *byte == b'\n').count();
    if newline_count == 0 {
        Point::new(start.row, start.column + replacement.len())
    } else {
        Point::new(
            start.row + newline_count,
            replacement
                .rsplit_once('\n')
                .map_or(0, |(_, suffix)| suffix.len()),
        )
    }
}

fn append_source(
    text: &str,
    line_starts: &[usize],
    range: Range<usize>,
    lines: &mut Vec<DisplayLine>,
) {
    if range.is_empty() {
        return;
    }
    let mut cursor = range.start;
    while cursor < range.end {
        let newline = text[cursor..range.end].find('\n').map(|ix| cursor + ix);
        let chunk_end = newline.unwrap_or(range.end);
        if chunk_end > cursor {
            let line = lines.last_mut().expect("display always has a line");
            let display_start = line.text.len();
            line.text.push_str(&text[cursor..chunk_end]);
            let display_end = line.text.len();
            line.segments.push(DisplaySegment::Source {
                display_range: display_start..display_end,
                source_range: cursor..chunk_end,
            });
        }
        if let Some(newline) = newline {
            // A collapsed segment can skip many physical rows before this newline. Derive the
            // next row from the source offset instead of incrementing the visible row number.
            let source_row = line_starts.partition_point(|start| *start <= newline + 1) - 1;
            lines.push(DisplayLine::new(source_row));
            cursor = newline + 1;
        } else {
            cursor = chunk_end;
        }
    }
}

fn collect_folds(
    root: Node<'_>,
    source: &str,
    language: CodeLanguage,
    folds: &mut Vec<FoldRegion>,
) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.start_position().row < node.end_position().row
            && let Some(fold) = fold_for_node(node, language)
        {
            folds.push(fold);
        }

        let mut cursor = node.walk();
        stack.extend(
            node.children(&mut cursor)
                .filter(|child| child.end_byte() <= source.len()),
        );
    }
}

fn fold_for_node(node: Node<'_>, language: CodeLanguage) -> Option<FoldRegion> {
    match language {
        CodeLanguage::Json if matches!(node.kind(), "object" | "array") => {
            let kind = if node.kind() == "object" {
                FoldKind::Object
            } else {
                FoldKind::Array
            };
            let child_count = if kind == FoldKind::Object {
                let mut cursor = node.walk();
                node.named_children(&mut cursor)
                    .filter(|child| child.kind() == "pair")
                    .count()
            } else {
                node.named_child_count()
            };
            delimited_fold(node, kind, child_count, json_fold_noun(kind, child_count))
        }
        CodeLanguage::Html
            if matches!(node.kind(), "element" | "script_element" | "style_element") =>
        {
            element_fold(node, &["start_tag"], &["end_tag"])
        }
        CodeLanguage::Xml if node.kind() == "element" => element_fold(node, &["STag"], &["ETag"]),
        CodeLanguage::Css if node.kind() == "block" => {
            let child_count = node.named_child_count();
            delimited_fold(
                node,
                FoldKind::Block,
                child_count,
                count_noun(child_count, "rule", "rules"),
            )
        }
        CodeLanguage::JavaScript
            if matches!(
                node.kind(),
                "array" | "object" | "statement_block" | "class_body" | "switch_body"
            ) =>
        {
            let child_count = node.named_child_count();
            let fold_kind = match node.kind() {
                "array" => FoldKind::Array,
                "object" => FoldKind::Object,
                _ => FoldKind::Block,
            };
            let noun = match fold_kind {
                FoldKind::Object => count_noun(child_count, "property", "properties"),
                FoldKind::Array => count_noun(child_count, "item", "items"),
                FoldKind::Block => count_noun(child_count, "statement", "statements"),
                FoldKind::Element => unreachable!(),
            };
            delimited_fold(node, fold_kind, child_count, noun)
        }
        _ => None,
    }
}

fn delimited_fold(
    node: Node<'_>,
    kind: FoldKind,
    child_count: usize,
    noun: &'static str,
) -> Option<FoldRegion> {
    let range = node.byte_range();
    (range.end > range.start + 1).then(|| FoldRegion {
        range: range.clone(),
        hidden_range: range.start + 1..range.end - 1,
        start_row: node.start_position().row,
        end_row: node.end_position().row,
        kind,
        child_count,
        placeholder: format!(" {child_count} {noun} "),
    })
}

fn element_fold(node: Node<'_>, start_kinds: &[&str], end_kinds: &[&str]) -> Option<FoldRegion> {
    let mut cursor = node.walk();
    let children: Vec<_> = node.named_children(&mut cursor).collect();
    let start = children
        .iter()
        .find(|child| start_kinds.contains(&child.kind()))?;
    let end = children
        .iter()
        .rev()
        .find(|child| end_kinds.contains(&child.kind()))?;
    if start.end_byte() >= end.start_byte() {
        return None;
    }
    let child_count = children
        .iter()
        .filter(|child| !start_kinds.contains(&child.kind()) && !end_kinds.contains(&child.kind()))
        .count();
    Some(FoldRegion {
        range: node.byte_range(),
        hidden_range: start.end_byte()..end.start_byte(),
        start_row: node.start_position().row,
        end_row: node.end_position().row,
        kind: FoldKind::Element,
        child_count,
        placeholder: format!(
            " {child_count} {} ",
            count_noun(child_count, "node", "nodes")
        ),
    })
}

fn json_fold_noun(kind: FoldKind, count: usize) -> &'static str {
    match kind {
        FoldKind::Object => count_noun(count, "key", "keys"),
        FoldKind::Array => count_noun(count, "item", "items"),
        FoldKind::Element | FoldKind::Block => unreachable!(),
    }
}

fn count_noun(count: usize, singular: &'static str, plural: &'static str) -> &'static str {
    if count == 1 { singular } else { plural }
}

fn collect_highlights(
    tree: &Tree,
    query: &Query,
    source: &str,
    syntax_spans: &mut Vec<SyntaxSpan>,
) {
    let capture_names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), source.as_bytes());
    while let Some(query_match) = matches.next() {
        for capture in query_match.captures {
            let Some(kind) = capture_names
                .get(capture.index as usize)
                .and_then(|name| SyntaxKind::from_capture(name))
            else {
                continue;
            };
            let range = capture.node.byte_range();
            if range.end <= source.len() && !range.is_empty() {
                syntax_spans.push(SyntaxSpan { range, kind });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{
  "method": "GET",
  "headers": {
    "Accept": "application/json",
    "X-Trace": "abc"
  },
  "items": [
    1,
    2,
    3
  ]
}"#;

    #[test]
    fn content_types_select_their_response_grammar() {
        assert_eq!(
            CodeLanguage::from_content_type(Some("application/problem+json; charset=utf-8")),
            CodeLanguage::Json
        );
        assert_eq!(
            CodeLanguage::from_content_type(Some("text/html")),
            CodeLanguage::Html
        );
        assert_eq!(
            CodeLanguage::from_content_type(Some("application/atom+xml")),
            CodeLanguage::Xml
        );
        assert_eq!(
            CodeLanguage::from_content_type(Some("text/css")),
            CodeLanguage::Css
        );
        assert_eq!(
            CodeLanguage::from_content_type(Some("application/javascript")),
            CodeLanguage::JavaScript
        );
        assert_eq!(
            CodeLanguage::from_content_type(Some("text/plain")),
            CodeLanguage::PlainText
        );
    }

    #[test]
    fn html_uses_tag_highlights_and_element_folds() {
        let document = EditorDocument::with_language(
            "<main class=\"page\">\n  <h1>Hello</h1>\n</main>",
            CodeLanguage::Html,
        );

        assert!(
            document
                .syntax_spans()
                .iter()
                .any(|span| span.kind == SyntaxKind::Tag)
        );
        assert!(
            document
                .syntax_spans()
                .iter()
                .any(|span| span.kind == SyntaxKind::Attribute)
        );
        assert!(
            document
                .folds()
                .iter()
                .any(|fold| fold.kind == FoldKind::Element)
        );
    }

    #[test]
    fn xml_css_and_javascript_use_language_specific_syntax() {
        let xml = EditorDocument::with_language(
            "<note>\n  <body>Hello</body>\n</note>",
            CodeLanguage::Xml,
        );
        assert!(
            xml.syntax_spans()
                .iter()
                .any(|span| span.kind == SyntaxKind::Tag)
        );
        assert!(
            xml.folds()
                .iter()
                .any(|fold| fold.kind == FoldKind::Element)
        );

        let css = EditorDocument::with_language(".card {\n  color: red;\n}", CodeLanguage::Css);
        assert!(
            css.syntax_spans()
                .iter()
                .any(|span| span.kind == SyntaxKind::Property)
        );
        assert!(css.folds().iter().any(|fold| fold.kind == FoldKind::Block));

        let javascript = EditorDocument::with_language(
            "function greet() {\n  return \"hello\";\n}",
            CodeLanguage::JavaScript,
        );
        assert!(
            javascript
                .syntax_spans()
                .iter()
                .any(|span| span.kind == SyntaxKind::Keyword)
        );
        assert!(
            javascript
                .folds()
                .iter()
                .any(|fold| fold.kind == FoldKind::Block)
        );
    }

    #[test]
    fn plain_text_does_not_create_fake_json_syntax_or_folds() {
        let document = EditorDocument::with_language(
            "ordinary text with { braces }\nand [brackets]",
            CodeLanguage::PlainText,
        );

        assert!(document.syntax_spans().is_empty());
        assert!(document.folds().is_empty());
    }

    #[test]
    fn tree_sitter_extracts_json_fold_summaries() {
        let document = EditorDocument::new(JSON);
        let headers = document
            .folds()
            .iter()
            .find(|fold| fold.kind == FoldKind::Object && fold.child_count == 2)
            .expect("headers object");
        assert_eq!(headers.placeholder, " 2 keys ");
        let items = document
            .folds()
            .iter()
            .find(|fold| fold.kind == FoldKind::Array)
            .expect("items array");
        assert_eq!(items.placeholder, " 3 items ");
    }

    #[test]
    fn deeply_nested_json_collects_folds_without_call_stack_recursion() {
        const DEPTH: usize = 10_000;
        let source = format!("{}\n0{}", "[".repeat(DEPTH), "]".repeat(DEPTH));

        let document = EditorDocument::new(source);

        assert_eq!(document.folds().len(), DEPTH);
    }

    #[test]
    fn gutter_fold_prefers_outermost_construct_on_shared_start_row() {
        let document = EditorDocument::with_language(
            "function build() { return {\n  value: 1\n}; }",
            CodeLanguage::JavaScript,
        );
        let fold = document.fold_starting_on_row(0).expect("row zero fold");

        assert_eq!(fold.kind, FoldKind::Block);
        assert!(
            document
                .folds()
                .iter()
                .any(|candidate| candidate.kind == FoldKind::Object && candidate.start_row == 0)
        );
    }

    #[test]
    fn collapsed_range_becomes_inline_display_segment() {
        let mut document = EditorDocument::new(JSON);
        let headers_start = document
            .folds()
            .iter()
            .find(|fold| fold.kind == FoldKind::Object && fold.child_count == 2)
            .unwrap()
            .range
            .start;
        assert!(document.collapse(headers_start));

        let collapsed_line = document
            .display_lines()
            .iter()
            .find(|line| line.text.contains("headers"))
            .unwrap();
        assert_eq!(collapsed_line.text.trim(), r#""headers": { 2 keys },"#);
        assert!(
            collapsed_line
                .segments
                .iter()
                .any(|segment| matches!(segment, DisplaySegment::Fold { .. }))
        );
        assert!(
            document
                .display_lines()
                .iter()
                .any(|line| line.source_row == 6 && line.text.contains("items"))
        );
    }

    #[test]
    fn edits_before_collapsed_fold_preserve_fold_state() {
        let mut document = EditorDocument::new(JSON);
        let start = document
            .folds()
            .iter()
            .find(|fold| fold.kind == FoldKind::Array)
            .unwrap()
            .range
            .start;
        document.collapse(start);
        document.replace(0..0, " \n");
        assert!(document.is_collapsed(start + 2));
    }

    #[test]
    fn incremental_parse_tracks_multiline_json_edits() {
        let mut document = EditorDocument::new("{\n  \"a\": 1\n}");
        let insert_at = document.text().find("\n}").unwrap();
        document.replace(insert_at..insert_at, ",\n  \"b\": 2");

        let root = document
            .folds()
            .iter()
            .find(|fold| fold.kind == FoldKind::Object)
            .unwrap();
        assert_eq!(root.child_count, 2);
        assert_eq!(root.end_row, 3);
    }

    #[test]
    fn unicode_points_use_byte_columns_without_splitting_characters() {
        let document = EditorDocument::new("{\n  \"emoji\": \"🎉\"\n}");
        let emoji = document.text().find('🎉').unwrap();
        let point = document.point_for_offset(emoji);
        assert_eq!(document.offset_for_point(point.row, point.column), emoji);
        assert_eq!(document.clamp_offset(emoji + 1), emoji);
    }
}
