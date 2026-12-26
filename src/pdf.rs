//! Reads the pages of a PDF, using Poppler.

use gtk::glib::{self, translate::*};
use gtk::{cairo, prelude::*};
use std::cell::OnceCell;
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::{ptr, slice};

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
    fn poppler_page_get_text_layout(
        page: *mut c_void,
        rectangles: *mut *mut Rectangle,
        count: *mut c_uint,
    ) -> glib::ffi::gboolean;
    fn poppler_page_get_text(page: *mut c_void) -> *mut c_char;
    fn poppler_page_get_text_attributes(page: *mut c_void) -> *mut glib::ffi::GList;
    fn poppler_page_free_text_attributes(list: *mut glib::ffi::GList);
    fn poppler_page_get_selected_text(
        page: *mut c_void,
        style: c_int,
        selection: *mut Rectangle,
    ) -> *mut c_char;
    fn poppler_page_get_selected_region(
        page: *mut c_void,
        scale: f64,
        style: c_int,
        selection: *mut Rectangle,
    ) -> *mut cairo::ffi::cairo_region_t;
    fn poppler_page_render(page: *mut c_void, cr: *mut cairo::ffi::cairo_t);
}

/// An area in points from the top left of the page. This is a
/// PopplerRectangle.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Rectangle {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

impl Rectangle {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        (self.x1..self.x2).contains(&x) && (self.y1..self.y2).contains(&y)
    }
}

/// What to select at least. This is a PopplerSelectionStyle.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    Glyph,
    Word,
    Line,
}

/// A PopplerTextAttributes.
#[repr(C)]
struct TextAttributes {
    font_name: *mut c_char,
    font_size: f64,
    is_underlined: glib::ffi::gboolean,
    color: [u16; 3],
    /// The first and the last character.
    start: c_int,
    end: c_int,
}

/// A piece of text on one line.
pub struct Text {
    pub color: [u8; 3],
    pub area: Rectangle,
}

/// One page, with its size in points.
pub struct Page {
    page: glib::Object,
    texts: OnceCell<Vec<Text>>,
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
                    texts: OnceCell::new(),
                    width,
                    height,
                })
            })
            .collect()
    };
    Ok(pages)
}

impl Page {
    /// All characters on the page, with their areas. Line breaks have no width.
    pub fn characters(&self) -> Vec<(char, Rectangle)> {
        let page: *mut c_void = self.page.as_ptr().cast();
        // SAFETY: the page is alive. Poppler returns a text and an array with
        // an area for each character, which are freed after their last use.
        unsafe {
            let text: Option<glib::GString> = from_glib_full(poppler_page_get_text(page));
            let (mut areas, mut count) = (ptr::null_mut(), 0);
            if poppler_page_get_text_layout(page, &mut areas, &mut count) == glib::ffi::GFALSE {
                return Vec::new();
            }
            let text = text.unwrap_or_default();
            let characters = slice::from_raw_parts(areas, count as usize);
            let characters = text.chars().zip(characters.iter().copied()).collect();
            glib::ffi::g_free(areas.cast());
            characters
        }
    }

    /// The coloured pieces of text on the page. Black text is left out.
    pub fn texts(&self) -> &[Text] {
        self.texts.get_or_init(|| self.find_texts())
    }

    fn find_texts(&self) -> Vec<Text> {
        let page: *mut c_void = self.page.as_ptr().cast();
        let mut texts: Vec<Text> = Vec::new();
        // SAFETY: the page is alive. Poppler returns an array with an area for
        // each character and a list of attributes for ranges of characters.
        // Both are freed after their last use.
        unsafe {
            let (mut areas, mut count) = (ptr::null_mut(), 0);
            if poppler_page_get_text_layout(page, &mut areas, &mut count) == glib::ffi::GFALSE {
                return texts;
            }
            let characters = slice::from_raw_parts(areas, count as usize);
            let list = poppler_page_get_text_attributes(page);
            let mut item = list;
            while let Some(link) = item.as_ref() {
                let attributes = &*link.data.cast::<TextAttributes>();
                item = link.next;
                let color = attributes
                    .color
                    .map(|channel| ((u32::from(channel) + 128) / 257) as u8);
                let range = attributes.start as usize..=attributes.end as usize;
                let Some(characters) = characters.get(range).filter(|_| color != [0; 3]) else {
                    continue;
                };
                let mut is_first = true;
                for area in characters {
                    // Line breaks have no width.
                    if area.x2 <= area.x1 {
                        continue;
                    }
                    match texts.last_mut() {
                        Some(last)
                            if !is_first
                                && last.area.y1 < area.y2
                                && area.y1 < last.area.y2
                                && area.x1 >= last.area.x1 =>
                        {
                            last.area.x2 = last.area.x2.max(area.x2);
                            last.area.y1 = last.area.y1.min(area.y1);
                            last.area.y2 = last.area.y2.max(area.y2);
                        }
                        _ => texts.push(Text { color, area: *area }),
                    }
                    is_first = false;
                }
            }
            poppler_page_free_text_attributes(list);
            glib::ffi::g_free(areas.cast());
        }
        texts
    }

    /// The text from one corner of an area to the other.
    pub fn selected_text(&self, mut area: Rectangle, style: Style) -> String {
        // SAFETY: the page is alive, and the text belongs to the caller.
        let text: Option<glib::GString> = unsafe {
            from_glib_full(poppler_page_get_selected_text(
                self.page.as_ptr().cast(),
                style as c_int,
                &mut area,
            ))
        };
        text.map_or_else(String::new, Into::into)
    }

    /// Where that text is, in pixels at a scale.
    pub fn selected_region(
        &self,
        mut area: Rectangle,
        style: Style,
        scale: f64,
    ) -> Vec<cairo::RectangleInt> {
        // SAFETY: as above.
        let region = unsafe {
            cairo::Region::from_raw_full(poppler_page_get_selected_region(
                self.page.as_ptr().cast(),
                scale,
                style as c_int,
                &mut area,
            ))
        };
        (0..region.num_rectangles())
            .map(|index| region.rectangle(index))
            .collect()
    }

    /// Draws the page on white paper, one unit per point.
    pub fn render(&self, cr: &cairo::Context) -> Result<(), cairo::Error> {
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.paint()?;
        // SAFETY: both objects are alive for the duration of the call.
        unsafe { poppler_page_render(self.page.as_ptr().cast(), cr.to_raw_none()) };
        cr.status()
    }
}
