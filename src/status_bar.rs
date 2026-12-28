//! The bar at the bottom of the window, which is always there. It shows the path
//! of what the pointer is on, and the current page.

use gtk::pango;
use gtk::prelude::*;
use std::path::Path;

pub struct StatusBar {
    bar: gtk::Box,
    path: gtk::Label,
}

impl StatusBar {
    /// Shows `number`, which is the current page, at the end of the bar.
    pub fn new(number: &gtk::Label) -> Self {
        // Without a text, it still keeps the bar as high as a line.
        let path = gtk::Label::new(None);
        path.set_xalign(0.0);
        path.set_single_line_mode(true);
        path.set_ellipsize(pango::EllipsizeMode::Middle);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        content.set_margin_start(8);
        content.set_margin_end(8);
        content.set_margin_top(4);
        content.set_margin_bottom(4);
        content.pack_start(&path, true, true, 0);
        content.pack_end(number, false, false, 0);
        let bar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bar.add(&gtk::Separator::new(gtk::Orientation::Horizontal));
        bar.add(&content);
        Self { bar, path }
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.bar.upcast_ref()
    }

    pub fn set_path(&self, path: Option<&Path>) {
        let text = path.map(|path| path.display().to_string());
        self.path.set_text(&text.unwrap_or_default());
    }

    /// The path, if the bar is on the screen.
    #[cfg(test)]
    pub fn path(&self) -> Option<String> {
        self.path.is_mapped().then(|| self.path.text().into())
    }
}
