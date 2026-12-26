//! A source editor for text files, built on GtkSourceView.

use crate::find::{self, Found, Query, Step};
use crate::highlight;
use gtk::glib::translate::*;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

// Declared by hand for the same reason as in webkit.rs: building does not
// require the libgtksourceview-4-dev package.
#[link(
    name = "libgtksourceview-4.so.0",
    kind = "dylib",
    modifiers = "+verbatim"
)]
unsafe extern "C" {
    fn gtk_source_view_new() -> *mut gtk::ffi::GtkWidget;
    fn gtk_source_buffer_begin_not_undoable_action(buffer: *mut c_void);
    fn gtk_source_buffer_end_not_undoable_action(buffer: *mut c_void);
}

const FONT_SIZE_PT: f64 = 11.0;
/// How far to look for a text in the history.
const MAX_STEPS: u32 = 50;

/// A text with its undo history, which lasts while others are being edited.
/// Each has its own view, as GTK can crash after giving one another buffer.
#[derive(Clone)]
pub struct Document {
    view: gtk::TextView,
    buffer: gtk::TextBuffer,
    /// Mark what was found, and the current match.
    found: gtk::TextTag,
    found_current: gtk::TextTag,
}

impl Document {
    fn new(font: &gtk::CssProvider) -> Self {
        assert!(gtk::is_initialized_main_thread());
        // SAFETY: GTK is initialised, and the new widget's floating reference
        // is sunk by from_glib_none.
        let widget: gtk::Widget = unsafe { from_glib_none(gtk_source_view_new()) };
        let view: gtk::TextView = widget.downcast().expect("a source view is a text view");
        view.set_monospace(true);
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.set_left_margin(8);
        view.set_property("show-line-numbers", true);
        view.set_property("highlight-current-line", true);
        view.set_property("auto-indent", true);
        view.set_property("tab-width", 4u32);

        let buffer = view.buffer().expect("a text view has a buffer");
        // Follow the desktop's light or dark theme, as the preview does.
        let was_dark = Cell::new(None);
        let follow_theme = move |view: &gtk::TextView| {
            let dark = is_dark(view);
            if was_dark.replace(Some(dark)) != Some(dark) {
                let buffer = view.buffer().expect("a text view has a buffer");
                highlight::set_scheme(&buffer, dark);
            }
        };
        follow_theme(&view);
        view.connect_style_updated(follow_theme);
        view.style_context()
            .add_provider(font, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

        let tag = |color: &str| {
            let tag = gtk::TextTag::builder()
                .background(color)
                .foreground("#000000")
                .build();
            let table = buffer.tag_table().expect("a buffer has a tag table");
            table.add(&tag);
            tag
        };
        Self {
            found: tag("#ffe08a"),
            found_current: tag("#ff9632"),
            view,
            buffer,
        }
    }

    pub fn text(&self) -> String {
        let (start, end) = self.buffer.bounds();
        self.buffer
            .text(&start, &end, true)
            .map_or_else(String::new, Into::into)
    }
}

/// What to run when something changes in the current document.
#[derive(Default)]
struct Handlers {
    changed: RefCell<Option<Box<dyn Fn()>>>,
    state_changed: RefCell<Option<Box<dyn Fn()>>>,
}

impl Handlers {
    fn run(handler: &RefCell<Option<Box<dyn Fn()>>>) {
        if let Some(handler) = &*handler.borrow() {
            handler();
        }
    }
}

pub struct Editor {
    scroller: gtk::ScrolledWindow,
    document: RefCell<Document>,
    handlers: Rc<Handlers>,
    font: gtk::CssProvider,
}

impl Editor {
    pub fn new() -> Self {
        let font = gtk::CssProvider::new();
        let document = Document::new(&font);
        let scroller = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroller.add(&document.view);

        let editor = Self {
            scroller,
            document: RefCell::new(document),
            handlers: Rc::default(),
            font,
        };
        editor.set_zoom(1.0);
        editor
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.scroller.upcast_ref()
    }

    fn view(&self) -> gtk::TextView {
        self.document.borrow().view.clone()
    }

    fn buffer(&self) -> gtk::TextBuffer {
        self.document.borrow().buffer.clone()
    }

    pub fn focus(&self) {
        self.view().grab_focus();
    }

    pub fn copy(&self) {
        self.view().emit_by_name::<()>("copy-clipboard", &[]);
    }

    pub fn select_all(&self) {
        self.view().emit_by_name::<()>("select-all", &[&true]);
    }

    /// The selection, or else the place of the cursor, in characters.
    fn selected(&self) -> Range<usize> {
        match self.buffer().selection_bounds() {
            Some((start, end)) => start.offset() as usize..end.offset() as usize,
            None => {
                let cursor = self.buffer().cursor_position() as usize;
                cursor..cursor
            }
        }
    }

    pub fn selected_text(&self) -> String {
        let bounds = self.buffer().selection_bounds();
        let text = bounds.and_then(|(start, end)| self.buffer().text(&start, &end, true));
        text.map_or_else(String::new, Into::into)
    }

    /// Selects a range of characters.
    pub fn select(&self, range: &Range<usize>) {
        let start = self.buffer().iter_at_offset(range.start as i32);
        let end = self.buffer().iter_at_offset(range.end as i32);
        self.buffer().select_range(&start, &end);
    }

    /// Highlights what was found, and selects the match that `step` leads to.
    pub fn find(&self, query: &Query, step: Step) -> Found {
        self.clear_found();
        let matches = query.find(&self.text());
        let current = find::pick(&matches, step, &self.selected());
        let table = self.buffer().tag_table().expect("a buffer has a tag table");
        // Above the syntax colours.
        let document = self.document.borrow().clone();
        for tag in [&document.found, &document.found_current] {
            tag.set_priority(table.size() - 1);
        }
        for (index, range) in matches.iter().enumerate() {
            let start = self.buffer().iter_at_offset(range.start as i32);
            let end = self.buffer().iter_at_offset(range.end as i32);
            self.buffer().apply_tag(&document.found, &start, &end);
            if current == Some(index) {
                self.buffer()
                    .apply_tag(&document.found_current, &start, &end);
                if step != Step::Stay {
                    self.buffer().select_range(&start, &end);
                    let cursor = self.buffer().get_insert().expect("a buffer has a cursor");
                    self.view().scroll_to_mark(&cursor, 0.2, false, 0.0, 0.0);
                }
            }
        }
        Found {
            count: matches.len(),
            current,
        }
    }

    pub fn clear_found(&self) {
        let document = self.document.borrow().clone();
        let (start, end) = document.buffer.bounds();
        document.buffer.remove_tag(&document.found, &start, &end);
        document
            .buffer
            .remove_tag(&document.found_current, &start, &end);
    }

    /// Replaces the selected match, if it is one. The cursor ends up after it.
    pub fn replace(&self, query: &Query, replacement: &str, preserve_case: bool) {
        let selected = self.selected();
        let replacements = query.replacements(&self.text(), replacement, preserve_case);
        if let Some((range, new)) = replacements.iter().find(|(range, _)| *range == selected) {
            self.replace_range(range, new);
        }
    }

    /// Replaces all matches, which can be undone in one step. Returns their
    /// number.
    pub fn replace_all(&self, query: &Query, replacement: &str, preserve_case: bool) -> usize {
        let text = self.text();
        let replacements = query.replacements(&text, replacement, preserve_case);
        let (Some((first, _)), Some((last, _))) = (replacements.first(), replacements.last())
        else {
            return 0;
        };
        // One large change is much faster than many small ones.
        let whole = first.start..last.end;
        let mut old = text.chars().skip(whole.start);
        let mut position = whole.start;
        let mut new = String::new();
        for (range, replacement) in &replacements {
            new.extend(old.by_ref().take(range.start - position));
            new += replacement;
            // Skip the match itself.
            old.by_ref().take(range.len()).for_each(drop);
            position = range.end;
        }
        // Keep the cursor at the same text.
        let old_cursor = self.selected().start;
        let mut cursor = old_cursor;
        for (range, replacement) in &replacements {
            if range.end <= old_cursor {
                cursor = cursor + replacement.chars().count() - range.len();
            }
        }
        self.replace_range(&whole, &new);
        self.buffer()
            .place_cursor(&self.buffer().iter_at_offset(cursor as i32));
        replacements.len()
    }

    fn replace_range(&self, range: &Range<usize>, new: &str) {
        let mut start = self.buffer().iter_at_offset(range.start as i32);
        let mut end = self.buffer().iter_at_offset(range.end as i32);
        self.buffer().begin_user_action();
        self.buffer().delete(&mut start, &mut end);
        self.buffer().insert(&mut start, new);
        self.buffer().end_user_action();
        self.buffer().place_cursor(&start);
    }

    /// Changes the text to a new one, which can be undone.
    pub fn change(&self, new: &str) {
        let old = self.text();
        if old == new {
            return;
        }
        // Leave alone what is the same at both ends.
        let same = |(a, b): &(char, char)| a == b;
        let start = old.chars().zip(new.chars()).take_while(same).count();
        let (old_length, new_length) = (old.chars().count(), new.chars().count());
        let most = old_length.min(new_length) - start;
        let ends = old.chars().rev().zip(new.chars().rev());
        let end = ends.take(most).take_while(same).count();
        let middle: String = new
            .chars()
            .skip(start)
            .take(new_length - start - end)
            .collect();
        self.replace_range(&(start..old_length - end), &middle);
    }

    /// Goes a step back in the history, or forward again.
    pub fn undo(&self, redo: bool) {
        let buffer = self.buffer();
        if self.can_undo(redo) {
            buffer.emit_by_name::<()>(if redo { "redo" } else { "undo" }, &[]);
            self.show_cursor();
        }
    }

    pub fn can_undo(&self, redo: bool) -> bool {
        self.buffer()
            .property(if redo { "can-redo" } else { "can-undo" })
    }

    /// Goes through the history until the text is `new`. Returns whether it was
    /// there, and changes nothing if not.
    pub fn undo_to(&self, new: &str, redo: bool) -> bool {
        let mut steps = 0;
        while self.text() != new {
            if steps == MAX_STEPS || !self.can_undo(redo) {
                for _ in 0..steps {
                    self.undo(!redo);
                }
                return false;
            }
            self.undo(redo);
            steps += 1;
        }
        true
    }

    fn show_cursor(&self) {
        let cursor = self.buffer().get_insert().expect("a buffer has a cursor");
        self.view().scroll_to_mark(&cursor, 0.2, false, 0.0, 0.0);
    }

    /// Starts with a new, unmodified document. Returns the old one.
    pub fn load(&self, text: &str, path: &Path) -> Document {
        let document = Document::new(&self.font);
        highlight::set_language(&document.buffer, path, text);
        // Keep to the kind of indentation the file has. Makefiles need tabs.
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let uses_tabs = name.to_lowercase().starts_with("makefile")
            || text.lines().any(|line| line.starts_with('\t'));
        document
            .view
            .set_property("insert-spaces-instead-of-tabs", !uses_tabs);
        let buffer: *mut c_void = document.buffer.as_ptr().cast();
        // SAFETY: the buffer is a live GtkSourceBuffer, and the calls are paired.
        unsafe { gtk_source_buffer_begin_not_undoable_action(buffer) };
        document.buffer.set_text(text);
        unsafe { gtk_source_buffer_end_not_undoable_action(buffer) };
        document.buffer.place_cursor(&document.buffer.start_iter());
        document.buffer.set_modified(false);

        let handlers = self.handlers.clone();
        document
            .buffer
            .connect_changed(move |_| Handlers::run(&handlers.changed));
        let handlers = self.handlers.clone();
        document
            .buffer
            .connect_modified_changed(move |_| Handlers::run(&handlers.state_changed));
        for property in ["can-undo", "can-redo"] {
            let handlers = self.handlers.clone();
            document
                .buffer
                .connect_notify_local(Some(property), move |_, _| {
                    Handlers::run(&handlers.state_changed);
                });
        }
        self.show(document)
    }

    /// Goes on with a document from before. Returns the old one.
    pub fn show(&self, document: Document) -> Document {
        self.clear_found();
        self.scroller.remove(&self.view());
        self.scroller.add(&document.view);
        document.view.show();
        let old = self.document.replace(document);
        self.show_cursor();
        old
    }

    pub fn text(&self) -> String {
        self.document.borrow().text()
    }

    pub fn is_modified(&self) -> bool {
        self.buffer().is_modified()
    }

    pub fn set_unmodified(&self) {
        self.buffer().set_modified(false);
    }

    pub fn connect_changed(&self, run: impl Fn() + 'static) {
        self.handlers.changed.replace(Some(Box::new(run)));
    }

    /// Reports when the document is changed for the first time or saved, and
    /// when undoing becomes possible or impossible.
    pub fn connect_state_changed(&self, run: impl Fn() + 'static) {
        self.handlers.state_changed.replace(Some(Box::new(run)));
    }

    pub fn set_zoom(&self, level: f64) {
        let css = format!("textview {{ font-size: {:.2}pt; }}", FONT_SIZE_PT * level);
        self.font
            .load_from_data(css.as_bytes())
            .expect("the style sheet is valid");
    }
}

pub fn is_dark(view: &impl IsA<gtk::Widget>) -> bool {
    view.style_context()
        .lookup_color("theme_base_color")
        .is_some_and(|c| 0.299 * c.red() + 0.587 * c.green() + 0.114 * c.blue() < 0.5)
}
