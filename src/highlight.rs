//! Syntax highlighting for text files, using GtkSourceView's languages.

use crate::files;
use crate::render::escape;
use gtk::glib::translate::*;
use gtk::prelude::*;
use gtk::{gdk, gio, pango};
use std::ffi::{c_char, c_int, c_void};
use std::fmt::Write;
use std::path::Path;
use std::ptr;

// Declared by hand for the same reason as in webkit.rs: building does not
// require the libgtksourceview-4-dev package.
#[link(
    name = "libgtksourceview-4.so.0",
    kind = "dylib",
    modifiers = "+verbatim"
)]
unsafe extern "C" {
    fn gtk_source_buffer_new(table: *mut c_void) -> *mut gtk::ffi::GtkTextBuffer;
    fn gtk_source_buffer_set_language(buffer: *mut c_void, language: *mut c_void);
    fn gtk_source_buffer_set_style_scheme(buffer: *mut c_void, scheme: *mut c_void);
    fn gtk_source_buffer_ensure_highlight(
        buffer: *mut c_void,
        start: *const gtk::ffi::GtkTextIter,
        end: *const gtk::ffi::GtkTextIter,
    );
    fn gtk_source_language_manager_get_default() -> *mut c_void;
    fn gtk_source_language_manager_get_language(
        manager: *mut c_void,
        id: *const c_char,
    ) -> *mut c_void;
    fn gtk_source_language_manager_guess_language(
        manager: *mut c_void,
        filename: *const c_char,
        content_type: *const c_char,
    ) -> *mut c_void;
    fn gtk_source_style_scheme_manager_get_default() -> *mut c_void;
    fn gtk_source_style_scheme_manager_get_scheme(
        manager: *mut c_void,
        id: *const c_char,
    ) -> *mut c_void;
}

/// Longer texts are shown without colours, which take too long to work out.
pub const MAX_LENGTH: usize = 200_000;

/// Sets the language of a source buffer to suit a file. Unknown kinds of
/// files are left without colours.
pub fn set_language(buffer: &gtk::TextBuffer, path: &Path, text: &str) {
    // The contents matter for scripts without a file extension.
    let mut start = text.len().min(4096);
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let (content_type, uncertain) = gio::content_type_guess(Some(path), &text.as_bytes()[..start]);
    let content_type = (!uncertain).then_some(content_type);
    let name = path.file_name().map(|name| name.to_string_lossy());
    // SAFETY: the buffer is a GtkSourceBuffer. The manager and the languages
    // belong to the library, null strings mean unknown, and a null language
    // is allowed.
    unsafe {
        let manager = gtk_source_language_manager_get_default();
        let language = if files::is_markdown(path) {
            gtk_source_language_manager_get_language(manager, c"markdown".as_ptr())
        } else {
            gtk_source_language_manager_guess_language(
                manager,
                name.as_deref().to_glib_none().0,
                content_type.as_deref().to_glib_none().0,
            )
        };
        gtk_source_buffer_set_language(buffer.as_ptr().cast(), language);
    }
}

/// Sets the colours of a source buffer.
pub fn set_scheme(buffer: &gtk::TextBuffer, dark: bool) {
    let id = if dark { c"cobalt" } else { c"classic" };
    // SAFETY: as for the language above; a null scheme is allowed too.
    unsafe {
        let scheme = gtk_source_style_scheme_manager_get_scheme(
            gtk_source_style_scheme_manager_get_default(),
            id.as_ptr(),
        );
        gtk_source_buffer_set_style_scheme(buffer.as_ptr().cast(), scheme);
    }
}

/// Turns a text file into HTML with inline colours.
pub fn html(text: &str, path: &Path, dark: bool) -> String {
    if text.len() > MAX_LENGTH {
        return escape(text);
    }
    assert!(gtk::is_initialized_main_thread());
    // SAFETY: GTK is initialised, a null tag table means a new one, and the
    // constructor returns an owned buffer.
    let buffer: gtk::TextBuffer = unsafe { from_glib_full(gtk_source_buffer_new(ptr::null_mut())) };
    set_language(&buffer, path, text);
    set_scheme(&buffer, dark);
    buffer.set_text(text);
    let (mut start, end) = buffer.bounds();
    // SAFETY: both positions belong to the buffer.
    unsafe {
        gtk_source_buffer_ensure_highlight(
            buffer.as_ptr().cast(),
            start.to_glib_none().0,
            end.to_glib_none().0,
        );
    }

    let mut html = String::new();
    while !start.is_end() {
        let mut next = start;
        next.forward_to_tag_toggle(gtk::TextTag::NONE);
        let text = start.slice(&next).unwrap_or_default();
        let style = style(&start.tags());
        if style.is_empty() {
            html += &escape(&text);
        } else {
            let _ = write!(html, "<span style=\"{style}\">{}</span>", escape(&text));
        }
        start = next;
    }
    html
}

/// The CSS for a set of tags, which are in ascending order of priority.
fn style(tags: &[gtk::TextTag]) -> String {
    let mut style = String::new();
    for tag in tags {
        if tag.property("foreground-set")
            && let Some(color) = tag.property::<Option<gdk::RGBA>>("foreground-rgba")
        {
            let channel = |value: f64| (value * 255.0).round() as u8;
            let _ = write!(
                style,
                "color:#{:02x}{:02x}{:02x};",
                channel(color.red()),
                channel(color.green()),
                channel(color.blue())
            );
        }
        if tag.property("weight-set") {
            let _ = write!(style, "font-weight:{};", tag.property::<c_int>("weight"));
        }
        if tag.property("style-set")
            && tag.property::<pango::Style>("style") != pango::Style::Normal
        {
            style += "font-style:italic;";
        }
    }
    style
}
