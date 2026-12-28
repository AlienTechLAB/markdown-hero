//! Shows a document as sheets of paper, and as a list of thumbnails.

use crate::find::{self, Found, Query, Step};
use crate::find_files::{self, Hit};
use crate::links::Links;
use crate::pdf::{Page, Rectangle, Style};
use crate::selection::{Point, Selection};
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ops::Range;
use std::rc::{Rc, Weak};
use std::time::Duration;

const CSS: &str = "
.page-sheets { background-color: shade(@theme_bg_color, 0.8); }
.page-list row { padding: 8px; }
.files:selected { background-color: alpha(@theme_fg_color, 0.15); color: @theme_fg_color; }
.split > separator {
  min-width: 9px;
  border: 0 solid @borders; border-left-width: 1px; border-right-width: 1px;
  background-color: @theme_bg_color;
  background-image:
    radial-gradient(circle at 50% 3px, alpha(@theme_fg_color, 0.6) 1.5px, transparent 2px),
    radial-gradient(circle at 50% 10px, alpha(@theme_fg_color, 0.6) 1.5px, transparent 2px),
    radial-gradient(circle at 50% 17px, alpha(@theme_fg_color, 0.6) 1.5px, transparent 2px);
  background-size: 100% 20px;
  background-position: center;
  background-repeat: no-repeat;
}
.split > separator:hover { background-color: shade(@theme_bg_color, 1.2); }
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

/// How far to move the pointer to start selecting, in pixels.
const DRAG_THRESHOLD: f64 = 4.0;
/// How often to scroll while selecting beyond the window.
const SCROLL_INTERVAL: Duration = Duration::from_millis(30);

/// Selecting text by moving the pointer with the button down.
#[derive(Clone, Copy)]
struct Drag {
    start: Point,
    style: Style,
    /// Where the button went down, and where the pointer is now. Both are
    /// positions in the window.
    pressed: (f64, f64),
    pointer: (f64, f64),
}

/// The text of all pages.
struct Characters {
    text: String,
    /// The page and the area of each character.
    areas: Vec<(usize, Rectangle)>,
}

/// A part of a match on one line.
struct Highlight {
    page: usize,
    area: Rectangle,
    /// The index of the match.
    index: usize,
}

pub struct Pages {
    this: Weak<Self>,
    list: gtk::ListBox,
    list_scroller: gtk::ScrolledWindow,
    sheets: gtk::Box,
    scroller: gtk::ScrolledWindow,
    /// The current page and how many there are, for the status bar.
    number: gtk::Label,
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
    selection: Cell<Option<Selection>>,
    /// Only worked out when needed, as that takes a while.
    characters: RefCell<Option<Rc<Characters>>>,
    highlights: RefCell<Vec<Highlight>>,
    found: Cell<Found>,
    /// The current match, as a range of characters.
    found_at: RefCell<Option<Range<usize>>>,
    drag: Cell<Option<Drag>>,
    /// Whether a timer is running to scroll while dragging.
    is_scrolling: Cell<bool>,
}

/// A page index and how far down that page, as a fraction of its height.
pub type Place = (usize, f64);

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

        let number = gtk::Label::new(None);
        // Hidden while no pages are shown.
        number.set_no_show_all(true);

        let pages = Rc::new_cyclic(|this| Self {
            this: this.clone(),
            list,
            list_scroller,
            sheets,
            scroller,
            number,
            pages: RefCell::default(),
            links: RefCell::default(),
            follow: Rc::new(follow),
            zoom: Cell::new(1.0),
            thumbnails: RefCell::default(),
            thumbnail_width: Cell::new(THUMBNAIL_WIDTHS.0),
            reveal: Cell::new(false),
            target: Cell::new(None),
            selection: Cell::new(None),
            characters: RefCell::default(),
            highlights: RefCell::default(),
            found: Cell::default(),
            found_at: RefCell::default(),
            drag: Cell::new(None),
            is_scrolling: Cell::new(false),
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
        pages.scroller.connect_map(move |_| {
            if let Some(pages) = weak.upgrade() {
                pages.update_number();
            }
        });
        let weak = Rc::downgrade(&pages);
        pages.scroller.connect_unmap(move |_| {
            if let Some(pages) = weak.upgrade() {
                pages.number.hide();
            }
        });
        let weak = Rc::downgrade(&pages);
        pages.list.connect_row_selected(move |_, row| {
            if let Some(pages) = weak.upgrade()
                && row.is_some()
            {
                pages.update_number();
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

    /// Says which page is the current one while the sheets are shown.
    pub fn number_label(&self) -> &gtk::Label {
        &self.number
    }

    pub fn thumbnails(&self) -> &gtk::Widget {
        self.list_scroller.upcast_ref()
    }

    /// Calls `run` with the page index when the user picks a thumbnail.
    pub fn connect_picked(&self, run: impl Fn(usize) + 'static) {
        self.list
            .connect_row_activated(move |_, row| run(row.index() as usize));
    }

    pub fn focus(&self) {
        self.scroller.grab_focus();
    }

    /// Replaces the pages, staying at the same place if there were any.
    pub fn show(&self, pages: Vec<Page>, links: Rc<Links>) {
        let place = self.place();
        self.forget_text();
        self.links.replace(links);
        self.pages.replace(pages.into_iter().map(Rc::new).collect());
        self.fill_list();
        self.fill_sheets(place);
    }

    pub fn clear(&self) {
        self.forget_text();
        self.pages.take();
        self.fill_list();
        self.fill_sheets(None);
    }

    /// Forgets everything about the text of the old pages.
    fn forget_text(&self) {
        self.selection.set(None);
        self.characters.take();
        self.clear_found();
    }

    fn characters(&self) -> Rc<Characters> {
        let mut characters = self.characters.borrow_mut();
        let characters = characters.get_or_insert_with(|| {
            let mut all = Characters {
                text: String::new(),
                areas: Vec::new(),
            };
            for (index, page) in self.pages.borrow().iter().enumerate() {
                for (character, area) in page.characters() {
                    all.text.push(character);
                    all.areas.push((index, area));
                }
                all.text.push('\n');
                let (x1, y1, x2, y2) = (0.0, page.height, 0.0, page.height);
                all.areas.push((index, Rectangle { x1, y1, x2, y2 }));
            }
            Rc::new(all)
        });
        characters.clone()
    }

    /// Highlights what was found, and scrolls to the match that `step` leads
    /// to.
    pub fn find(&self, query: &Query, step: Step) -> Found {
        let characters = self.characters();
        let matches = query.find(&characters.text);
        let at = self.found_at.borrow().clone().unwrap_or_else(|| {
            // Start with what is in the window.
            let (index, y) = self.place().unwrap_or_default();
            let height = self
                .pages
                .borrow()
                .get(index)
                .map_or(0.0, |page| page.height);
            let is_shown =
                |(page, area): &(usize, Rectangle)| (*page, area.y1) >= (index, y * height);
            let first = characters.areas.iter().position(is_shown).unwrap_or(0);
            first..first
        });
        let current = find::pick(&matches, step, &at);

        let mut highlights: Vec<Highlight> = Vec::new();
        for (index, range) in matches.iter().enumerate() {
            for &(page, area) in &characters.areas[range.clone()] {
                // Line breaks have no width.
                if area.x2 <= area.x1 {
                    continue;
                }
                match highlights.last_mut() {
                    Some(last)
                        if (last.index, last.page) == (index, page)
                            && last.area.y1 < area.y2
                            && area.y1 < last.area.y2
                            && area.x1 >= last.area.x1 =>
                    {
                        last.area.x2 = last.area.x2.max(area.x2);
                        last.area.y1 = last.area.y1.min(area.y1);
                        last.area.y2 = last.area.y2.max(area.y2);
                    }
                    _ => highlights.push(Highlight { page, area, index }),
                }
            }
        }
        if let Some(index) = current.filter(|_| step != Step::Stay) {
            self.found_at.replace(Some(matches[index].clone()));
            if let Some(first) = highlights.iter().find(|found| found.index == index) {
                self.reveal(first.page, first.area);
            }
        }
        self.highlights.replace(highlights);
        let found = Found {
            count: matches.len(),
            current,
        };
        self.found.set(found);
        self.redraw();
        found
    }

    /// Goes to a match that was found in the file. Returns `None` if it is not
    /// on the pages.
    pub fn find_hit(&self, query: &Query, hit: &Hit) -> Option<Found> {
        let characters = self.characters();
        let matches = query.find(&characters.text);
        let index = find_files::nearest(&characters.text, &matches, hit)?;
        self.found_at.replace(Some(matches[index].clone()));
        Some(self.find(query, Step::Here))
    }

    pub fn clear_found(&self) {
        self.highlights.take();
        self.found.take();
        self.found_at.take();
        self.redraw();
    }

    fn redraw(&self) {
        self.sheets.foreach(|sheet| sheet.queue_draw());
    }

    /// Scrolls an area on a page into view, if it is not there yet.
    fn reveal(&self, index: usize, area: Rectangle) {
        let (extents, scale) = (self.extents(), self.scale());
        let Some(&(top, height)) = extents.get(index) else {
            return;
        };
        let adjustment = self.scroller.vadjustment();
        let (shown, window) = (adjustment.value(), adjustment.page_size());
        let (y1, y2) = (top + area.y1 * scale, top + area.y2 * scale);
        if self.target.get().is_some() || y1 < shown || y2 > shown + window {
            self.scroll_to_place((index, (y1 - top - window / 3.0) / height));
        }
        // The sheets are in the middle, and wider than the window if zoomed.
        let width = self.pages.borrow()[index].width;
        let adjustment = self.scroller.hadjustment();
        let left = (adjustment.upper() - width * scale) / 2.0;
        adjustment.clamp_page(left + area.x1 * scale, left + area.x2 * scale);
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
        self.scroll_to_place((0, -1.0));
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
        let (index, middle) = self.link_position(destination);
        self.send(gdk::EventType::ButtonPress, index, middle);
        self.send(gdk::EventType::ButtonRelease, index, middle);
    }

    /// The page with a link, and the middle of the link.
    #[cfg(test)]
    pub fn link_position(&self, destination: &str) -> (usize, (f64, f64)) {
        let links = self.links.borrow().clone();
        let pages = self.pages.borrow().clone();
        let (index, area) = pages
            .iter()
            .enumerate()
            .find_map(|(index, page)| {
                let mut texts = page.texts().iter();
                let text = texts.find(|text| links.link(text.color) == Some(destination))?;
                Some((index, text.area))
            })
            .unwrap_or_else(|| {
                let texts = pages[0].texts().iter().take(8);
                let texts: Vec<_> = texts.map(|t| (t.color, links.link(t.color))).collect();
                panic!("{destination} is not on the pages: {texts:?}")
            });
        let middle = ((area.x1 + area.x2) / 2.0, (area.y1 + area.y2) / 2.0);
        (index, middle)
    }

    /// Sends a pointer event to a position on a page, in points.
    #[cfg(test)]
    pub fn send(&self, kind: gdk::EventType, index: usize, (x, y): (f64, f64)) {
        let sheet = self.sheets.children()[index].clone();
        let scale = self.scale();
        let mut event = gdk::Event::new(kind);
        // SAFETY: the types of event belong to these structures, and the event
        // takes over the reference to the window.
        unsafe {
            use gtk::glib::translate::*;
            let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none_mut().0;
            if kind == gdk::EventType::MotionNotify {
                let raw: *mut gdk::ffi::GdkEventMotion = raw.cast();
                (*raw).window = sheet.window().unwrap().to_glib_full();
                ((*raw).x, (*raw).y) = (x * scale, y * scale);
                (*raw).state = gdk::ffi::GDK_BUTTON1_MASK;
            } else {
                let raw: *mut gdk::ffi::GdkEventButton = raw.cast();
                (*raw).window = sheet.window().unwrap().to_glib_full();
                ((*raw).x, (*raw).y) = (x * scale, y * scale);
                (*raw).button = gdk::BUTTON_PRIMARY;
            }
        }
        sheet.event(&event);
    }

    /// The number of pages, the selected one and the scroll position.
    #[cfg(test)]
    pub fn state(&self) -> (usize, Option<i32>, f64) {
        let selected = self.list.selected_row().map(|row| row.index());
        let y = self.scroller.vadjustment().value();
        (self.list.children().len(), selected, y)
    }

    /// The page number, if it is on the screen.
    #[cfg(test)]
    pub fn number(&self) -> Option<String> {
        let number = &self.number;
        number.is_mapped().then(|| number.text().into())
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
        self.drag.set(None);
        self.sheets.foreach(|sheet| self.sheets.remove(sheet));
        let cache = Rc::new(Cache::new(SHEETS_KEPT));
        let pages = self.pages.borrow();
        for (index, page) in pages.iter().enumerate() {
            let sheet = paper(page, index, self.scale(), &cache);
            self.connect_pointer(&sheet, index, page);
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
        self.update_number();
    }

    /// Shows which page is selected.
    fn update_number(&self) {
        let count = self.pages.borrow().len();
        let current = self.list.selected_row().map_or(1, |row| row.index() + 1);
        self.number.set_text(&format!("Page {current} of {count}"));
        self.number
            .set_visible(count > 0 && self.scroller.is_mapped());
    }

    /// Makes the links and the text on a sheet react to the pointer.
    fn connect_pointer(&self, sheet: &gtk::DrawingArea, index: usize, page: &Rc<Page>) {
        sheet.add_events(
            gdk::EventMask::POINTER_MOTION_MASK
                | gdk::EventMask::BUTTON_PRESS_MASK
                | gdk::EventMask::BUTTON_RELEASE_MASK,
        );
        let (links, scale) = (self.links.borrow().clone(), self.scale());
        let linked = page.clone();
        let link_at = Rc::new(move |(x, y): (f64, f64)| {
            let (x, y) = (x / scale, y / scale);
            let mut texts = linked.texts().iter();
            let link = texts.find_map(|text| {
                let link = links.link(text.color)?;
                text.area.contains(x, y).then_some(link)
            });
            link.map(str::to_owned)
        });

        let set_cursor = |sheet: &gtk::DrawingArea, name: &str| {
            if let Some(window) = sheet.window() {
                window.set_cursor(gdk::Cursor::from_name(&sheet.display(), name).as_ref());
            }
        };
        sheet.connect_realize(move |sheet| set_cursor(sheet, "text"));
        let (weak, find) = (self.this.clone(), link_at.clone());
        sheet.connect_motion_notify_event(move |sheet, event| {
            let Some(pages) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if event.state().contains(gdk::ModifierType::BUTTON1_MASK) {
                pages.drag(sheet, index, event.position());
                return glib::Propagation::Proceed;
            }
            pages.drag.set(None);
            let link = find(event.position());
            if link.as_deref() != sheet.tooltip_text().as_deref() {
                sheet.set_tooltip_text(link.as_deref());
                set_cursor(sheet, if link.is_some() { "pointer" } else { "text" });
            }
            glib::Propagation::Proceed
        });
        // A click has to start and end on the same link.
        let pressed = Rc::new(RefCell::new(None));
        let (weak, find, press) = (self.this.clone(), link_at.clone(), pressed.clone());
        sheet.connect_button_press_event(move |sheet, event| {
            let is_left = event.button() == gdk::BUTTON_PRIMARY;
            press.replace(find(event.position()).filter(|_| is_left));
            if let Some(pages) = weak.upgrade().filter(|_| is_left) {
                pages.focus();
                let style = match event.event_type() {
                    gdk::EventType::DoubleButtonPress => Style::Word,
                    gdk::EventType::TripleButtonPress => Style::Line,
                    _ => Style::Glyph,
                };
                pages.start_drag(sheet, index, event.position(), style);
            }
            glib::Propagation::Proceed
        });
        let weak = self.this.clone();
        sheet.connect_button_release_event(move |_, event| {
            let link = pressed.take();
            if let Some(pages) = weak.upgrade()
                && event.button() == gdk::BUTTON_PRIMARY
            {
                pages.drag.set(None);
                if pages.selection.get().is_some() {
                    // As usual on Linux, the middle button pastes it.
                    pages.copy_to(&gdk::SELECTION_PRIMARY);
                } else if let Some(link) = link
                    && link_at(event.position()).as_ref() == Some(&link)
                {
                    // Following it may remove this sheet, so finish this first.
                    let follow = pages.follow.clone();
                    glib::idle_add_local_once(move || follow(&link));
                }
            }
            glib::Propagation::Proceed
        });

        let (weak, page) = (self.this.clone(), page.clone());
        sheet.connect_draw(move |_, cr| {
            let Some(pages) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            // Like a marker pen, which leaves the text readable.
            cr.set_operator(cairo::Operator::Multiply);
            let mut result = Ok(());
            for found in pages.highlights.borrow().iter() {
                if found.page != index {
                    continue;
                }
                if pages.found.get().current == Some(found.index) {
                    cr.set_source_rgb(1.0, 0.59, 0.2);
                } else {
                    cr.set_source_rgb(1.0, 0.88, 0.54);
                }
                let area = found.area;
                cr.rectangle(
                    area.x1 * scale,
                    area.y1 * scale,
                    (area.x2 - area.x1) * scale,
                    (area.y2 - area.y1) * scale,
                );
                result = result.and(cr.fill());
            }
            if let Some(selection) = pages.selection.get()
                && let Some(area) = selection.on_page(index, page.width, page.height)
            {
                cr.set_source_rgb(0.65, 0.81, 1.0);
                for area in page.selected_region(area, selection.style, scale) {
                    cr.rectangle(
                        area.x().into(),
                        area.y().into(),
                        area.width().into(),
                        area.height().into(),
                    );
                }
                result = result.and(cr.fill());
            }
            if let Err(error) = result {
                eprintln!("Could not draw the marks: {error}");
            }
            glib::Propagation::Proceed
        });
    }

    /// Converts a position on a sheet to one in the window. It is measured from
    /// the middle of the sheets, as they may differ in width.
    fn in_window(&self, sheet: &gtk::DrawingArea, index: usize, (x, y): (f64, f64)) -> (f64, f64) {
        let top = self.extents().get(index).map_or(0.0, |extent| extent.0);
        let middle = f64::from(sheet.allocated_width()) / 2.0;
        (x - middle, top + y - self.scroller.vadjustment().value())
    }

    /// The nearest point on a page to a position in the window.
    fn point_at(&self, (x, y): (f64, f64)) -> Option<Point> {
        let (extents, scale) = (self.extents(), self.scale());
        let y = y + self.scroller.vadjustment().value();
        let index = extents
            .iter()
            .position(|&(top, height)| y < top + height + GAP / 2.0)
            .or(extents.len().checked_sub(1))?;
        let pages = self.pages.borrow();
        let page = &pages[index];
        Some(Point {
            page: index,
            x: (x / scale + page.width / 2.0).clamp(0.0, page.width),
            y: ((y - extents[index].0) / scale).clamp(0.0, page.height),
        })
    }

    fn start_drag(
        &self,
        sheet: &gtk::DrawingArea,
        index: usize,
        position: (f64, f64),
        style: Style,
    ) {
        let pointer = self.in_window(sheet, index, position);
        let Some(start) = self.point_at(pointer) else {
            return;
        };
        self.drag.set(Some(Drag {
            start,
            style,
            pressed: pointer,
            pointer,
        }));
        // A single click selects nothing, but further ones do.
        self.set_selection((style != Style::Glyph).then_some(Selection {
            start,
            end: start,
            style,
        }));
        if !self.is_scrolling.replace(true) {
            let weak = self.this.clone();
            glib::timeout_add_local(SCROLL_INTERVAL, move || {
                match weak.upgrade().filter(|pages| pages.scroll_drag()) {
                    Some(_) => glib::ControlFlow::Continue,
                    None => glib::ControlFlow::Break,
                }
            });
        }
    }

    fn drag(&self, sheet: &gtk::DrawingArea, index: usize, position: (f64, f64)) {
        if let Some(mut drag) = self.drag.get() {
            drag.pointer = self.in_window(sheet, index, position);
            self.drag.set(Some(drag));
            self.select_dragged();
        }
    }

    /// Selects everything up to the pointer.
    fn select_dragged(&self) {
        let Some(drag) = self.drag.get() else {
            return;
        };
        let ((x, y), (old_x, old_y)) = (drag.pointer, drag.pressed);
        if self.selection.get().is_none() && (x - old_x).hypot(y - old_y) < DRAG_THRESHOLD {
            return;
        }
        let height = self.scroller.vadjustment().page_size();
        if let Some(end) = self.point_at((x, y.clamp(0.0, height))) {
            self.set_selection(Some(Selection {
                start: drag.start,
                end,
                style: drag.style,
            }));
        }
    }

    /// Scrolls while the pointer is above or below the window. Returns whether
    /// the user is still dragging.
    fn scroll_drag(&self) -> bool {
        let Some(drag) = self.drag.get() else {
            self.is_scrolling.set(false);
            return false;
        };
        let adjustment = self.scroller.vadjustment();
        let y = drag.pointer.1;
        let distance = y - y.clamp(0.0, adjustment.page_size());
        if distance != 0.0 && self.selection.get().is_some() {
            adjustment.set_value(adjustment.value() + distance * 0.3);
            self.select_dragged();
        }
        true
    }

    fn set_selection(&self, selection: Option<Selection>) {
        if self.selection.replace(selection) != selection {
            self.redraw();
        }
    }

    pub fn select_all(&self) {
        let last = self
            .pages
            .borrow()
            .last()
            .map(|page| (page.width, page.height));
        if let Some((x, y)) = last {
            self.set_selection(Some(Selection {
                start: Point {
                    page: 0,
                    x: 0.0,
                    y: 0.0,
                },
                end: Point {
                    page: self.pages.borrow().len() - 1,
                    x,
                    y,
                },
                style: Style::Glyph,
            }));
        }
    }

    pub fn copy(&self) {
        self.copy_to(&gdk::SELECTION_CLIPBOARD);
    }

    fn copy_to(&self, clipboard: &gdk::Atom) {
        let text = self.selected_text();
        if !text.is_empty() {
            gtk::Clipboard::get(clipboard).set_text(&text);
        }
    }

    pub fn selected_text(&self) -> String {
        let Some(selection) = self.selection.get() else {
            return String::new();
        };
        let pages = self.pages.borrow();
        let texts = pages.iter().enumerate().filter_map(|(index, page)| {
            let area = selection.on_page(index, page.width, page.height)?;
            Some(page.selected_text(area, selection.style))
        });
        texts.collect::<Vec<_>>().join("\n")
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

    /// How far down the document that is, as a fraction.
    pub fn position(&self) -> Option<f64> {
        let (index, y) = self.place()?;
        let count = self.pages.borrow().len();
        (count > 0).then(|| ((index as f64 + y) / count as f64).max(0.0))
    }

    /// The place at the top of the window, or the one about to be there.
    pub fn place(&self) -> Option<Place> {
        let y = self.scroller.vadjustment().value();
        self.target.get().or_else(|| place_at(&self.extents(), y))
    }

    pub fn scroll_to_place(&self, place: Place) {
        self.target.set(Some(place));
        self.scroll_to_target();
    }

    pub fn scroll_to_page(&self, index: usize) {
        if let Some(&(_, height)) = self.extents().get(index) {
            self.scroll_to_place((index, -GAP / 2.0 / height));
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
