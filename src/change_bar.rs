//! A bar that says that another program has changed the file, and offers to
//! reload it.

use gtk::prelude::*;

pub struct ChangeBar {
    bar: gtk::InfoBar,
    label: gtk::Label,
    reload: gtk::Button,
}

impl ChangeBar {
    /// Calls `answer` with whether to reload the file.
    pub fn new(answer: impl Fn(bool) + 'static) -> Self {
        let label = gtk::Label::new(None);
        label.set_line_wrap(true);
        label.set_xalign(0.0);
        let bar = gtk::InfoBar::new();
        bar.content_area().add(&label);
        let button = |text: &str, response| {
            let button = bar.add_button(text, response);
            button
                .and_then(|button| button.downcast::<gtk::Button>().ok())
                .expect("the bar adds buttons")
        };
        let reload = button("Reload", gtk::ResponseType::Accept);
        button("Ignore", gtk::ResponseType::Close);
        bar.connect_response(move |_, response| answer(response == gtk::ResponseType::Accept));
        bar.show_all();
        bar.hide();
        bar.set_no_show_all(true);
        Self { bar, label, reload }
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.bar.upcast_ref()
    }

    /// Shows the bar, with a warning if reloading would lose changes. `what`
    /// is the start of the sentence, such as "x.md has".
    pub fn show(&self, what: &str, loses_changes: bool) {
        let mut text = format!("{what} been changed by another program.");
        let style = self.reload.style_context();
        if loses_changes {
            text += " You have unsaved changes, which will be lost if you reload it.";
            style.add_class("destructive-action");
            self.reload.set_label("Reload and Lose Changes");
            self.bar.set_message_type(gtk::MessageType::Warning);
        } else {
            style.remove_class("destructive-action");
            self.reload.set_label("Reload");
            self.bar.set_message_type(gtk::MessageType::Info);
        }
        self.label.set_text(&text);
        self.bar.show();
    }

    pub fn hide(&self) {
        self.bar.hide();
    }

    pub fn is_visible(&self) -> bool {
        self.bar.is_visible()
    }

    #[cfg(test)]
    pub fn text(&self) -> String {
        self.label.text().into()
    }

    #[cfg(test)]
    pub fn respond(&self, reload: bool) {
        self.bar.response(if reload {
            gtk::ResponseType::Accept
        } else {
            gtk::ResponseType::Close
        });
    }
}
