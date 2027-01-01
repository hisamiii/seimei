//! Reusable GPUI text input entity implementing EntityInputHandler (single-line, multiline, password, IME, clipboard).

use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, AvailableSpace, Bounds, CaretPosition, ContentMask, Context, CursorStyle, DispatchPhase, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, Hsla, IntoElement, KeyDownEvent, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render, ScrollWheelEvent,
    ShapedText, SharedString, Style, TextBoundary, TextDirection, TextRun, TextSelectionKind, UTF16Selection,
    UnderlineStyle, Window, point, px, relative, size,
};

use crate::components::{floor_char_boundary, word_range_at};
use crate::theme::{AlphaExt, mono_font, sans_font};

const MAX_MULTILINE_HEIGHT: f32 = 168.0;
const MAX_UNDO_HISTORY: usize = 200;
const MAX_UNDO_BYTES: usize = 2 * 1024 * 1024;

type InputCallback = Rc<dyn Fn(&str, &mut Window, &mut App) + 'static>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Insert,
    Delete,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LastEdit {
    Insert(usize),
    Delete(usize),
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct UndoSnapshot {
    value: String,
    cursor: usize,
    selection_anchor: Option<usize>,
}

#[derive(Default)]
struct UndoHistory {
    undo_stack: VecDeque<UndoSnapshot>,
    redo_stack: Vec<UndoSnapshot>,
    undo_bytes: usize,
    last_edit: Option<LastEdit>,
}

impl UndoHistory {
    fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.undo_bytes = 0;
        self.last_edit = None;
    }

    fn push_undo(&mut self, snap: UndoSnapshot) {
        self.undo_bytes += snap.value.len();
        self.undo_stack.push_back(snap);
        while self.undo_stack.len() > MAX_UNDO_HISTORY
            || (self.undo_stack.len() > 1 && self.undo_bytes > MAX_UNDO_BYTES)
        {
            if let Some(dropped) = self.undo_stack.pop_front() {
                self.undo_bytes = self.undo_bytes.saturating_sub(dropped.value.len());
            }
        }
    }

    fn record(&mut self, value: &str, cursor: usize, selection_anchor: Option<usize>, kind: EditKind, coalesce: bool) {
        self.redo_stack.clear();
        let should_coalesce = coalesce
            && selection_anchor.is_none()
            && match (kind, self.last_edit) {
                (EditKind::Insert, Some(LastEdit::Insert(pos))) => pos == cursor,
                (EditKind::Delete, Some(LastEdit::Delete(pos))) => pos == cursor,
                _ => false,
            };
        if !should_coalesce {
            self.push_undo(UndoSnapshot { value: value.to_string(), cursor, selection_anchor });
        }
    }

    fn finish_edit(&mut self, kind: EditKind, cursor_after: usize, coalesce: bool) {
        self.last_edit = if coalesce {
            match kind {
                EditKind::Insert => Some(LastEdit::Insert(cursor_after)),
                EditKind::Delete => Some(LastEdit::Delete(cursor_after)),
                EditKind::Other => Some(LastEdit::Other),
            }
        } else {
            Some(LastEdit::Other)
        };
    }

    fn undo(&mut self, cur_value: &str, cur_cursor: usize, cur_anchor: Option<usize>) -> Option<UndoSnapshot> {
        let prev = self.undo_stack.pop_back()?;
        self.undo_bytes = self.undo_bytes.saturating_sub(prev.value.len());
        self.redo_stack.push(UndoSnapshot {
            value: cur_value.to_string(),
            cursor: cur_cursor,
            selection_anchor: cur_anchor,
        });
        self.last_edit = None;
        Some(prev)
    }

    fn redo(&mut self, cur_value: &str, cur_cursor: usize, cur_anchor: Option<usize>) -> Option<UndoSnapshot> {
        let next = self.redo_stack.pop()?;
        self.push_undo(UndoSnapshot { value: cur_value.to_string(), cursor: cur_cursor, selection_anchor: cur_anchor });
        self.last_edit = None;
        Some(next)
    }
}

#[derive(Clone, Debug)]
enum DragMode {
    Char,
    Word(Range<usize>),
    Line(Range<usize>),
}

pub struct TextInput {
    focus: FocusHandle,
    value: String,
    placeholder: String,
    cursor: usize,
    selection_anchor: Option<usize>,
    marked_range: Option<Range<usize>>,
    multiline: bool,
    masked: bool,
    monospace: bool,
    font_size: f32,
    line_height: f32,
    text_color: Hsla,
    placeholder_color: Hsla,
    selection_color: Hsla,
    cursor_color: Hsla,
    scroll_y: Pixels,
    max_scroll_y: Pixels,
    smooth_scroll: Option<(f32, std::time::Instant)>,
    ensure_caret_visible: bool,
    vertical_nav_x: Option<Pixels>,
    logical_nav_col: Option<usize>,
    selecting: bool,
    drag_mode: DragMode,
    history: UndoHistory,
    last_bounds: Option<Bounds<Pixels>>,
    last_shaped: Option<ShapedText>,
    on_submit: Option<InputCallback>,
    on_change: Option<InputCallback>,
}

impl TextInput {
    pub fn new(placeholder: impl Into<String>, cx: &mut Context<Self>) -> Self {
        TextInput {
            focus: cx.focus_handle(),
            value: String::new(),
            placeholder: placeholder.into(),
            cursor: 0,
            selection_anchor: None,
            marked_range: None,
            multiline: false,
            masked: false,
            monospace: false,
            font_size: 16.0,
            line_height: 24.0,
            text_color: gpui::white(),
            placeholder_color: gpui::white().with_alpha(0.55),
            selection_color: gpui::blue().with_alpha(0.35),
            cursor_color: gpui::white(),
            scroll_y: px(0.0),
            max_scroll_y: px(0.0),
            smooth_scroll: None,
            ensure_caret_visible: false,
            vertical_nav_x: None,
            logical_nav_col: None,
            selecting: false,
            drag_mode: DragMode::Char,
            history: UndoHistory::default(),
            last_bounds: None,
            last_shaped: None,
            on_submit: None,
            on_change: None,
        }
    }

    pub fn multiline(mut self, yes: bool) -> Self {
        self.multiline = yes;
        self
    }

    pub fn masked(mut self, yes: bool) -> Self {
        self.masked = yes;
        self
    }

    pub fn monospace(mut self, yes: bool) -> Self {
        self.monospace = yes;
        self
    }

    pub fn font_size(mut self, size: f32, line_height: f32) -> Self {
        self.font_size = size;
        self.line_height = line_height;
        self
    }

    pub fn on_submit(mut self, f: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
        self.on_submit = Some(Rc::new(f));
        self
    }

    pub fn on_change(mut self, f: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    pub fn set_colors(&mut self, text: Hsla, placeholder: Hsla, primary: Hsla) {
        self.text_color = text;
        self.placeholder_color = placeholder;
        self.selection_color = primary.with_alpha(0.35);
        self.cursor_color = primary;
    }

    pub fn set_placeholder(&mut self, p: impl Into<String>, cx: &mut Context<Self>) {
        self.placeholder = p.into();
        cx.notify();
    }

    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        self.masked = masked;
        cx.notify();
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, next: impl Into<String>, cx: &mut Context<Self>) {
        self.value = next.into();
        self.cursor = self.value.len();
        self.selection_anchor = None;
        self.marked_range = None;
        self.last_shaped = None;
        self.scroll_y = px(0.0);
        self.ensure_caret_visible = true;
        self.vertical_nav_x = None;
        self.logical_nav_col = None;
        self.selecting = false;
        self.history.clear();
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.set_value(String::new(), cx);
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        if self.value.is_empty() {
            self.selection_anchor = None;
            self.cursor = 0;
        } else {
            self.selection_anchor = Some(0);
            self.cursor = self.value.len();
        }
        self.ensure_caret_visible = true;
        cx.notify();
    }

    fn reset_nav(&mut self) {
        self.vertical_nav_x = None;
        self.logical_nav_col = None;
        self.ensure_caret_visible = true;
    }

    fn clamp_byte_range(&self, range: Range<usize>) -> Range<usize> {
        let a = floor_char_boundary(&self.value, range.start);
        let b = floor_char_boundary(&self.value, range.end);
        if a <= b { a..b } else { b..a }
    }

    fn replace_byte_range(&mut self, range: Range<usize>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.clamp_byte_range(range);
        let cleaned: Cow<'_, str> = if self.multiline || !text.contains(['\r', '\n']) {
            Cow::Borrowed(text)
        } else {
            Cow::Owned(text.replace(['\r', '\n'], ""))
        };
        let coalesce = range.is_empty() && cleaned.chars().count() == 1 && !cleaned.chars().any(char::is_whitespace);
        self.history.record(&self.value, self.cursor, self.selection_anchor, EditKind::Insert, coalesce);
        self.value.replace_range(range.clone(), &cleaned);
        self.cursor = range.start + cleaned.len();
        self.selection_anchor = None;
        self.marked_range = None;
        self.last_shaped = None;
        self.reset_nav();
        self.history.finish_edit(EditKind::Insert, self.cursor, coalesce);
        self.emit_change(window, cx);
        cx.notify();
    }

    pub fn insert_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.selected_byte_range();
        self.replace_byte_range(range, text, window, cx);
    }

    fn apply_snapshot(&mut self, snap: UndoSnapshot, window: &mut Window, cx: &mut Context<Self>) {
        self.value = snap.value;
        self.cursor = floor_char_boundary(&self.value, snap.cursor);
        self.selection_anchor = snap.selection_anchor.map(|a| floor_char_boundary(&self.value, a));
        self.marked_range = None;
        self.last_shaped = None;
        self.reset_nav();
        self.emit_change(window, cx);
        cx.notify();
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snap) = self.history.undo(&self.value, self.cursor, self.selection_anchor) {
            self.apply_snapshot(snap, window, cx);
        }
    }

    fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snap) = self.history.redo(&self.value, self.cursor, self.selection_anchor) {
            self.apply_snapshot(snap, window, cx);
        }
    }

    fn selected_byte_range(&self) -> Range<usize> {
        let cur = floor_char_boundary(&self.value, self.cursor);
        match self.selection_anchor {
            Some(a) => {
                let a = floor_char_boundary(&self.value, a);
                if a <= cur { a..cur } else { cur..a }
            }
            None => cur..cur,
        }
    }

    fn emit_change(&self, window: &mut Window, cx: &mut Context<Self>) {
        // Defer so callbacks can safely read or update this TextInput entity after the current lease ends.
        if let Some(cb) = self.on_change.clone() {
            let value = self.value.clone();
            window.defer(cx, move |window, cx| cb(&value, window, cx));
        }
    }

    fn prev_char_boundary(&self, idx: usize) -> usize {
        let idx = floor_char_boundary(&self.value, idx);
        self.value[..idx].char_indices().next_back().map(|(i, _)| i).unwrap_or(0)
    }

    fn next_char_boundary(&self, idx: usize) -> usize {
        let idx = floor_char_boundary(&self.value, idx);
        if idx >= self.value.len() {
            return self.value.len();
        }
        let mut iter = self.value[idx..].char_indices();
        iter.next();
        iter.next().map(|(i, _)| idx + i).unwrap_or(self.value.len())
    }

    fn prev_word_boundary(&self, idx: usize) -> usize {
        let mut i = self.prev_char_boundary(idx);
        while i > 0 && self.value[..i].chars().next_back().is_some_and(char::is_whitespace) {
            i = self.prev_char_boundary(i);
        }
        while i > 0 && self.value[..i].chars().next_back().is_some_and(|c| !c.is_whitespace()) {
            i = self.prev_char_boundary(i);
        }
        i
    }

    fn next_word_boundary(&self, idx: usize) -> usize {
        let mut i = floor_char_boundary(&self.value, idx);
        let len = self.value.len();
        while i < len && self.value[i..].chars().next().is_some_and(char::is_whitespace) {
            i = self.next_char_boundary(i);
        }
        while i < len && self.value[i..].chars().next().is_some_and(|c| !c.is_whitespace()) {
            i = self.next_char_boundary(i);
        }
        i
    }

    fn value_to_display_index(&self, byte_idx: usize) -> usize {
        let idx = floor_char_boundary(&self.value, byte_idx);
        if self.value.is_empty() {
            0
        } else if self.masked {
            self.value[..idx].chars().count() * '\u{2022}'.len_utf8()
        } else {
            idx
        }
    }

    fn display_to_value_index(&self, col: usize) -> usize {
        if self.value.is_empty() {
            0
        } else if self.masked {
            let char_idx = col / '\u{2022}'.len_utf8();
            self.value.char_indices().nth(char_idx).map(|(i, _)| i).unwrap_or(self.value.len())
        } else {
            floor_char_boundary(&self.value, col)
        }
    }

    fn layout_point_for_window_pos(&self, pos: Point<Pixels>) -> Option<Point<Pixels>> {
        let bounds = self.last_bounds?;
        Some(point(pos.x - bounds.origin.x, pos.y - bounds.origin.y + self.scroll_y))
    }

    fn byte_index_at_layout_point(&self, rel: Point<Pixels>) -> Option<usize> {
        let shaped = self.last_shaped.as_ref()?;
        let col = shaped.closest_byte_index_for_pixel_point(rel, px(self.line_height)).unwrap_or_else(|i| i);
        Some(self.display_to_value_index(col))
    }

    fn word_range_at_layout_point(&self, rel: Point<Pixels>) -> Option<Range<usize>> {
        if self.value.is_empty() {
            return Some(0..0);
        }
        if self.masked {
            return Some(0..self.value.len());
        }
        if let Some(shaped) = self.last_shaped.as_ref() {
            let r = shaped.selection_from_pixel_point(rel, px(self.line_height), TextSelectionKind::Word);
            let start = self.display_to_value_index(r.start);
            let end = self.display_to_value_index(r.end);
            if start < end {
                return Some(start..end);
            }
        }
        let byte_pos = self.byte_index_at_layout_point(rel)?;
        Some(word_range_at(&self.value, byte_pos))
    }

    fn line_range_at_layout_point(&self, rel: Point<Pixels>) -> Option<Range<usize>> {
        if self.value.is_empty() {
            return Some(0..0);
        }
        if self.masked {
            return Some(0..self.value.len());
        }
        let byte_pos = self.byte_index_at_layout_point(rel)?;
        Some(hard_line_range_at(&self.value, byte_pos))
    }

    fn move_vertical(&mut self, up: bool, shift: bool) {
        if shift {
            self.selection_anchor.get_or_insert(self.cursor);
        } else {
            let r = self.selected_byte_range();
            self.selection_anchor = None;
            if !r.is_empty() {
                self.cursor = if up { r.start } else { r.end };
            }
        }

        if let Some(shaped) = self.last_shaped.as_ref()
            && !self.value.is_empty()
        {
            let disp_idx = self.value_to_display_index(self.cursor);
            let dir = if up { TextDirection::Up } else { TextDirection::Down };
            let mv = shaped.caret_movement(
                CaretPosition::attached_to_next_cluster(disp_idx),
                dir.with_boundary(TextBoundary::VisualLine),
                self.vertical_nav_x,
            );
            self.cursor = self.display_to_value_index(mv.result.index);
            self.vertical_nav_x = mv.vertical_navigation_x;
            self.logical_nav_col = None;
        } else {
            let (next, col) = move_vertical_logical(&self.value, self.cursor, up, self.logical_nav_col);
            self.cursor = next;
            self.logical_nav_col = Some(col);
            self.vertical_nav_x = None;
        }
        self.ensure_caret_visible = true;
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        let cmd = mods.control || mods.platform;

        if cmd && key == "a" {
            self.selection_anchor = Some(0);
            self.cursor = self.value.len();
            self.vertical_nav_x = None;
            self.logical_nav_col = None;
            self.ensure_caret_visible = true;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if cmd && key == "z" && !mods.shift {
            self.undo(window, cx);
            cx.stop_propagation();
            return;
        }
        if (cmd && key == "z" && mods.shift) || (cmd && key == "y") {
            self.redo(window, cx);
            cx.stop_propagation();
            return;
        }
        if cmd && (key == "c" || key == "x") {
            let range = self.selected_byte_range();
            if !range.is_empty() && !self.masked {
                crate::app::chat_actions::write_clipboard_text(self.value[range.clone()].to_string(), cx);
                if key == "x" {
                    self.history.record(&self.value, self.cursor, self.selection_anchor, EditKind::Other, false);
                    self.value.replace_range(range.clone(), "");
                    self.cursor = range.start;
                    self.selection_anchor = None;
                    self.marked_range = None;
                    self.last_shaped = None;
                    self.vertical_nav_x = None;
                    self.logical_nav_col = None;
                    self.ensure_caret_visible = true;
                    self.history.finish_edit(EditKind::Other, self.cursor, false);
                    self.emit_change(window, cx);
                    cx.notify();
                }
            }
            cx.stop_propagation();
            return;
        }
        if cmd && key == "v" {
            if let Some(item) = cx.read_from_clipboard()
                && let Some(text) = item.text()
            {
                self.insert_text(&text, window, cx);
                cx.stop_propagation();
            }
            return;
        }

        match key {
            "backspace" => {
                let range = self.selected_byte_range();
                if !range.is_empty() {
                    self.history.record(&self.value, self.cursor, self.selection_anchor, EditKind::Delete, false);
                    self.value.replace_range(range.clone(), "");
                    self.cursor = range.start;
                    self.selection_anchor = None;
                    self.marked_range = None;
                    self.last_shaped = None;
                    self.history.finish_edit(EditKind::Delete, self.cursor, false);
                } else if self.cursor > 0 {
                    let cur = floor_char_boundary(&self.value, self.cursor);
                    let prev = if cmd { self.prev_word_boundary(cur) } else { self.prev_char_boundary(cur) };
                    let coalesce = !cmd;
                    self.history.record(&self.value, cur, self.selection_anchor, EditKind::Delete, coalesce);
                    self.value.replace_range(prev..cur, "");
                    self.cursor = prev;
                    self.marked_range = None;
                    self.last_shaped = None;
                    self.history.finish_edit(EditKind::Delete, self.cursor, coalesce);
                }
                self.vertical_nav_x = None;
                self.logical_nav_col = None;
                self.ensure_caret_visible = true;
                self.emit_change(window, cx);
                cx.notify();
                cx.stop_propagation();
            }
            "delete" => {
                let range = self.selected_byte_range();
                if !range.is_empty() {
                    self.history.record(&self.value, self.cursor, self.selection_anchor, EditKind::Delete, false);
                    self.value.replace_range(range.clone(), "");
                    self.cursor = range.start;
                    self.selection_anchor = None;
                    self.marked_range = None;
                    self.last_shaped = None;
                    self.history.finish_edit(EditKind::Delete, self.cursor, false);
                } else if self.cursor < self.value.len() {
                    let cur = floor_char_boundary(&self.value, self.cursor);
                    let next = if cmd { self.next_word_boundary(cur) } else { self.next_char_boundary(cur) };
                    let coalesce = !cmd;
                    self.history.record(&self.value, cur, self.selection_anchor, EditKind::Delete, coalesce);
                    self.value.replace_range(cur..next, "");
                    self.cursor = cur;
                    self.marked_range = None;
                    self.last_shaped = None;
                    self.history.finish_edit(EditKind::Delete, self.cursor, coalesce);
                }
                self.vertical_nav_x = None;
                self.logical_nav_col = None;
                self.ensure_caret_visible = true;
                self.emit_change(window, cx);
                cx.notify();
                cx.stop_propagation();
            }
            "left" => {
                let next =
                    if cmd { self.prev_word_boundary(self.cursor) } else { self.prev_char_boundary(self.cursor) };
                self.vertical_nav_x = None;
                self.logical_nav_col = None;
                self.ensure_caret_visible = true;
                if mods.shift {
                    self.selection_anchor.get_or_insert(self.cursor);
                } else {
                    let r = self.selected_byte_range();
                    self.selection_anchor = None;
                    if !r.is_empty() {
                        self.cursor = r.start;
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                }
                self.cursor = next;
                cx.notify();
                cx.stop_propagation();
            }
            "right" => {
                let next =
                    if cmd { self.next_word_boundary(self.cursor) } else { self.next_char_boundary(self.cursor) };
                self.vertical_nav_x = None;
                self.logical_nav_col = None;
                self.ensure_caret_visible = true;
                if mods.shift {
                    self.selection_anchor.get_or_insert(self.cursor);
                } else {
                    let r = self.selected_byte_range();
                    self.selection_anchor = None;
                    if !r.is_empty() {
                        self.cursor = r.end;
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                }
                self.cursor = next;
                cx.notify();
                cx.stop_propagation();
            }
            "up" if self.multiline => {
                self.move_vertical(true, mods.shift);
                cx.notify();
                cx.stop_propagation();
            }
            "down" if self.multiline => {
                self.move_vertical(false, mods.shift);
                cx.notify();
                cx.stop_propagation();
            }
            "home" => {
                if mods.shift {
                    self.selection_anchor.get_or_insert(self.cursor);
                } else {
                    self.selection_anchor = None;
                }
                if self.multiline && !cmd {
                    if let Some(shaped) = self.last_shaped.as_ref()
                        && !self.value.is_empty()
                    {
                        let disp = self.value_to_display_index(self.cursor);
                        let mv = shaped.caret_movement(
                            CaretPosition::attached_to_next_cluster(disp),
                            TextDirection::Start.with_boundary(TextBoundary::VisualLine),
                            None,
                        );
                        self.cursor = self.display_to_value_index(mv.result.index);
                    } else {
                        self.cursor = hard_line_range_at(&self.value, self.cursor).start;
                    }
                } else {
                    self.cursor = 0;
                }
                self.vertical_nav_x = None;
                self.logical_nav_col = None;
                self.ensure_caret_visible = true;
                cx.notify();
                cx.stop_propagation();
            }
            "end" => {
                if mods.shift {
                    self.selection_anchor.get_or_insert(self.cursor);
                } else {
                    self.selection_anchor = None;
                }
                if self.multiline && !cmd {
                    if let Some(shaped) = self.last_shaped.as_ref()
                        && !self.value.is_empty()
                    {
                        let disp = self.value_to_display_index(self.cursor);
                        let mv = shaped.caret_movement(
                            CaretPosition::attached_to_next_cluster(disp),
                            TextDirection::End.with_boundary(TextBoundary::VisualLine),
                            None,
                        );
                        self.cursor = self.display_to_value_index(mv.result.index);
                    } else {
                        self.cursor = hard_line_range_at(&self.value, self.cursor).end;
                    }
                } else {
                    self.cursor = self.value.len();
                }
                self.vertical_nav_x = None;
                self.logical_nav_col = None;
                self.ensure_caret_visible = true;
                cx.notify();
                cx.stop_propagation();
            }
            "enter" => {
                if self.multiline && mods.shift {
                    self.insert_text("\n", window, cx);
                    cx.stop_propagation();
                } else if let Some(cb) = self.on_submit.clone() {
                    let value = self.value.clone();
                    window.defer(cx, move |window, cx| cb(&value, window, cx));
                    cx.stop_propagation();
                }
            }
            "escape" => {
                // Allow Escape to bubble to the root layered-dismiss handler.
            }
            _ => {
                if !cmd
                    && !mods.alt
                    && let Some(ch) = &event.keystroke.key_char
                    && !ch.is_empty()
                    && !ch.chars().all(char::is_control)
                {
                    self.insert_text(ch, window, cx);
                    cx.stop_propagation();
                }
            }
        }
    }

    fn handle_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(rel) = self.layout_point_for_window_pos(event.position) else {
            return;
        };
        let Some(byte_pos) = self.byte_index_at_layout_point(rel) else {
            return;
        };

        self.vertical_nav_x = None;
        self.logical_nav_col = None;
        self.ensure_caret_visible = true;

        if event.click_count >= 3 {
            if let Some(range) = self.line_range_at_layout_point(rel) {
                self.selection_anchor = Some(range.start);
                self.cursor = range.end;
                self.selecting = true;
                self.drag_mode = DragMode::Line(range);
            }
        } else if event.click_count == 2 {
            if let Some(range) = self.word_range_at_layout_point(rel) {
                self.selection_anchor = Some(range.start);
                self.cursor = range.end;
                self.selecting = true;
                self.drag_mode = DragMode::Word(range);
            }
        } else if event.modifiers.shift {
            self.selection_anchor.get_or_insert(self.cursor);
            self.cursor = byte_pos;
            self.selecting = true;
            self.drag_mode = DragMode::Char;
        } else {
            self.selection_anchor = Some(byte_pos);
            self.cursor = byte_pos;
            self.selecting = true;
            self.drag_mode = DragMode::Char;
        }
        cx.notify();
    }

    fn handle_mouse_move(&mut self, event: &MouseMoveEvent, phase: DispatchPhase, cx: &mut Context<Self>) {
        if phase != DispatchPhase::Bubble || !self.selecting {
            return;
        }
        if !event.dragging() {
            self.finish_mouse_select();
            return;
        }
        let Some(rel) = self.layout_point_for_window_pos(event.position) else {
            return;
        };
        match self.drag_mode.clone() {
            DragMode::Char => {
                if let Some(byte_pos) = self.byte_index_at_layout_point(rel) {
                    self.cursor = byte_pos;
                }
            }
            DragMode::Word(orig) | DragMode::Line(orig) => {
                let cur = if matches!(self.drag_mode, DragMode::Word(_)) {
                    self.word_range_at_layout_point(rel)
                } else {
                    self.line_range_at_layout_point(rel)
                };
                if let Some(cur) = cur {
                    if cur.start < orig.start {
                        self.selection_anchor = Some(orig.end);
                        self.cursor = cur.start;
                    } else {
                        self.selection_anchor = Some(orig.start);
                        self.cursor = cur.end;
                    }
                }
            }
        }
        self.ensure_caret_visible = true;
        cx.notify();
    }

    fn finish_mouse_select(&mut self) {
        self.selecting = false;
        if self.selection_anchor == Some(self.cursor) {
            self.selection_anchor = None;
        }
    }

    fn handle_mouse_up(&mut self, _event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            self.finish_mouse_select();
            cx.notify();
        }
    }

    fn handle_scroll_wheel(&mut self, event: &ScrollWheelEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline || self.max_scroll_y <= px(0.0) {
            return;
        }
        let delta = event.delta.pixel_delta(px(self.line_height));
        let max_y: f32 = self.max_scroll_y.into();
        let cur_y: f32 = self.scroll_y.into();
        let step_y: f32 = (-delta.y).into();
        if event.delta.precise() || crate::motion::is_reduced_motion() {
            self.smooth_scroll = None;
            let next = (cur_y + step_y).clamp(0.0, max_y);
            if (next - cur_y).abs() > 0.01 {
                self.scroll_y = px(next);
                self.ensure_caret_visible = false;
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        let scaled_y = step_y * 1.5;
        let base = match self.smooth_scroll {
            Some((prev_target, _)) => {
                let rem = prev_target - cur_y;
                if rem.abs() > 0.5 && rem.signum() == scaled_y.signum() { prev_target } else { cur_y }
            }
            None => cur_y,
        };
        let target = (base + scaled_y).clamp(0.0, max_y);
        if (target - cur_y).abs() >= 0.45 {
            self.smooth_scroll = Some((target, std::time::Instant::now()));
            self.ensure_caret_visible = false;
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn utf16_to_utf8(&self, offset_utf16: usize) -> usize {
        let mut utf16 = 0;
        for (idx, ch) in self.value.char_indices() {
            if utf16 >= offset_utf16 {
                return idx;
            }
            utf16 += ch.len_utf16();
        }
        self.value.len()
    }

    fn utf8_to_utf16(&self, offset_utf8: usize) -> usize {
        let idx = floor_char_boundary(&self.value, offset_utf8);
        self.value[..idx].encode_utf16().count()
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let a = self.utf16_to_utf8(range_utf16.start);
        let b = self.utf16_to_utf8(range_utf16.end);
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        adjusted_range.replace(self.utf8_to_utf16(start)..self.utf8_to_utf16(end));
        // when masked, never return plaintext to the IME - return bullet
        // characters of matching length instead. This prevents IME/clipboard leaks.
        Some(text_for_range_masked(&self.value, start, end, self.masked))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let r = self.selected_byte_range();
        Some(UTF16Selection { range: self.utf8_to_utf16(r.start)..self.utf8_to_utf16(r.end), reversed: false })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| {
            let clamped = self.clamp_byte_range(r.clone());
            self.utf8_to_utf16(clamped.start)..self.utf8_to_utf16(clamped.end)
        })
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .map(|r| {
                let a = self.utf16_to_utf8(r.start);
                let b = self.utf16_to_utf8(r.end);
                if a <= b { a..b } else { b..a }
            })
            .or_else(|| self.marked_range.clone().map(|r| self.clamp_byte_range(r)))
            .unwrap_or_else(|| self.selected_byte_range());
        self.replace_byte_range(range, new_text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .map(|r| {
                let a = self.utf16_to_utf8(r.start);
                let b = self.utf16_to_utf8(r.end);
                if a <= b { a..b } else { b..a }
            })
            .or_else(|| self.marked_range.clone().map(|r| self.clamp_byte_range(r)))
            .unwrap_or_else(|| self.selected_byte_range());
        let range = self.clamp_byte_range(range);
        self.value.replace_range(range.clone(), new_text);
        self.marked_range = if new_text.is_empty() { None } else { Some(range.start..range.start + new_text.len()) };
        self.last_shaped = None;
        // `new_selected_range_utf16` is relative to `new_text`, not `self.value`.
        // Convert the UTF-16 offset against `new_text` to get the correct byte offset.
        let raw_cursor = new_selected_range_utf16
            .map(|r| {
                let byte_offset_in_new = utf16_offset_to_byte_offset(new_text, r.end);
                range.start + byte_offset_in_new
            })
            .unwrap_or(range.start + new_text.len());
        self.cursor = floor_char_boundary(&self.value, raw_cursor);
        self.selection_anchor = None;
        self.vertical_nav_x = None;
        self.logical_nav_col = None;
        self.ensure_caret_visible = true;
        self.emit_change(window, cx);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        point_win: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let idx = self
            .layout_point_for_window_pos(point_win)
            .and_then(|rel| self.byte_index_at_layout_point(rel))
            .unwrap_or(self.cursor);
        Some(self.utf8_to_utf16(idx))
    }
}

fn build_input_font(monospace: bool) -> gpui::Font {
    if monospace { mono_font() } else { sans_font() }
}

/// Converts a UTF-16 offset within `text` to a byte offset.
/// Used for IME `new_selected_range_utf16` which is relative to the inserted text.
fn utf16_offset_to_byte_offset(text: &str, offset_utf16: usize) -> usize {
    let mut utf16 = 0;
    for (idx, ch) in text.char_indices() {
        if utf16 >= offset_utf16 {
            return idx;
        }
        utf16 += ch.len_utf16();
    }
    text.len()
}

fn build_display_string(value: &str, placeholder: &str, masked: bool) -> SharedString {
    if value.is_empty() {
        placeholder.to_string().into()
    } else if masked {
        "\u{2022}".repeat(value.chars().count()).into()
    } else {
        value.to_string().into()
    }
}

/// Returns the string that should be exposed to the IME for a byte range.
/// When `masked` is true, returns bullet characters of matching char count
/// instead of plaintext - prevents IME/clipboard secret leaks.
fn text_for_range_masked(value: &str, start: usize, end: usize, masked: bool) -> String {
    if masked { "\u{2022}".repeat(value[start..end].chars().count()) } else { value[start..end].to_string() }
}

fn visual_line_count(shaped: &ShapedText, display: &str, line_height: f32) -> usize {
    let mut lines = shaped.line_count().max(1);
    if display.ends_with('\n') {
        let line_h = px(line_height);
        if let Some(end_pos) = shaped.visual_position_for_byte_index(display.len(), line_h) {
            let end_line = (f32::from(end_pos.y) / line_height).floor().max(0.0) as usize + 1;
            lines = lines.max(end_line);
        } else {
            lines = lines.max(display.split('\n').count());
        }
    }
    lines
}

fn clamp_scroll_for_caret(scroll_y: f32, caret_y: f32, line_h: f32, viewport_h: f32, max_scroll_y: f32) -> f32 {
    let max_s = max_scroll_y.max(0.0);
    let mut s = scroll_y.clamp(0.0, max_s);
    if caret_y < s {
        s = caret_y;
    } else if caret_y + line_h > s + viewport_h {
        s = (caret_y + line_h - viewport_h).max(0.0);
    }
    s.clamp(0.0, max_s)
}

fn hard_line_range_at(text: &str, byte_idx: usize) -> Range<usize> {
    let idx = floor_char_boundary(text, byte_idx);
    let start = text[..idx].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = text[idx..].find('\n').map(|off| idx + off).unwrap_or(text.len());
    start..end
}

fn move_vertical_logical(text: &str, cursor: usize, up: bool, target_col: Option<usize>) -> (usize, usize) {
    let cur = floor_char_boundary(text, cursor);
    let cur_range = hard_line_range_at(text, cur);
    let cur_col = text[cur_range.start..cur].chars().count();
    let col = target_col.unwrap_or(cur_col);

    if up {
        if cur_range.start == 0 {
            return (0, col);
        }
        let prev_end = cur_range.start - 1;
        let prev_start = text[..prev_end].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let next = byte_offset_for_char_col(&text[prev_start..prev_end], col);
        (prev_start + next, col)
    } else {
        if cur_range.end >= text.len() {
            return (text.len(), col);
        }
        let next_start = cur_range.end + 1;
        let next_end = text[next_start..].find('\n').map(|off| next_start + off).unwrap_or(text.len());
        let next = byte_offset_for_char_col(&text[next_start..next_end], col);
        (next_start + next, col)
    }
}

fn byte_offset_for_char_col(line: &str, col: usize) -> usize {
    line.char_indices().nth(col).map(|(i, _)| i).unwrap_or(line.len())
}

struct InputTextElement {
    input: Entity<TextInput>,
}

struct InputPrepaint {
    shaped: Option<ShapedText>,
    selection_quads: Vec<PaintQuad>,
    cursor_quad: Option<PaintQuad>,
    scroll_y: Pixels,
    max_scroll_y: Pixels,
}

impl IntoElement for InputTextElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl gpui::Element for InputTextElement {
    type RequestLayoutState = ();
    type PrepaintState = InputPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let (multiline, is_empty, display, font, font_size, line_height, color, last_width) = {
            let input = self.input.read(cx);
            let is_empty = input.value.is_empty();
            let display = build_display_string(&input.value, &input.placeholder, input.masked);
            let color = if is_empty { input.placeholder_color } else { input.text_color };
            (
                input.multiline,
                is_empty,
                display,
                build_input_font(input.monospace),
                input.font_size,
                input.line_height,
                color,
                input.last_bounds.map(|b| b.size.width),
            )
        };

        let mut style = Style::default();
        style.size.width = relative(1.0).into();

        if !multiline {
            style.size.height = px(line_height).into();
            return (window.request_layout(style, [], cx), ());
        }

        // Measure soft-wrapped visual lines at the container's width, clamping smoothly up to 168px.
        let layout_id = window.request_measured_layout(style, move |known, avail, window, _cx| {
            let width = known.width.or(match avail.width {
                AvailableSpace::Definite(w) => Some(w),
                _ => last_width,
            });
            let wrap_w = width.filter(|w| *w > px(0.0));
            let line_count = if is_empty {
                1
            } else {
                let run = TextRun { len: display.len(), font: font.clone(), color, ..Default::default() };
                match window.text_system().shape_text(display.clone(), px(font_size), &[run], wrap_w, None) {
                    Ok(shaped) => visual_line_count(&shaped, &display, line_height),
                    Err(_) => display.split('\n').count().max(1),
                }
            };
            let content_h = line_count as f32 * line_height;
            let clamped_h = content_h.clamp(line_height, MAX_MULTILINE_HEIGHT.max(line_height));
            size(width.unwrap_or(px(0.0)), px(clamped_h))
        });
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _req: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let font = build_input_font(input.monospace);
        let font_size = px(input.font_size);
        let line_h = px(input.line_height);
        let focused = input.focus.is_focused(window);
        let is_empty = input.value.is_empty();
        let text_color = if is_empty { input.placeholder_color } else { input.text_color };
        let sel_color = input.selection_color;
        let cur_color = input.cursor_color;
        let sel_range = input.selected_byte_range();
        let cursor = input.cursor.min(input.value.len());
        let has_marked = input.marked_range.is_some();
        let multiline = input.multiline;
        let ensure_caret = input.ensure_caret_visible;
        let cur_scroll_y = input.scroll_y;
        let display = build_display_string(&input.value, &input.placeholder, input.masked);

        let underline = if has_marked {
            Some(UnderlineStyle { thickness: px(1.0), color: Some(text_color), wavy: false })
        } else {
            None
        };
        let run = TextRun { len: display.len(), font, color: text_color, underline, ..Default::default() };
        let wrap = if multiline && bounds.size.width > px(0.0) { Some(bounds.size.width) } else { None };
        let shaped = window.text_system().shape_text(display.clone(), font_size, &[run], wrap, None).ok();

        let line_count = if is_empty {
            1
        } else if let Some(ref st) = shaped {
            visual_line_count(st, &display, input.line_height)
        } else {
            display.split('\n').count().max(1)
        };
        let content_height = px(line_count as f32 * input.line_height);
        let max_scroll_y = if multiline { (content_height - bounds.size.height).max(px(0.0)) } else { px(0.0) };

        let c_pos = if is_empty {
            point(px(0.0), px(0.0))
        } else if let Some(ref st) = shaped {
            st.visual_position_for_byte_index(input.value_to_display_index(cursor), line_h)
                .unwrap_or(point(px(0.0), px(0.0)))
        } else {
            point(px(0.0), px(0.0))
        };

        let scroll_y = if !multiline {
            px(0.0)
        } else if ensure_caret {
            px(clamp_scroll_for_caret(
                f32::from(cur_scroll_y),
                f32::from(c_pos.y),
                input.line_height,
                f32::from(bounds.size.height),
                f32::from(max_scroll_y),
            ))
        } else {
            cur_scroll_y.clamp(px(0.0), max_scroll_y)
        };

        let mut selection_quads = Vec::new();
        let mut cursor_quad = None;

        if focused && let Some(ref st) = shaped {
            if !is_empty && !sel_range.is_empty() {
                let mapped = input.value_to_display_index(sel_range.start)..input.value_to_display_index(sel_range.end);
                for rect in st.selection_bounds(mapped, line_h) {
                    let w = if rect.size.width <= px(0.0) { px(4.0) } else { rect.size.width };
                    let h = rect.size.height.max(line_h);
                    selection_quads.push(
                        PaintQuad::new(Bounds::new(
                            point(bounds.origin.x + rect.origin.x, bounds.origin.y + rect.origin.y - scroll_y),
                            size(w, h),
                        ))
                        .background(sel_color),
                    );
                }
            }
            cursor_quad = Some(
                PaintQuad::new(Bounds::new(
                    point(bounds.origin.x + c_pos.x, bounds.origin.y + c_pos.y - scroll_y + px(2.0)),
                    size(px(2.0), line_h - px(4.0)),
                ))
                .background(cur_color),
            );
        }

        InputPrepaint { shaped, selection_quads, cursor_quad, scroll_y, max_scroll_y }
    }

    fn paint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _req: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.input.read(cx).focus.clone();
        let line_h = px(self.input.read(cx).line_height);
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.input.clone()), cx);

        let text_origin = point(bounds.origin.x, bounds.origin.y - prepaint.scroll_y);
        window.with_content_mask(Some(ContentMask { bounds, fade_out: Default::default() }), |window| {
            for q in prepaint.selection_quads.drain(..) {
                window.paint_quad(q);
            }
            if let Some(ref st) = prepaint.shaped {
                let _ = st.paint(text_origin, line_h, gpui::TextAlign::Left, Some(bounds), window, cx);
            }
            if let Some(q) = prepaint.cursor_quad.take() {
                window.paint_quad(q);
            }
        });

        let stored = prepaint.shaped.take();
        let scroll_y = prepaint.scroll_y;
        let max_scroll_y = prepaint.max_scroll_y;
        self.input.update(cx, |inp, _| {
            inp.last_bounds = Some(bounds);
            inp.last_shaped = stored;
            inp.scroll_y = scroll_y;
            inp.max_scroll_y = max_scroll_y;
            inp.ensure_caret_visible = false;
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.ensure_caret_visible {
            self.smooth_scroll = None;
        } else if let Some((target, last_t)) = self.smooth_scroll {
            let now = std::time::Instant::now();
            let max_y: f32 = self.max_scroll_y.into();
            let target = target.clamp(0.0, max_y);
            let dt = now.saturating_duration_since(last_t).as_secs_f32().clamp(0.004, 0.05);
            let (next_y, settled) = crate::smooth_scroll::step_glide(f32::from(self.scroll_y), target, dt);
            self.scroll_y = px(next_y.clamp(0.0, max_y));
            if settled {
                self.smooth_scroll = None;
            } else {
                self.smooth_scroll = Some((target, now));
                window.request_animation_frame();
            }
        }
        let entity = cx.entity().clone();
        gpui::div()
            .w_full()
            .cursor(CursorStyle::IBeam)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_mouse_down))
            .on_mouse_move_all(move |event, phase, _hitbox, _window, cx| {
                entity.update(cx, |this, cx| this.handle_mouse_move(event, phase, cx));
            })
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .on_scroll_wheel(cx.listener(Self::handle_scroll_wheel))
            .child(InputTextElement { input: cx.entity().clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_redo_coalesces_typing_and_restores_snapshots() {
        let mut h = UndoHistory::default();
        let mut val = String::new();
        let mut cur = 0;

        for ch in ['a', 'b', 'c'] {
            h.record(&val, cur, None, EditKind::Insert, true);
            val.push(ch);
            cur += 1;
            h.finish_edit(EditKind::Insert, cur, true);
        }
        // Space starts a new undo group.
        h.record(&val, cur, None, EditKind::Insert, false);
        val.push(' ');
        cur += 1;
        h.finish_edit(EditKind::Insert, cur, false);

        h.record(&val, cur, None, EditKind::Insert, true);
        val.push('x');
        cur += 1;
        h.finish_edit(EditKind::Insert, cur, true);

        let s1 = h.undo(&val, cur, None).unwrap();
        assert_eq!(s1.value, "abc ");
        assert_eq!(s1.cursor, 4);

        let s2 = h.undo(&s1.value, s1.cursor, None).unwrap();
        assert_eq!(s2.value, "abc");
        assert_eq!(s2.cursor, 3);

        let s3 = h.undo(&s2.value, s2.cursor, None).unwrap();
        assert_eq!(s3.value, "");
        assert_eq!(s3.cursor, 0);
        assert!(h.undo(&s3.value, s3.cursor, None).is_none());

        let r1 = h.redo(&s3.value, s3.cursor, None).unwrap();
        assert_eq!(r1.value, "abc");
        let r2 = h.redo(&r1.value, r1.cursor, None).unwrap();
        assert_eq!(r2.value, "abc ");
        let r3 = h.redo(&r2.value, r2.cursor, None).unwrap();
        assert_eq!(r3.value, "abc x");
    }

    #[test]
    fn word_and_line_selection_boundaries() {
        let text = "hello world_2!\nsecond line\nthird";
        assert_eq!(&text[word_range_at(text, 2)], "hello");
        assert_eq!(&text[word_range_at(text, 8)], "world_2");
        assert_eq!(&text[word_range_at(text, 13)], "!");
        assert_eq!(&text[hard_line_range_at(text, 2)], "hello world_2!");
        assert_eq!(&text[hard_line_range_at(text, 17)], "second line");
        assert_eq!(&text[hard_line_range_at(text, text.len())], "third");
    }

    #[test]
    fn logical_vertical_navigation_preserves_target_column() {
        let text = "abcdef\nhi\n0123456";
        // Start at column 5 on line 0 ('f').
        let (pos1, col1) = move_vertical_logical(text, 5, false, None);
        assert_eq!(col1, 5);
        assert_eq!(pos1, 9); // Clamped to end of "hi".

        // Moving down again restores column 5 on line 2 ('5').
        let (pos2, col2) = move_vertical_logical(text, pos1, false, Some(col1));
        assert_eq!(col2, 5);
        assert_eq!(&text[pos2..pos2 + 1], "5");

        // Moving back up goes to end of "hi", then back to column 5 on line 0.
        let (pos3, col3) = move_vertical_logical(text, pos2, true, Some(col2));
        assert_eq!(pos3, 9);
        let (pos4, _) = move_vertical_logical(text, pos3, true, Some(col3));
        assert_eq!(pos4, 5);
    }

    #[test]
    fn scroll_clamps_to_keep_caret_visible() {
        // 10 lines * 24px = 240px content, 168px viewport -> max_scroll = 72px.
        assert_eq!(clamp_scroll_for_caret(0.0, 216.0, 24.0, 168.0, 72.0), 72.0);
        assert_eq!(clamp_scroll_for_caret(72.0, 24.0, 24.0, 168.0, 72.0), 24.0);
        assert_eq!(clamp_scroll_for_caret(48.0, 96.0, 24.0, 168.0, 72.0), 48.0);
    }

    #[test]
    fn masked_text_for_range_never_returns_plaintext() {
        // Masked ranges return bullets, never the secret value.
        let secret = "hunter2SuperSecret!";
        // Full range, masked.
        let result = text_for_range_masked(secret, 0, secret.len(), true);
        assert_eq!(result, "\u{2022}".repeat(secret.chars().count()));
        assert!(!result.contains("hunter2"));
        assert!(!result.contains("SuperSecret"));
        // Partial range, masked.
        let result = text_for_range_masked(secret, 0, 7, true);
        assert_eq!(result, "\u{2022}".repeat(7));
        // Unmasked returns plaintext (normal behavior).
        let result = text_for_range_masked(secret, 0, 7, false);
        assert_eq!(result, "hunter2");
        // Multibyte chars: bullets match char count, not byte count.
        let multi = "p\u{00e4}ssw\u{00f6}rd";
        let result = text_for_range_masked(multi, 0, multi.len(), true);
        assert_eq!(result, "\u{2022}".repeat(multi.chars().count()));
        assert_eq!(result.chars().count(), multi.chars().count());
    }

    #[test]
    fn ime_marked_range_cleared_and_clamped_across_key_edits() {
        let mut cx = gpui::TestApp::new();
        let mut win = cx.open_window(|window, cx| {
            let ti = TextInput::new("Prompt", cx).multiline(true);
            let focus = ti.focus_handle(cx);
            window.focus(&focus, cx);
            ti
        });
        win.draw();
        win.update(|ti, window, cx| {
            ti.replace_and_mark_text_in_range(None, "caf\u{00E9} \u{2014} na\u{00EF}ve \u{1F680}", None, window, cx);
            assert!(ti.marked_range.is_some());
        });
        win.draw();
        // Cut and backspace clear marked_range so a follow-up IME commit or query cannot slice out of bounds.
        win.simulate_keystroke("ctrl-a");
        win.simulate_keystroke("ctrl-x");
        win.update(|ti, window, cx| {
            assert!(ti.marked_range.is_none());
            assert_eq!(ti.marked_text_range(window, cx), None);
            ti.replace_and_mark_text_in_range(None, "caf\u{00E9}", None, window, cx);
        });
        win.simulate_keystroke("backspace");
        win.update(|ti, window, cx| {
            assert!(ti.marked_range.is_none());
            ti.replace_text_in_range(None, "ok", window, cx);
            assert_eq!(ti.value(), "cafok");
        });
    }
}
