//! The bar to find and replace text.

use crate::find::{Found, MAX_MATCHES, Options, Query};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::rc::Rc;

/// What the user wants to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    /// The text or the options are different.
    Changed,
    Next,
    Previous,
    /// To see the fields for replacing, or not.
    ShowReplace(bool),
    Replace,
    ReplaceAll,
    Close,
}

pub struct FindBar {
    grid: gtk::Grid,
    entry: gtk::SearchEntry,
    count: gtk::Label,
    steps: gtk::Box,
    match_case: gtk::ToggleButton,
    whole_word: gtk::ToggleButton,
    is_regex: gtk::ToggleButton,
    expand: gtk::ToggleButton,
    replacement: gtk::Entry,
    preserve_case: gtk::ToggleButton,
    replace_buttons: gtk::Box,
}

impl FindBar {
    pub fn new(request: impl Fn(Request) + 'static) -> Rc<Self> {
        let request = Rc::new(request);
        let button = |icon: &str, tooltip: &str, result: Request| {
            let button = gtk::Button::from_icon_name(Some(icon), gtk::IconSize::Button);
            button.set_tooltip_text(Some(tooltip));
            let request = request.clone();
            button.connect_clicked(move |_| request(result));
            button
        };

        let entry = gtk::SearchEntry::new();
        entry.set_placeholder_text(Some("Find"));
        entry.set_hexpand(true);
        let match_case = option("Aa", "Match Case (Alt+C)");
        let whole_word = option("<u>ab</u>", "Match Whole Word (Alt+W)");
        let is_regex = option(".*", "Use Regular Expression (Alt+R)");
        let count = gtk::Label::new(None);
        count.set_width_chars(16);
        let steps = linked(&[
            &button(
                "go-up-symbolic",
                "Previous match (Shift+Enter or Shift+F3)",
                Request::Previous,
            ),
            &button(
                "go-down-symbolic",
                "Next match (Enter or F3)",
                Request::Next,
            ),
        ]);
        let close = button("window-close-symbolic", "Close (Escape)", Request::Close);
        close.set_relief(gtk::ReliefStyle::None);

        let expand = gtk::ToggleButton::new();
        expand.set_image(Some(&gtk::Image::from_icon_name(
            Some("edit-find-replace-symbolic"),
            gtk::IconSize::Button,
        )));
        expand.set_tooltip_text(Some("Replace, in the editor (Ctrl+H)"));
        expand.set_valign(gtk::Align::Start);
        let replacement = gtk::Entry::new();
        replacement.set_placeholder_text(Some("Replace"));
        let preserve_case = option("AB", "Preserve Case (Alt+P)");
        preserve_case.set_halign(gtk::Align::Start);
        let replace_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for (label, tooltip, result) in [
            (
                "Replace",
                "Replace this match and go to the next (Enter)",
                Request::Replace,
            ),
            (
                "Replace All",
                "Replace all matches (Ctrl+Alt+Enter)",
                Request::ReplaceAll,
            ),
        ] {
            let button = gtk::Button::with_label(label);
            button.set_tooltip_text(Some(tooltip));
            let request = request.clone();
            button.connect_clicked(move |_| request(result));
            replace_buttons.add(&button);
        }

        let grid = gtk::Grid::new();
        grid.set_border_width(6);
        grid.set_row_spacing(6);
        grid.set_column_spacing(6);
        grid.attach(&expand, 0, 0, 1, 1);
        grid.attach(&entry, 1, 0, 1, 1);
        grid.attach(&linked(&[&match_case, &whole_word, &is_regex]), 2, 0, 1, 1);
        grid.attach(&count, 3, 0, 1, 1);
        grid.attach(&steps, 4, 0, 1, 1);
        grid.attach(&close, 5, 0, 1, 1);
        grid.attach(&replacement, 1, 1, 1, 1);
        grid.attach(&preserve_case, 2, 1, 1, 1);
        grid.attach(&replace_buttons, 3, 1, 3, 1);
        grid.show_all();
        grid.hide();
        grid.set_no_show_all(true);

        let bar = Rc::new(Self {
            grid,
            entry,
            count,
            steps,
            match_case,
            whole_word,
            is_regex,
            expand,
            replacement,
            preserve_case,
            replace_buttons,
        });
        bar.set_replacing(false);

        let changed = request.clone();
        bar.entry
            .connect_search_changed(move |_| changed(Request::Changed));
        for option in [&bar.match_case, &bar.whole_word, &bar.is_regex] {
            let changed = request.clone();
            option.connect_toggled(move |_| changed(Request::Changed));
        }
        let expand = request.clone();
        bar.expand
            .connect_toggled(move |button| expand(Request::ShowReplace(button.is_active())));
        // The entries have to come first, as they handle some keys themselves.
        for widget in [
            bar.entry.upcast_ref::<gtk::Widget>(),
            bar.replacement.upcast_ref(),
            bar.grid.upcast_ref(),
        ] {
            let (weak, request) = (Rc::downgrade(&bar), request.clone());
            widget.connect_key_press_event(move |widget, event| {
                let is_handled = weak
                    .upgrade()
                    .is_some_and(|bar| bar.press(widget, event, &*request));
                if is_handled {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        bar
    }

    /// Handles a key, with the shortcuts of VS Code. Returns whether it did.
    fn press(
        &self,
        widget: &gtk::Widget,
        event: &gdk::EventKey,
        request: &dyn Fn(Request),
    ) -> bool {
        use gdk::ModifierType as Modifiers;
        let modifiers = event.state()
            & (Modifiers::SHIFT_MASK | Modifiers::CONTROL_MASK | Modifiers::MOD1_MASK);
        let key = event.keyval().to_lower();
        let mut options = vec![
            ('c', &self.match_case),
            ('w', &self.whole_word),
            ('r', &self.is_regex),
        ];
        if self.is_replacing() {
            options.push(('p', &self.preserve_case));
        }
        if press_option(event, &options) {
            return true;
        }
        let is_enter = matches!(
            key,
            gdk::keys::constants::Return | gdk::keys::constants::KP_Enter
        );
        // Enter on a button presses it.
        if !is_enter || !widget.is::<gtk::Entry>() {
            return false;
        }
        let is_replacement = widget == &self.replacement;
        request(
            if modifiers == Modifiers::CONTROL_MASK | Modifiers::MOD1_MASK {
                if !self.is_replacing() {
                    return false;
                }
                Request::ReplaceAll
            } else if modifiers == Modifiers::SHIFT_MASK {
                Request::Previous
            } else if modifiers.is_empty() && is_replacement {
                Request::Replace
            } else if modifiers.is_empty() {
                Request::Next
            } else {
                return false;
            },
        );
        true
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.grid.upcast_ref()
    }

    pub fn is_open(&self) -> bool {
        self.grid.is_visible()
    }

    /// Shows the bar, with a new text to find if there is one.
    pub fn open(&self, text: Option<&str>) {
        self.grid.show();
        if let Some(text) = text {
            self.entry.set_text(text);
        }
        self.focus();
    }

    /// Shows the bar with a search from elsewhere, and leaves the focus there.
    pub fn show_search(&self, text: &str, options: Options) {
        self.grid.show();
        self.match_case.set_active(options.match_case);
        self.whole_word.set_active(options.whole_word);
        self.is_regex.set_active(options.is_regex);
        self.entry.set_text(text);
    }

    pub fn close(&self) {
        self.grid.hide();
    }

    pub fn focus(&self) {
        // This also selects the text.
        self.entry.grab_focus();
    }

    pub fn is_replacing(&self) -> bool {
        self.expand.is_active()
    }

    pub fn set_replacing(&self, shown: bool) {
        self.expand.set_active(shown);
        self.replacement.set_visible(shown);
        self.preserve_case.set_visible(shown);
        self.replace_buttons.set_visible(shown);
    }

    /// Sets whether the document can be edited.
    pub fn set_editable(&self, editable: bool) {
        self.expand.set_sensitive(editable);
    }

    /// What to find, if anything. Fails if that is not valid.
    pub fn query(&self, is_rendered: bool) -> Result<Option<Query>, String> {
        let text = self.entry.text();
        if text.is_empty() {
            return Ok(None);
        }
        let options = Options {
            match_case: self.match_case.is_active(),
            whole_word: self.whole_word.is_active(),
            is_regex: self.is_regex.is_active(),
        };
        Query::new(&text, options, is_rendered).map(Some)
    }

    /// The replacement, and whether to preserve case.
    pub fn replacement(&self) -> (String, bool) {
        (
            self.replacement.text().into(),
            self.preserve_case.is_active(),
        )
    }

    pub fn show_found(&self, found: Found) {
        let more = if found.count >= MAX_MATCHES { "+" } else { "" };
        let text = match (found.count, found.current) {
            (0, _) => "No results".to_owned(),
            (1, None) => "1 result".to_owned(),
            (count, None) => format!("{count}{more} results"),
            (count, Some(index)) => format!("{} of {count}{more}", index + 1),
        };
        self.show(&text, None, found.count == 0);
        self.steps.set_sensitive(found.count > 0);
        self.replace_buttons.set_sensitive(found.count > 0);
    }

    pub fn show_replaced(&self, count: usize) {
        self.show(&format!("{count} replaced"), None, false);
    }

    pub fn show_empty(&self) {
        self.show_found(Found::default());
        self.show("", None, false);
    }

    pub fn show_invalid(&self, reason: &str) {
        self.show_found(Found::default());
        self.show("Not valid", Some(reason), true);
    }

    fn show(&self, text: &str, tooltip: Option<&str>, is_error: bool) {
        self.count.set_text(text);
        self.count.set_tooltip_text(tooltip);
        self.entry.set_tooltip_text(tooltip);
        let style = self.entry.style_context();
        if is_error {
            style.add_class("error");
        } else {
            style.remove_class("error");
        }
    }

    #[cfg(test)]
    pub fn status(&self) -> String {
        self.count.text().into()
    }

    /// Sets the text, the options as the letters c, w and r, and the
    /// replacement with p to preserve case.
    #[cfg(test)]
    pub fn fill(&self, text: &str, options: &str, replacement: &str) {
        for (option, letter) in [
            (&self.match_case, 'c'),
            (&self.whole_word, 'w'),
            (&self.is_regex, 'r'),
            (&self.preserve_case, 'p'),
        ] {
            option.set_active(options.contains(letter));
        }
        self.entry.set_text(text);
        self.replacement.set_text(replacement);
    }

    #[cfg(test)]
    pub fn entries(&self) -> (gtk::Entry, gtk::Entry) {
        (self.entry.clone().upcast(), self.replacement.clone())
    }
}

/// Handles Alt and the letter of an option. Returns whether it was one.
pub fn press_option(event: &gdk::EventKey, options: &[(char, &gtk::ToggleButton)]) -> bool {
    use gdk::ModifierType as Modifiers;
    let modifiers =
        event.state() & (Modifiers::SHIFT_MASK | Modifiers::CONTROL_MASK | Modifiers::MOD1_MASK);
    let letter = event.keyval().to_lower().to_unicode();
    let option = options.iter().find(|(key, _)| Some(*key) == letter);
    match option.filter(|_| modifiers == Modifiers::MOD1_MASK) {
        Some((_, option)) => {
            option.set_active(!option.is_active());
            true
        }
        None => false,
    }
}

/// A button for an option, with a label in Pango markup.
pub fn option(markup: &str, tooltip: &str) -> gtk::ToggleButton {
    let label = gtk::Label::new(None);
    label.set_markup(markup);
    let button = gtk::ToggleButton::new();
    button.add(&label);
    button.set_tooltip_text(Some(tooltip));
    button
}

/// Buttons that look like one.
pub fn linked(buttons: &[&dyn AsRef<gtk::Widget>]) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.style_context().add_class("linked");
    for button in buttons {
        row.add(button.as_ref());
    }
    row
}
