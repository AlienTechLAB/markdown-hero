//! Reads the pages of a PDF, using Poppler.

use gtk::glib::{self, translate::*};
use gtk::{cairo, prelude::*};
use std::ffi::{c_char, c_int, c_void};
use std::ptr;

// Declared by hand for the same reason as in webkit.rs: building does not
// require the libpoppler-glib-dev package.
#[link(name = "libpoppler-glib.so.8", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    fn poppler_document_new_from_bytes(
        bytes: *mut glib::ffi::GBytes,
        password: *const c_char,
        error: *mut *mut glib::ffi::GError,
    ) -> *mut glib::gobject_ffi::GObject;
    fn poppler_document_get_n_pages(document: *mut c_void) -> c_int;
    fn poppler_document_get_page(
        document: *mut c_void,
        index: c_int,
    ) -> *mut glib::gobject_ffi::GObject;
    fn poppler_page_get_size(page: *mut c_void, width: *mut f64, height: *mut f64);
    fn poppler_page_render(page: *mut c_void, cr: *mut cairo::ffi::cairo_t);
}

/// One page, with its size in points.
pub struct Page {
    page: glib::Object,
    pub width: f64,
    pub height: f64,
}

pub fn pages(data: Vec<u8>) -> Result<Vec<Page>, glib::Error> {
    let bytes = glib::Bytes::from_owned(data);
    let mut error = ptr::null_mut();
    // SAFETY: the bytes outlive the call, and the constructor returns either
    // an owned document or null with the error set.
    let document: glib::Object = unsafe {
        let document =
            poppler_document_new_from_bytes(bytes.to_glib_none().0, ptr::null(), &mut error);
        if document.is_null() {
            return Err(from_glib_full(error));
        }
        from_glib_full(document)
    };
    let document: *mut c_void = document.as_ptr().cast();
    // SAFETY: `document` is kept alive by its owner above, the indices are in
    // range, and get_page returns an owned page or null.
    let pages = unsafe {
        (0..poppler_document_get_n_pages(document))
            .filter_map(|index| {
                let page: Option<glib::Object> =
                    from_glib_full(poppler_document_get_page(document, index));
                let page = page?;
                let (mut width, mut height) = (0.0, 0.0);
                poppler_page_get_size(page.as_ptr().cast(), &mut width, &mut height);
                Some(Page {
                    page,
                    width,
                    height,
                })
            })
            .collect()
    };
    Ok(pages)
}

impl Page {
    /// Draws the page on white paper, one unit per point.
    pub fn render(&self, cr: &cairo::Context) -> Result<(), cairo::Error> {
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.paint()?;
        // SAFETY: both objects are alive for the duration of the call.
        unsafe { poppler_page_render(self.page.as_ptr().cast(), cr.to_raw_none()) };
        cr.status()
    }
}
