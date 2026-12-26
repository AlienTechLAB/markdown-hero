//! Shows a document as sheets of paper, and as a list of thumbnails.

use crate::links::Links;
use crate::pdf::Page;
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

const CSS: &str = "
.page-sheets { background-color: shade(@theme_bg_color, 0.8); }
.page-list row { padding: 8px; }
";
/// The space around sheets, in pixels.
const GAP: f64 = 24.0;
/// The narrowest and widest thumbnails. They fill the panel in between.
const THUMBNAIL_WIDTHS: (i32, i32) = (60, 400);
/// The padding beside a thumbnail, as in the style sheet.
const PADDING: i32 = 8;
/// Pixels per point at 100% zoom.
const SCREEN_SCALE: f64 = 96.0 / 72.0;
/// Drawn pages to keep. Sheets are large, while thumbnails are small.
const SHEETS_KEPT: usize = 6;
const THUMBNAILS_KEPT: usize = 60;

pub struct Pages {
    list: gtk::ListBox,
    list_scroller: gtk::ScrolledWindow,
    sheets: gtk::Box,
    scroller: gtk::ScrolledWindow,
    pages: RefCell<Vec<Rc<Page>>>,
    links: RefCell<Rc<Links>>,
    /// Called with the destination of a clicked link.
    follow: Rc<dyn Fn(&str)>,
    zoom: Cell<f64>,
    thumbnails: RefCell<Vec<gtk::DrawingArea>>,
    thumbnail_width: Cell<i32>,
    /// Whether to show the selected thumbnail once the list has been laid out.
    reveal: Cell<bool>,
    /// A place to scroll to as soon as the sheets are tall enough.
    target: Cell<Option<Place>>,
}

/// A page index and how far down that page, as a fraction of its height.
type Place = (usize, f64);

impl Pages {
    /// Calls `follow` with the destination of each link the user clicks.
    pub fn new(follow: impl Fn(&str) + 'static) -> Rc<Self> {
        let css = gtk::CssProvider::new();
        css.load_from_data(CSS.as_bytes())
            .expect("the style sheet is valid");
        if let Some(screen) = gdk::Screen::default() {
            let priority = gtk::STYLE_PROVIDER_PRIORITY_APPLICATION;
            gtk::StyleContext::add_provider_for_screen(&screen, &css, priority);
        }

        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Browse);
        list.style_context().add_class("page-list");
        let list_scroller = scroller(&list);
        // External lets the panel become narrower than its thumbnails, which
        // then shrink to fit.
        list_scroller.set_policy(gtk::PolicyType::External, gtk::PolicyType::Automatic);
        list_scroller.set_size_request(THUMBNAIL_WIDTHS.0 + 2 * PADDING, -1);

        let sheets = gtk::Box::new(gtk::Orientation::Vertical, GAP as i32);
        sheets.style_context().add_class("page-sheets");
        let scroller = scroller(&sheets);
        // Lets the keyboard scroll the sheets.
        scroller.set_can_focus(true);

        let pages = Rc::new(Self {
            list,
            list_scroller,
            sheets,
            scroller,
            pages: RefCell::default(),
            links: RefCell::default(),
            follow: Rc::new(follow),
            zoom: Cell::new(1.0),
            thumbnails: RefCell::default(),
            thumbnail_width: Cell::new(THUMBNAIL_WIDTHS.0),
            reveal: Cell::new(false),
            target: Cell::new(None),
        });
        let weak = Rc::downgrade(&pages);
        pages.list.connect_row_activated(move |_, row| {
            if let Some(pages) = weak.upgrade() {
                pages.scroll_to_page(row.index() as usize);
            }
        });
        let weak = Rc::downgrade(&pages);
        pages.list_scroller.connect_size_allocate(move |_, area| {
            let (min, max) = THUMBNAIL_WIDTHS;
            let width = (area.width() - 2 * PADDING).clamp(min, max);
            if let Some(pages) = weak.upgrade()
                && pages.thumbnail_width.replace(width) != width
            {
                // Sizes must not change while they are being allocated.
                glib::idle_add_local_once(move || pages.resize_thumbnails());
            }
        });
        let weak = Rc::downgrade(&pages);
        pages.list.connect_size_allocate(move |_, _| {
            if let Some(pages) = weak.upgrade()
                && pages.reveal.take()
            {
                pages.reveal_selected();
            }
        });
        let weak = Rc::downgrade(&pages);
        pages.scroller.vadjustment().connect_changed(move |_| {
            if let Some(pages) = weak.upgrade() {
                pages.scroll_to_target();
            }
        });
        let weak = Rc::downgrade(&pages);
        pages
            .scroller
            .vadjustment()
            .connect_value_changed(move |_| {
                if let Some(pages) = weak.upgrade() {
                    pages.select_current();
                }
            });
        pages
    }

    pub fn sheets(&self) -> &gtk::Widget {
        self.scroller.upcast_ref()
    }

    pub fn thumbnails(&self) -> &gtk::Widget {
        self.list_scroller.upcast_ref()
    }

    /// Calls `run` when the user picks a thumbnail.
    pub fn connect_picked(&self, run: impl Fn() + 'static) {
        self.list.connect_row_activated(move |_, _| run());
    }

    pub fn focus(&self) {
        self.scroller.grab_focus();
    }

    /// Replaces the pages, staying at the same place if there were any.
    pub fn show(&self, pages: Vec<Page>, links: Rc<Links>) {
        let place = self.place();
        self.links.replace(links);
        self.pages.replace(pages.into_iter().map(Rc::new).collect());
        self.fill_list();
        self.fill_sheets(place);
    }

    pub fn clear(&self) {
        self.pages.take();
        self.fill_list();
        self.fill_sheets(None);
    }

    /// Scrolls to the element with an ID. Returns whether it was found.
    pub fn scroll_to(&self, id: &str) -> bool {
        let Some(color) = self.links.borrow().target(id) else {
            return false;
        };
        let place = self
            .pages
            .borrow()
            .iter()
            .enumerate()
            .find_map(|(index, page)| {
                let text = page.texts().iter().find(|text| text.color == color)?;
                // Leave a little space above.
                Some((index, (text.area.y1 - 12.0) / page.height))
            });
        if place.is_some() {
            self.target.set(place);
            self.scroll_to_target();
        }
        place.is_some()
    }

    pub fn scroll_to_top(&self) {
        self.target.set(Some((0, -1.0)));
        self.scroll_to_target();
    }

    pub fn set_zoom(&self, level: f64) {
        let place = self.place();
        self.zoom.set(level);
        self.fill_sheets(place);
    }

    /// The links that cannot be clicked.
    #[cfg(test)]
    pub fn missing_links(&self) -> Vec<String> {
        let links = self.links.borrow().clone();
        let pages = self.pages.borrow();
        let is_missing = |link: &&String| {
            let mut texts = pages.iter().flat_map(|page| page.texts());
            !texts.any(|text| links.link(text.color) == Some(link))
        };
        links.all().iter().filter(is_missing).cloned().collect()
    }

    /// Clicks the first piece of text that belongs to a link.
    #[cfg(test)]
    pub fn click_link(&self, destination: &str) {
        let links = self.links.borrow().clone();
        let pages = self.pages.borrow().clone();
        let (sheet, area) = pages
            .iter()
            .enumerate()
            .find_map(|(index, page)| {
                let mut texts = page.texts().iter();
                let text = texts.find(|text| links.link(text.color) == Some(destination))?;
                Some((self.sheets.children()[index].clone(), text.area))
            })
            .unwrap_or_else(|| {
                let texts = pages[0].texts().iter().take(8);
                let texts: Vec<_> = texts.map(|t| (t.color, links.link(t.color))).collect();
                panic!("{destination} is not on the pages: {texts:?}")
            });
        let scale = self.scale();
        for kind in [gdk::EventType::ButtonPress, gdk::EventType::ButtonRelease] {
            let mut event = gdk::Event::new(kind);
            // SAFETY: this type of event is a GdkEventButton, and it takes
            // over the reference to the window.
            unsafe {
                use gtk::glib::translate::*;
                let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none_mut().0;
                let raw: *mut gdk::ffi::GdkEventButton = raw.cast();
                (*raw).window = sheet.window().unwrap().to_glib_full();
                (*raw).x = (area.x1 + area.x2) / 2.0 * scale;
                (*raw).y = (area.y1 + area.y2) / 2.0 * scale;
                (*raw).button = gdk::BUTTON_PRIMARY;
            }
            sheet.event(&event);
        }
    }

    /// The number of pages, the selected one and the scroll position.
    #[cfg(test)]
    pub fn state(&self) -> (usize, Option<i32>, f64) {
        let selected = self.list.selected_row().map(|row| row.index());
        let y = self.scroller.vadjustment().value();
        (self.list.children().len(), selected, y)
    }

    #[cfg(test)]
    pub fn click(&self, index: i32) {
        self.list.row_at_index(index).unwrap().activate();
    }

    /// Whether there is anything on a page.
    #[cfg(test)]
    pub fn is_blank(&self, index: usize) -> bool {
        let page = self.pages.borrow()[index].clone();
        let format = cairo::Format::Rgb24;
        let (width, height) = (page.width as i32, page.height as i32);
        let mut surface = cairo::ImageSurface::create(format, width, height).unwrap();
        page.render(&cairo::Context::new(&surface).unwrap())
            .unwrap();
        let data = surface.data().unwrap();
        data.chunks(4).all(|pixel| pixel[..3] == [255; 3])
    }

    /// The width of the thumbnails, after checking that the selected one shows.
    #[cfg(test)]
    pub fn thumbnail_width(&self) -> i32 {
        let area = self.list.selected_row().unwrap().allocation();
        let shown = self.list_scroller.vadjustment();
        let middle = f64::from(area.y() + area.height() / 2);
        assert!(middle > shown.value() && middle < shown.value() + shown.page_size());
        self.thumbnails.borrow()[0].allocated_width()
    }

    fn scale(&self) -> f64 {
        SCREEN_SCALE * self.zoom.get()
    }

    fn fill_list(&self) {
        self.list.foreach(|row| self.list.remove(row));
        let cache = Rc::new(Cache::new(THUMBNAILS_KEPT));
        let mut thumbnails = Vec::new();
        for (index, page) in self.pages.borrow().iter().enumerate() {
            let number = (index + 1).to_string();
            let item = gtk::Box::new(gtk::Orientation::Vertical, 4);
            let scale = f64::from(self.thumbnail_width.get()) / page.width;
            let thumbnail = paper(page, index, scale, &cache);
            item.add(&thumbnail);
            thumbnails.push(thumbnail);
            item.add(&gtk::Label::new(Some(&number)));
            let row = gtk::ListBoxRow::new();
            if let Some(accessible) = row.accessible() {
                accessible.set_name(&format!("Page {number}"));
            }
            row.add(&item);
            self.list.add(&row);
        }
        self.list.show_all();
        self.thumbnails.replace(thumbnails);
        self.reveal.set(true);
    }

    /// Fits the thumbnails to the panel.
    fn resize_thumbnails(&self) {
        let width = self.thumbnail_width.get();
        for (thumbnail, page) in self.thumbnails.borrow().iter().zip(&*self.pages.borrow()) {
            set_size(thumbnail, page, f64::from(width) / page.width);
        }
        self.reveal.set(true);
    }

    fn fill_sheets(&self, place: Option<Place>) {
        self.sheets.foreach(|sheet| self.sheets.remove(sheet));
        let cache = Rc::new(Cache::new(SHEETS_KEPT));
        let pages = self.pages.borrow();
        for (index, page) in pages.iter().enumerate() {
            let sheet = paper(page, index, self.scale(), &cache);
            self.connect_links(&sheet, page);
            sheet.set_margin_start(GAP as i32);
            sheet.set_margin_end(GAP as i32);
            if index == 0 {
                sheet.set_margin_top(GAP as i32);
            }
            if index + 1 == pages.len() {
                sheet.set_margin_bottom(GAP as i32);
            }
            self.sheets.add(&sheet);
        }
        drop(pages);
        self.sheets.show_all();
        // Without a place, start above the first sheet.
        self.target.set(Some(place.unwrap_or((0, -1.0))));
        self.scroll_to_target();
        self.select_current();
    }

    /// Makes the links on a sheet work.
    fn connect_links(&self, sheet: &gtk::DrawingArea, page: &Rc<Page>) {
        sheet.add_events(
            gdk::EventMask::POINTER_MOTION_MASK
                | gdk::EventMask::BUTTON_PRESS_MASK
                | gdk::EventMask::BUTTON_RELEASE_MASK,
        );
        let (links, page, scale) = (self.links.borrow().clone(), page.clone(), self.scale());
        let link_at = Rc::new(move |(x, y): (f64, f64)| {
            let (x, y) = (x / scale, y / scale);
            let mut texts = page.texts().iter();
            let link = texts.find_map(|text| {
                let link = links.link(text.color)?;
                text.area.contains(x, y).then_some(link)
            });
            link.map(str::to_owned)
        });

        let find = link_at.clone();
        sheet.connect_motion_notify_event(move |sheet, event| {
            let link = find(event.position());
            if link.as_deref() != sheet.tooltip_text().as_deref() {
                sheet.set_tooltip_text(link.as_deref());
                let hand = link.and_then(|_| gdk::Cursor::from_name(&sheet.display(), "pointer"));
                if let Some(window) = sheet.window() {
                    window.set_cursor(hand.as_ref());
                }
            }
            glib::Propagation::Proceed
        });
        // A click has to start and end on the same link.
        let pressed = Rc::new(RefCell::new(None));
        let (find, press) = (link_at.clone(), pressed.clone());
        sheet.connect_button_press_event(move |_, event| {
            let is_left = event.button() == gdk::BUTTON_PRIMARY;
            press.replace(find(event.position()).filter(|_| is_left));
            glib::Propagation::Proceed
        });
        let follow = self.follow.clone();
        sheet.connect_button_release_event(move |_, event| {
            let link = pressed.take();
            if let Some(link) = link.filter(|_| event.button() == gdk::BUTTON_PRIMARY)
                && link_at(event.position()).as_ref() == Some(&link)
            {
                // Following it may remove this sheet, so finish this first.
                let follow = follow.clone();
                glib::idle_add_local_once(move || follow(&link));
            }
            glib::Propagation::Proceed
        });
    }

    /// The top and height of each sheet, in pixels.
    fn extents(&self) -> Vec<(f64, f64)> {
        let scale = self.scale();
        let mut top = GAP;
        let pages = self.pages.borrow();
        let extents = pages.iter().map(|page| {
            let height = (page.height * scale).round();
            let extent = (top, height);
            top += height + GAP;
            extent
        });
        extents.collect()
    }

    /// The place at the top of the window, or the one about to be there.
    fn place(&self) -> Option<Place> {
        let y = self.scroller.vadjustment().value();
        self.target.get().or_else(|| place_at(&self.extents(), y))
    }

    fn scroll_to_page(&self, index: usize) {
        if let Some(&(_, height)) = self.extents().get(index) {
            self.target.set(Some((index, -GAP / 2.0 / height)));
            self.scroll_to_target();
        }
    }

    fn scroll_to_target(&self) {
        let extents = self.extents();
        let (Some((index, fraction)), Some(&(last_top, last_height))) =
            (self.target.get(), extents.last())
        else {
            return;
        };
        let adjustment = self.scroller.vadjustment();
        if adjustment.upper() < last_top + last_height + GAP {
            return; // The sheets have not been laid out yet.
        }
        self.target.set(None);
        // The document may have become shorter.
        let (top, height) = extents.get(index).copied().unwrap_or((last_top, 0.0));
        adjustment.set_value(top + fraction * height);
    }

    /// Selects the thumbnail of the page being read.
    fn select_current(&self) {
        let adjustment = self.scroller.vadjustment();
        let current = current_page(
            &self.extents(),
            adjustment.value(),
            adjustment.page_size(),
            adjustment.upper(),
        );
        let row = current.and_then(|index| self.list.row_at_index(index as i32));
        if row.is_none() || row == self.list.selected_row() {
            return;
        }
        self.list.select_row(row.as_ref());
        self.reveal_selected();
    }

    fn reveal_selected(&self) {
        if let Some(row) = self.list.selected_row() {
            let area = row.allocation();
            let (top, height) = (f64::from(area.y()), f64::from(area.height()));
            self.list_scroller
                .vadjustment()
                .clamp_page(top, top + height);
        }
    }
}

fn place_at(extents: &[(f64, f64)], y: f64) -> Option<Place> {
    let index = extents
        .iter()
        .position(|&(top, height)| y < top + height + GAP)?;
    let (top, height) = extents[index];
    Some((index, (y - top) / height))
}

/// The page in the upper part of the window, or the last one at the very end,
/// where it may be too short to get there.
fn current_page(extents: &[(f64, f64)], y: f64, window: f64, total: f64) -> Option<usize> {
    if y > 0.0 && y + window >= total - 1.0 {
        return extents.len().checked_sub(1);
    }
    let first = extents.first()?.1;
    place_at(extents, y + window.min(first) / 2.0).map(|(index, _)| index)
}

fn scroller(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scroller = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroller.add(child);
    scroller
}

/// A widget that draws one page.
fn paper(page: &Rc<Page>, index: usize, scale: f64, cache: &Rc<Cache>) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    set_size(&area, page, scale);
    area.set_halign(gtk::Align::Center);
    area.set_valign(gtk::Align::Start);
    let (page, cache) = (page.clone(), cache.clone());
    area.connect_draw(move |area, cr| {
        if let Err(error) = draw(area, cr, &page, index, &cache) {
            eprintln!("Could not draw page {}: {error}", index + 1);
        }
        glib::Propagation::Proceed
    });
    area
}

fn set_size(area: &gtk::DrawingArea, page: &Page, scale: f64) {
    area.set_size_request(
        (page.width * scale).round() as i32,
        (page.height * scale).round() as i32,
    );
}

fn draw(
    area: &gtk::DrawingArea,
    cr: &cairo::Context,
    page: &Page,
    index: usize,
    cache: &Cache,
) -> Result<(), cairo::Error> {
    let (width, height) = (area.allocated_width(), area.allocated_height());
    let density = area.scale_factor();
    let surface = cache.get(index, width * density, || {
        let surface =
            cairo::ImageSurface::create(cairo::Format::Rgb24, width * density, height * density)?;
        surface.set_device_scale(density.into(), density.into());
        let cr = cairo::Context::new(&surface)?;
        let scale = f64::from(width) / page.width;
        cr.scale(scale, scale);
        page.render(&cr)?;
        Ok(surface)
    })?;
    cr.set_source_surface(&surface, 0.0, 0.0)?;
    cr.paint()?;
    // The edge of the paper.
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
    cr.set_line_width(1.0);
    cr.rectangle(0.5, 0.5, f64::from(width) - 1.0, f64::from(height) - 1.0);
    cr.stroke()
}

/// The most recently drawn pages, by index and width in device pixels.
struct Cache {
    entries: RefCell<VecDeque<(usize, i32, cairo::ImageSurface)>>,
    capacity: usize,
}

impl Cache {
    fn new(capacity: usize) -> Self {
        Self {
            entries: RefCell::default(),
            capacity,
        }
    }

    fn get(
        &self,
        index: usize,
        width: i32,
        render: impl FnOnce() -> Result<cairo::ImageSurface, cairo::Error>,
    ) -> Result<cairo::ImageSurface, cairo::Error> {
        let mut entries = self.entries.borrow_mut();
        let found = entries
            .iter()
            .position(|entry| (entry.0, entry.1) == (index, width));
        let entry = match found.and_then(|position| entries.remove(position)) {
            Some(entry) => entry,
            None => (index, width, render()?),
        };
        let surface = entry.2.clone();
        entries.push_front(entry);
        // Drop an outdated size of the same page.
        let mut position = 0;
        entries.retain(|entry| {
            position += 1;
            position == 1 || entry.0 != index
        });
        entries.truncate(self.capacity);
        Ok(surface)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXTENTS: [(f64, f64); 3] = [(24.0, 1000.0), (1048.0, 1000.0), (2072.0, 1000.0)];

    #[test]
    fn places_are_relative_to_a_page() {
        assert_eq!(place_at(&EXTENTS, 24.0), Some((0, 0.0)));
        assert_eq!(place_at(&EXTENTS, 1548.0), Some((1, 0.5)));
        assert_eq!(place_at(&[], 0.0), None);
    }

    #[test]
    fn current_page_follows_scrolling() {
        let current = |y, window| current_page(&EXTENTS, y, window, 3096.0);
        assert_eq!(current(0.0, 800.0), Some(0));
        assert_eq!(current(1036.0, 800.0), Some(1));
        // At the end, even if the window shows several pages.
        assert_eq!(current(1096.0, 2000.0), Some(2));
        assert_eq!(current_page(&[], 0.0, 800.0, 800.0), None);
    }
}
