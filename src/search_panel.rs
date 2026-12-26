//! The side panel that searches all files in the folder.

use crate::find::{MAX_MATCHES, Options, Query};
use crate::find_bar::{linked, option, press_option};
use crate::find_files::{self, FileHits, Hit, Message, Scope, Search};
use crate::render::escape;
use gtk::prelude::*;
use gtk::{glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

// Columns.
const MARKUP: u32 = 0;
const TOOLTIP: u32 = 1;
/// The indices of the file, and of the hit or -1.
const FILE: u32 = 2;
const HIT: u32 = 3;

/// How often to look for new results.
const INTERVAL: Duration = Duration::from_millis(40);

type Unsaved = HashMap<PathBuf, String>;

pub struct SearchPanel {
    scroller: gtk::ScrolledWindow,
    entry: gtk::SearchEntry,
    match_case: gtk::ToggleButton,
    whole_word: gtk::ToggleButton,
    is_regex: gtk::ToggleButton,
    include: gtk::SearchEntry,
    exclude: gtk::SearchEntry,
    status: gtk::Label,
    store: gtk::TreeStore,
    view: gtk::TreeView,
    root: RefCell<Option<PathBuf>>,
    results: RefCell<Vec<FileHits>>,
    search: RefCell<Option<Search>>,
    /// Counts searches, to stop the timer of an old one.
    generation: Cell<u32>,
    /// Gives the files with unsaved changes, and their texts.
    unsaved: Box<dyn Fn() -> Unsaved>,
}

impl SearchPanel {
    /// Calls `open` with the file and the match that the user picks.
    pub fn new(
        open: impl Fn(&Path, &Hit) + 'static,
        unsaved: impl Fn() -> Unsaved + 'static,
    ) -> Rc<Self> {
        let field = |placeholder: &str, tooltip: Option<&str>| {
            let entry = gtk::SearchEntry::new();
            entry.set_placeholder_text(Some(placeholder));
            entry.set_tooltip_text(tooltip);
            // Lets the panel be narrow.
            entry.set_width_chars(4);
            entry
        };
        let entry = field("Search in folder", None);
        let match_case = option("Aa", "Match Case (Alt+C)");
        let whole_word = option("<u>ab</u>", "Match Whole Word (Alt+W)");
        let is_regex = option(".*", "Use Regular Expression (Alt+R)");
        let details = option("…", "Choose which files to search");
        details.set_halign(gtk::Align::End);
        let options = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        options.add(&linked(&[&match_case, &whole_word, &is_regex]));
        options.pack_end(&details, false, false, 0);
        let example = "Such as *.md, docs or ./docs/*.txt";
        let include = field("Files to include", Some(example));
        let exclude = field("Files to exclude", Some(example));
        let status = gtk::Label::new(None);
        status.set_xalign(0.0);
        status.set_line_wrap(true);

        let store = gtk::TreeStore::new(&[
            glib::Type::STRING,
            glib::Type::STRING,
            glib::Type::I32,
            glib::Type::I32,
        ]);
        let view = gtk::TreeView::with_model(&store);
        view.set_headers_visible(false);
        view.set_enable_search(false);
        view.set_activate_on_single_click(true);
        view.set_level_indentation(-8);
        view.set_tooltip_column(TOOLTIP as i32);
        let text = gtk::CellRendererText::new();
        text.set_ellipsize(pango::EllipsizeMode::End);
        let column = gtk::TreeViewColumn::new();
        CellLayoutExt::pack_start(&column, &text, true);
        CellLayoutExt::add_attribute(&column, &text, "markup", MARKUP as i32);
        view.append_column(&column);
        let results = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        results.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        results.add(&view);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.set_border_width(6);
        for widget in [
            entry.upcast_ref::<gtk::Widget>(),
            options.upcast_ref(),
            include.upcast_ref(),
            exclude.upcast_ref(),
            status.upcast_ref(),
        ] {
            content.add(widget);
        }
        content.pack_start(&results, true, true, 0);
        // This must not keep the side panel from becoming narrow.
        let scroller = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroller.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        scroller.add(&content);
        scroller.show_all();
        for entry in [&include, &exclude] {
            entry.hide();
            entry.set_no_show_all(true);
        }

        let panel = Rc::new(Self {
            scroller,
            entry,
            match_case,
            whole_word,
            is_regex,
            include,
            exclude,
            status,
            store,
            view,
            root: RefCell::default(),
            results: RefCell::default(),
            search: RefCell::default(),
            generation: Cell::default(),
            unsaved: Box::new(unsaved),
        });

        for entry in [&panel.entry, &panel.include, &panel.exclude] {
            let weak = Rc::downgrade(&panel);
            entry.connect_search_changed(move |_| {
                if let Some(panel) = weak.upgrade() {
                    panel.start();
                }
            });
            // Enter searches again, as files may have changed.
            let weak = Rc::downgrade(&panel);
            entry.connect_activate(move |_| {
                if let Some(panel) = weak.upgrade() {
                    panel.start();
                }
            });
            let weak = Rc::downgrade(&panel);
            entry.connect_key_press_event(move |_, event| {
                let is_handled = weak.upgrade().is_some_and(|panel| {
                    let (case, word) = (&panel.match_case, &panel.whole_word);
                    press_option(event, &[('c', case), ('w', word), ('r', &panel.is_regex)])
                });
                if is_handled {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        for option in [&panel.match_case, &panel.whole_word, &panel.is_regex] {
            let weak = Rc::downgrade(&panel);
            option.connect_toggled(move |_| {
                if let Some(panel) = weak.upgrade() {
                    panel.start();
                }
            });
        }
        let (include, exclude) = (panel.include.clone(), panel.exclude.clone());
        details.connect_toggled(move |details| {
            include.set_visible(details.is_active());
            exclude.set_visible(details.is_active());
        });
        let weak = Rc::downgrade(&panel);
        panel.view.connect_row_activated(move |view, path, _| {
            let Some(panel) = weak.upgrade() else {
                return;
            };
            let indices = panel.store.iter(path).map(|iter| {
                let index = |column: u32| panel.store.value(&iter, column as i32).get::<i32>();
                (index(FILE).unwrap_or(-1), index(HIT).unwrap_or(-1))
            });
            let Some((file, hit)) = indices else {
                return;
            };
            if hit < 0 {
                if view.row_expanded(path) {
                    view.collapse_row(path);
                } else {
                    view.expand_row(path, false);
                }
                return;
            }
            let picked =
                panel.results.borrow().get(file as usize).and_then(|file| {
                    Some((file.path.clone(), file.hits.get(hit as usize)?.clone()))
                });
            if let Some((path, hit)) = picked {
                open(&path, &hit);
            }
        });
        panel
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.scroller.upcast_ref()
    }

    /// Puts the cursor in the search field, with a new text if there is one.
    pub fn focus(self: &Rc<Self>, text: Option<&str>) {
        if let Some(text) = text {
            self.entry.set_text(text);
        }
        self.entry.grab_focus();
    }

    pub fn focus_results(&self) {
        self.view.grab_focus();
    }

    /// Sets the folder to search.
    pub fn set_root(self: &Rc<Self>, root: Option<PathBuf>) {
        if *self.root.borrow() != root {
            self.root.replace(root);
            self.start();
        }
    }

    /// The text to search for, and the options.
    pub fn text(&self) -> (String, Options) {
        let options = Options {
            match_case: self.match_case.is_active(),
            whole_word: self.whole_word.is_active(),
            is_regex: self.is_regex.is_active(),
        };
        (self.entry.text().into(), options)
    }

    /// Starts over with the current text and options.
    pub fn start(self: &Rc<Self>) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.search.take();
        self.results.take();
        self.store.clear();
        let (text, options) = self.text();
        if text.is_empty() {
            self.set_status("", false);
            return;
        }
        let Some(root) = self.root.borrow().clone() else {
            self.set_status("Open a folder first.", false);
            return;
        };
        let (include, exclude) = (self.include.text(), self.exclude.text());
        let search = Query::new(&text, options, false).and_then(|query| {
            let scope = Scope::new(&root, &include, &exclude, (self.unsaved)())?;
            Ok(find_files::start(query, scope))
        });
        match search {
            Ok(search) => self.search.replace(Some(search)),
            Err(reason) => {
                self.set_status(&format!("Not valid: {reason}"), true);
                return;
            }
        };
        self.set_status("Searching…", false);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(INTERVAL, move || match weak.upgrade() {
            Some(panel) if panel.generation.get() == generation => panel.receive(),
            _ => glib::ControlFlow::Break,
        });
    }

    /// Shows the results so far.
    fn receive(&self) -> glib::ControlFlow {
        let messages: Vec<Message> = match &*self.search.borrow() {
            // A few at a time keeps the window responsive.
            Some(search) => search.messages.try_iter().take(100).collect(),
            None => return glib::ControlFlow::Break,
        };
        let mut done = None;
        for message in messages {
            match message {
                Message::File(file) => self.add(file),
                Message::Done { is_cut_off } => done = Some(is_cut_off),
            }
        }
        let results = self.results.borrow();
        let hits: usize = results.iter().map(|file| file.hits.len()).sum();
        let count = |count: usize, noun: &str| {
            format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
        };
        let summary = format!(
            "{} in {}",
            count(hits, "result"),
            count(results.len(), "file")
        );
        match done {
            None if hits == 0 => return glib::ControlFlow::Continue,
            None => {
                self.set_status(&format!("{summary}, searching…"), false);
                return glib::ControlFlow::Continue;
            }
            Some(_) if hits == 0 => self.set_status("No results", true),
            Some(true) => {
                self.set_status(
                    &format!("The first {MAX_MATCHES} results: {summary}"),
                    false,
                );
            }
            Some(false) => self.set_status(&summary, false),
        }
        drop(results);
        self.search.take();
        glib::ControlFlow::Break
    }

    fn add(&self, file: FileHits) {
        let index = self.results.borrow().len() as i32;
        let root = self.root.borrow().clone().unwrap_or_default();
        let relative = file.path.strip_prefix(&root).unwrap_or(&file.path);
        let name = relative.file_name().unwrap_or_default().to_string_lossy();
        let folder = relative.parent().unwrap_or(Path::new("")).to_string_lossy();
        let markup = format!(
            "<b>{}</b> ({}) <small>{}</small>",
            escape(&name),
            file.hits.len(),
            escape(&folder)
        );
        let tooltip = escape(&file.path.to_string_lossy());
        let columns = [MARKUP, TOOLTIP, FILE, HIT];
        let parent = self.store.insert_with_values(
            None,
            None,
            &[
                (columns[0], &markup),
                (columns[1], &tooltip),
                (columns[2], &index),
                (columns[3], &-1),
            ],
        );
        for (hit_index, hit) in file.hits.iter().enumerate() {
            let [before, found, after] = hit.shown.each_ref().map(|text| escape(text));
            let markup = format!(
                "{before}<span background=\"#ffe08a\" foreground=\"#000000\">{found}</span>{after}"
            );
            let tooltip = format!("Line {}: {before}<b>{found}</b>{after}", hit.line);
            self.store.insert_with_values(
                Some(&parent),
                None,
                &[
                    (columns[0], &markup),
                    (columns[1], &tooltip),
                    (columns[2], &index),
                    (columns[3], &(hit_index as i32)),
                ],
            );
        }
        self.results.borrow_mut().push(file);
        if let Some(path) = self.store.path(&parent) {
            self.view.expand_row(&path, false);
        }
    }

    fn set_status(&self, text: &str, is_error: bool) {
        self.status.set_text(text);
        let style = self.entry.style_context();
        if is_error {
            style.add_class("error");
        } else {
            style.remove_class("error");
        }
    }

    #[cfg(test)]
    pub fn status(&self) -> String {
        self.status.text().into()
    }

    #[cfg(test)]
    pub fn fill(&self, text: &str, options: &str, include: &str, exclude: &str) {
        self.match_case.set_active(options.contains('c'));
        self.whole_word.set_active(options.contains('w'));
        self.is_regex.set_active(options.contains('r'));
        self.entry.set_text(text);
        self.include.set_text(include);
        self.exclude.set_text(exclude);
    }

    /// Clicks a result, by the indices of the file and the hit.
    #[cfg(test)]
    pub fn click(&self, file: i32, hit: i32) {
        let path = gtk::TreePath::from_indicesv(&[file, hit]);
        assert!(self.store.iter(&path).is_some());
        self.view
            .row_activated(&path, &self.view.column(0).unwrap());
    }
}
