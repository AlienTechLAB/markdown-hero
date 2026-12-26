//! The buttons for editing the formatted text.

use crate::find_bar::{linked, option};
use gtk::glib;
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

/// Something to do with the selected text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    /// Makes it a kind of paragraph, given as an HTML tag.
    Block(&'static str),
    Bold,
    Italic,
    Strikethrough,
    Code,
    Link,
    BulletList,
    NumberedList,
    Indent,
    Outdent,
    Undo,
    Redo,
}

/// Kinds of paragraphs, with their HTML tags.
const STYLES: [(&str, &str); 9] = [
    ("p", "Text"),
    ("h1", "Heading 1"),
    ("h2", "Heading 2"),
    ("h3", "Heading 3"),
    ("h4", "Heading 4"),
    ("h5", "Heading 5"),
    ("h6", "Heading 6"),
    ("blockquote", "Quote"),
    ("pre", "Code"),
];

pub struct FormatBar {
    row: gtk::Box,
    style: gtk::ComboBoxText,
    /// Buttons that show whether the text has a format, by its name in `show`.
    toggles: Vec<(&'static str, gtk::ToggleButton)>,
    /// Whether the buttons are being updated, rather than pressed.
    is_updating: Cell<bool>,
}

impl FormatBar {
    pub fn new(apply: impl Fn(Format) + 'static) -> Rc<Self> {
        let apply = Rc::new(apply);
        let style = gtk::ComboBoxText::new();
        for (tag, name) in STYLES {
            style.append(Some(tag), name);
        }
        style.set_tooltip_text(Some("Paragraph style (Ctrl+1 to Ctrl+6 for headings)"));

        let toggle = |markup: &str, tooltip: &str| option(markup, tooltip);
        let toggles = vec![
            ("b", toggle("<b>B</b>", "Bold (Ctrl+B)")),
            ("i", toggle("<i>I</i>", "Italic (Ctrl+I)")),
            ("s", toggle("<s>S</s>", "Strikethrough")),
            ("code", toggle("<tt>&lt;&gt;</tt>", "Code")),
            ("a", toggle("Link", "Link (Ctrl+K)")),
            ("ul", toggle("• List", "Bulleted list")),
            ("ol", toggle("1. List", "Numbered list")),
        ];
        let formats = [
            Format::Bold,
            Format::Italic,
            Format::Strikethrough,
            Format::Code,
            Format::Link,
            Format::BulletList,
            Format::NumberedList,
        ];
        let button = |icon: &str, tooltip: &str, format: Format| {
            let button = gtk::Button::from_icon_name(Some(icon), gtk::IconSize::Button);
            button.set_tooltip_text(Some(tooltip));
            // The text keeps the cursor.
            button.set_focus_on_click(false);
            let apply = apply.clone();
            button.connect_clicked(move |_| apply(format));
            button
        };

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.set_border_width(6);
        row.add(&linked(&[
            &button("edit-undo-symbolic", "Undo (Ctrl+Z)", Format::Undo),
            &button("edit-redo-symbolic", "Redo (Ctrl+Shift+Z)", Format::Redo),
        ]));
        row.add(&style);
        let group = |range: std::ops::Range<usize>| {
            let buttons = toggles[range].iter();
            let buttons: Vec<_> = buttons.map(|(_, button)| button as &dyn AsRef<_>).collect();
            linked(&buttons)
        };
        row.add(&group(0..5));
        row.add(&group(5..7));
        row.add(&linked(&[
            &button(
                "format-indent-less-symbolic",
                "Move the list item out (Shift+Tab)",
                Format::Outdent,
            ),
            &button(
                "format-indent-more-symbolic",
                "Move the list item in (Tab)",
                Format::Indent,
            ),
        ]));
        row.show_all();
        row.hide();
        row.set_no_show_all(true);

        let bar = Rc::new(Self {
            row,
            style,
            toggles,
            is_updating: Cell::default(),
        });
        for ((_, button), format) in bar.toggles.iter().zip(formats) {
            button.set_focus_on_click(false);
            let (weak, apply) = (Rc::downgrade(&bar), apply.clone());
            button.connect_toggled(move |_| {
                if weak.upgrade().is_some_and(|bar| !bar.is_updating.get()) {
                    apply(format);
                }
            });
        }
        let weak = Rc::downgrade(&bar);
        bar.style.connect_changed(move |style| {
            if weak.upgrade().is_some_and(|bar| !bar.is_updating.get())
                && let Some(id) = style.active_id()
                && let Some((tag, _)) = STYLES.iter().find(|(tag, _)| *tag == id)
            {
                apply(Format::Block(tag));
            }
        });
        bar
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.row.upcast_ref()
    }

    pub fn set_visible(&self, visible: bool) {
        self.row.set_visible(visible);
    }

    /// Shows the formats at the cursor: the paragraph's tag, and the names of
    /// those that are on.
    pub fn show(&self, formats: &str) {
        let mut formats = formats.split(' ');
        let style = formats.next();
        let formats: Vec<&str> = formats.collect();
        self.is_updating.set(true);
        self.style.set_active_id(style);
        for (name, button) in &self.toggles {
            button.set_active(formats.contains(name));
        }
        self.is_updating.set(false);
    }

    #[cfg(test)]
    pub fn state(&self) -> String {
        let active = self.toggles.iter().filter(|(_, button)| button.is_active());
        let mut state = self.style.active_id().map(String::from).unwrap_or_default();
        for (name, _) in active {
            state += &format!(" {name}");
        }
        state
    }
}

/// Asks for the address of a link. An empty one removes the link, and `None`
/// leaves everything as it is.
pub fn ask_address(window: &gtk::ApplicationWindow, current: &str) -> Option<glib::GString> {
    let dialog = gtk::Dialog::with_buttons(
        Some("Link"),
        Some(window),
        gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            ("OK", gtk::ResponseType::Ok),
        ],
    );
    dialog.set_default_response(gtk::ResponseType::Ok);
    let entry = gtk::Entry::new();
    entry.set_text(current);
    entry.set_placeholder_text(Some("https://example.com or other-file.md"));
    entry.set_width_chars(50);
    entry.set_activates_default(true);
    entry.set_margin(12);
    dialog.content_area().add(&entry);
    dialog.show_all();
    let response = dialog.run();
    let address = entry.text();
    // SAFETY: the dialog was created above and is not used again.
    unsafe { dialog.destroy() };
    (response == gtk::ResponseType::Ok).then_some(address)
}
