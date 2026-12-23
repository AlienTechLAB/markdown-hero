//! A source editor for Markdown, built on GtkSourceView.

use gtk::glib::translate::*;
use gtk::prelude::*;
use std::cell::Cell;
use std::ffi::{c_char, c_void};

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
    fn gtk_source_buffer_set_language(buffer: *mut c_void, language: *mut c_void);
    fn gtk_source_buffer_set_style_scheme(buffer: *mut c_void, scheme: *mut c_void);
    fn gtk_source_language_manager_get_default() -> *mut c_void;
    fn gtk_source_language_manager_get_language(
        manager: *mut c_void,
        id: *const c_char,
    ) -> *mut c_void;
    fn gtk_source_style_scheme_manager_get_default() -> *mut c_void;
    fn gtk_source_style_scheme_manager_get_scheme(
        manager: *mut c_void,
        id: *const c_char,
    ) -> *mut c_void;
}

const FONT_SIZE_PT: f64 = 11.0;

pub struct Editor {
    scroller: gtk::ScrolledWindow,
    view: gtk::TextView,
    buffer: gtk::TextBuffer,
    font: gtk::CssProvider,
}

impl Editor {
    pub fn new() -> Self {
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
        view.set_property("insert-spaces-instead-of-tabs", true);

        let buffer = view.buffer().expect("a text view has a buffer");
        // SAFETY: the view's buffer is a GtkSourceBuffer. The manager and the
        // language belong to the library, and a null language is allowed.
        unsafe {
            let language = gtk_source_language_manager_get_language(
                gtk_source_language_manager_get_default(),
                c"markdown".as_ptr(),
            );
            gtk_source_buffer_set_language(buffer.as_ptr().cast(), language);
        }

        // Follow the desktop's light or dark theme, as the preview does.
        let was_dark = Cell::new(None);
        let follow_theme = move |view: &gtk::TextView| {
            let dark = is_dark(view);
            if was_dark.replace(Some(dark)) != Some(dark) {
                set_scheme(view, dark);
            }
        };
        follow_theme(&view);
        view.connect_style_updated(follow_theme);

        let font = gtk::CssProvider::new();
        view.style_context()
            .add_provider(&font, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

        let scroller = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroller.add(&view);

        let editor = Self {
            scroller,
            view,
            buffer,
            font,
        };
        editor.set_zoom(1.0);
        editor
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.scroller.upcast_ref()
    }

    pub fn focus(&self) {
        self.view.grab_focus();
    }

    /// Replaces the document, which cannot be undone, and marks it unmodified.
    pub fn load(&self, text: &str) {
        let buffer: *mut c_void = self.buffer.as_ptr().cast();
        // SAFETY: the buffer is a live GtkSourceBuffer, and the calls are paired.
        unsafe { gtk_source_buffer_begin_not_undoable_action(buffer) };
        self.buffer.set_text(text);
        unsafe { gtk_source_buffer_end_not_undoable_action(buffer) };
        self.buffer.place_cursor(&self.buffer.start_iter());
        self.buffer.set_modified(false);
    }

    pub fn text(&self) -> String {
        let (start, end) = self.buffer.bounds();
        self.buffer
            .text(&start, &end, true)
            .map_or_else(String::new, Into::into)
    }

    pub fn is_modified(&self) -> bool {
        self.buffer.is_modified()
    }

    pub fn set_unmodified(&self) {
        self.buffer.set_modified(false);
    }

    pub fn connect_changed(&self, run: impl Fn() + 'static) {
        self.buffer.connect_changed(move |_| run());
    }

    pub fn connect_modified_changed(&self, run: impl Fn() + 'static) {
        self.buffer.connect_modified_changed(move |_| run());
    }

    pub fn set_zoom(&self, level: f64) {
        let css = format!("textview {{ font-size: {:.2}pt; }}", FONT_SIZE_PT * level);
        self.font
            .load_from_data(css.as_bytes())
            .expect("the style sheet is valid");
    }
}

fn is_dark(view: &gtk::TextView) -> bool {
    view.style_context()
        .lookup_color("theme_base_color")
        .is_some_and(|c| 0.299 * c.red() + 0.587 * c.green() + 0.114 * c.blue() < 0.5)
}

fn set_scheme(view: &gtk::TextView, dark: bool) {
    let id = if dark { c"oblivion" } else { c"kate" };
    let buffer = view.buffer().expect("a text view has a buffer");
    // SAFETY: as for the language above; a null scheme is allowed too.
    unsafe {
        let scheme = gtk_source_style_scheme_manager_get_scheme(
            gtk_source_style_scheme_manager_get_default(),
            id.as_ptr(),
        );
        gtk_source_buffer_set_style_scheme(buffer.as_ptr().cast(), scheme);
    }
}
