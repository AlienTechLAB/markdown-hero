mod editor;
mod files;
mod find;
mod find_bar;
mod highlight;
mod history;
mod links;
mod pages;
mod pdf;
mod render;
mod selection;
mod source;
mod webkit;

use editor::Editor;
use files::Files;
use find::{Query, Step};
use find_bar::{FindBar, Request};
use gtk::prelude::*;
use gtk::{gdk_pixbuf, gio, glib};
use history::{Direction, Entry, History};
use links::Links;
use pages::Pages;
use source::LineEnding;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use webkit::{Position, WebView};

const APP_ID: &str = "local.MarkdownViewer";
const APP_NAME: &str = "Markdown Viewer";
/// The sizes offered in the zoom list, in percent.
const ZOOM_LEVELS: [i32; 9] = [50, 75, 100, 125, 150, 200, 300, 400, 500];
/// The largest text file to open, in bytes. Laying out more takes too long.
const MAX_TEXT_SIZE: usize = 5_000_000;
const SIDEBAR_WIDTH: i32 = 220;
/// The answer of the button that opens a folder. GTK handles its own accepting
/// answers, such as Apply, by going into the selected folder instead.
const OPEN_FOLDER: gtk::ResponseType = gtk::ResponseType::Other(1);
// Tabs in the side panel.
const FILES_TAB: u32 = 0;
const PAGES_TAB: u32 = 1;

fn main() -> glib::ExitCode {
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_OPEN);
    app.connect_startup(|app| {
        for (action, keys) in [
            ("win.back", &["<Alt>Left"][..]),
            ("win.forward", &["<Alt>Right"]),
            ("win.open", &["<Ctrl>o"]),
            ("win.open-folder", &["<Ctrl><Shift>o"]),
            ("win.save", &["<Ctrl>s"]),
            ("win.copy", &["<Ctrl>c"]),
            ("win.select-all", &["<Ctrl>a"]),
            ("win.find", &["<Ctrl>f"]),
            ("win.replace", &["<Ctrl>h"]),
            ("win.find-next", &["F3"]),
            ("win.find-previous", &["<Shift>F3"]),
            ("win.edit", &["<Ctrl>e"]),
            ("win.pages", &["F9"]),
            ("win.sidebar", &["<Ctrl>b"]),
            ("win.print", &["<Ctrl>p"]),
            ("win.reload", &["<Ctrl>r", "F5"]),
            (
                "win.zoom-in",
                &["<Ctrl>plus", "<Ctrl>equal", "<Ctrl>KP_Add"],
            ),
            ("win.zoom-out", &["<Ctrl>minus", "<Ctrl>KP_Subtract"]),
            ("win.zoom-reset", &["<Ctrl>0", "<Ctrl>KP_0"]),
            ("win.close", &["<Ctrl>w", "<Ctrl>q"]),
        ] {
            app.set_accels_for_action(action, keys);
        }
    });
    app.connect_activate(|app| {
        Viewer::new(app);
    });
    app.connect_open(|app, files, _| {
        for file in files {
            let viewer = Viewer::new(app);
            match file.path() {
                Some(path) => viewer.open_any(&path),
                None => viewer.show_error("Only local files can be opened."),
            }
        }
    });
    app.run()
}

/// What is shown of a document.
#[derive(Clone, Copy, Debug, PartialEq)]
enum View {
    Editor,
    Pages,
    Web,
}

struct Viewer {
    window: gtk::ApplicationWindow,
    header: gtk::HeaderBar,
    sidebar: gtk::Notebook,
    files: Rc<Files>,
    stack: gtk::Stack,
    web: Rc<WebView>,
    pages: Rc<Pages>,
    editor: Editor,
    find_bar: Rc<FindBar>,
    find: gio::SimpleAction,
    replace: gio::SimpleAction,
    /// Counts searches, to recognise outdated results.
    search: Rc<Cell<u32>>,
    /// A search that has to wait until the pages have been laid out.
    waiting_step: Cell<Option<Step>>,
    /// Whether to search again shortly, as the text has changed.
    is_search_due: Cell<bool>,
    back: gio::SimpleAction,
    forward: gio::SimpleAction,
    print: gio::SimpleAction,
    reload: gio::SimpleAction,
    save: gio::SimpleAction,
    /// Whether the editor is shown instead of the preview.
    edit: gio::SimpleAction,
    /// Whether the preview is shown as printed pages.
    paged: gio::SimpleAction,
    show_sidebar: gio::SimpleAction,
    /// The zoom level in percent.
    zoom: gio::SimpleAction,
    zoom_label: gtk::Label,
    /// Counts page layouts, to recognise outdated ones.
    layout: Cell<u32>,
    is_laying_out: Cell<bool>,
    path: RefCell<Option<PathBuf>>,
    /// The file's contents when last read or written.
    on_disk: RefCell<Vec<u8>>,
    line_ending: Cell<LineEnding>,
    /// The links in the preview.
    links: RefCell<Rc<Links>>,
    /// The ID of the element to scroll to once the preview is ready.
    fragment: RefCell<Option<String>>,
    /// The position to give the web view when it is next rendered.
    scroll: RefCell<Option<Position>>,
    history: History,
    /// Whether the text has changed since the preview was rendered.
    stale: Cell<bool>,
}

impl Viewer {
    fn new(app: &gtk::Application) -> Rc<Self> {
        let show_sidebar = gtk::ToggleButton::new();
        show_sidebar.set_image(Some(&gtk::Image::from_icon_name(
            Some("sidebar-show-symbolic"),
            gtk::IconSize::Button,
        )));
        show_sidebar.set_tooltip_text(Some("Show the side panel (Ctrl+B)"));
        show_sidebar.set_action_name(Some("win.sidebar"));

        let back = gtk::Button::from_icon_name(Some("go-previous-symbolic"), gtk::IconSize::Button);
        back.set_tooltip_text(Some("Back to the previous document or page (Alt+Left)"));
        back.set_action_name(Some("win.back"));
        let forward = gtk::Button::from_icon_name(Some("go-next-symbolic"), gtk::IconSize::Button);
        forward.set_tooltip_text(Some("Forward to the next document or page (Alt+Right)"));
        forward.set_action_name(Some("win.forward"));
        let travel = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        travel.style_context().add_class("linked");
        travel.add(&back);
        travel.add(&forward);

        let reload =
            gtk::Button::from_icon_name(Some("view-refresh-symbolic"), gtk::IconSize::Button);
        reload.set_tooltip_text(Some("Reload the file from disk (Ctrl+R or F5)"));
        reload.set_action_name(Some("win.reload"));

        let paged = gtk::ToggleButton::with_label("Page View");
        paged.set_tooltip_text(Some("Show the preview as printed pages (F9)"));
        paged.set_action_name(Some("win.pages"));

        let levels = gio::Menu::new();
        for level in ZOOM_LEVELS {
            let item = gio::MenuItem::new(Some(&format!("{level}%")), None);
            item.set_action_and_target_value(Some("win.zoom"), Some(&level.to_variant()));
            levels.append_item(&item);
        }
        let zoom_label = gtk::Label::new(Some("100%"));
        zoom_label.set_width_chars(5);
        let zoom_content = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        zoom_content.add(&zoom_label);
        zoom_content.add(&gtk::Image::from_icon_name(
            Some("pan-down-symbolic"),
            gtk::IconSize::Button,
        ));
        let zoom = gtk::MenuButton::new();
        zoom.add(&zoom_content);
        zoom.set_menu_model(Some(&levels));
        zoom.set_tooltip_text(Some("Zoom (Ctrl+Plus, Ctrl+Minus, Ctrl+0)"));

        let print =
            gtk::Button::from_icon_name(Some("document-print-symbolic"), gtk::IconSize::Button);
        print.set_tooltip_text(Some("Print (Ctrl+P)"));
        print.set_action_name(Some("win.print"));

        let header = gtk::HeaderBar::new();
        header.set_show_close_button(true);
        header.set_title(Some(APP_NAME));
        header.pack_start(&show_sidebar);
        header.pack_start(&travel);
        header.pack_start(&reload);
        header.pack_end(&print);
        header.pack_end(&paged);
        header.pack_end(&zoom);

        let web = WebView::new();
        // The viewer does not exist yet, but it does once the user does something.
        let created = Rc::new(RefCell::new(Weak::<Self>::new()));
        let viewer = created.clone();
        let pages = Pages::new(move |link| {
            let viewer = viewer.borrow().upgrade();
            if let Some(viewer) = viewer {
                viewer.follow(link);
            }
        });
        let editor = Editor::new();
        let stack = gtk::Stack::new();
        stack.add(web.widget());
        stack.add(pages.sheets());
        stack.add(editor.widget());

        let viewer = created.clone();
        let files = Files::new(move |path| {
            let viewer = viewer.borrow().upgrade();
            if let Some(viewer) = viewer {
                viewer.open_picked(path);
            }
        });
        let sidebar = gtk::Notebook::new();
        sidebar.set_show_border(false);
        for (widget, title) in [(files.widget(), "Files"), (pages.thumbnails(), "Pages")] {
            sidebar.append_page(widget, Some(&gtk::Label::new(Some(title))));
            sidebar.child_set_property(widget, "tab-expand", &true.to_value());
        }
        let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
        paned.pack1(&sidebar, false, false);
        let viewer = created.clone();
        let find_bar = FindBar::new(move |request| {
            let viewer = viewer.borrow().upgrade();
            if let Some(viewer) = viewer {
                viewer.handle_find(request);
            }
        });
        let document = gtk::Box::new(gtk::Orientation::Vertical, 0);
        document.add(find_bar.widget());
        document.pack_start(&stack, true, true, 0);
        paned.pack2(&document, true, false);
        paned.set_position(SIDEBAR_WIDTH);
        paned.show_all();
        sidebar.set_current_page(Some(PAGES_TAB));
        // Only shown once there is something in it.
        sidebar.hide();
        sidebar.set_no_show_all(true);

        let window = gtk::ApplicationWindow::new(app);
        window.set_default_size(1080, 1000);
        window.set_icon(icon(128).as_ref());
        window.set_titlebar(Some(&header));
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.add(&gtk::MenuBar::from_model(&menu()));
        content.pack_start(&paned, true, true, 0);
        window.add(&content);

        let viewer = Rc::new(Self {
            window,
            header,
            sidebar,
            files,
            stack,
            web,
            pages,
            editor,
            find_bar,
            find: gio::SimpleAction::new("find", None),
            replace: gio::SimpleAction::new("replace", None),
            search: Rc::default(),
            waiting_step: Cell::default(),
            is_search_due: Cell::default(),
            back: gio::SimpleAction::new("back", None),
            forward: gio::SimpleAction::new("forward", None),
            print: gio::SimpleAction::new("print", None),
            reload: gio::SimpleAction::new("reload", None),
            save: gio::SimpleAction::new("save", None),
            edit: gio::SimpleAction::new_stateful("edit", None, &false.to_variant()),
            paged: gio::SimpleAction::new_stateful("pages", None, &true.to_variant()),
            show_sidebar: gio::SimpleAction::new_stateful("sidebar", None, &false.to_variant()),
            zoom: gio::SimpleAction::new_stateful(
                "zoom",
                Some(glib::VariantTy::INT32),
                &100i32.to_variant(),
            ),
            zoom_label,
            layout: Cell::new(0),
            is_laying_out: Cell::new(false),
            path: RefCell::new(None),
            on_disk: RefCell::default(),
            line_ending: Cell::default(),
            links: RefCell::default(),
            fragment: RefCell::default(),
            scroll: RefCell::default(),
            history: History::default(),
            stale: Cell::new(false),
        });
        created.replace(Rc::downgrade(&viewer));
        viewer.add_actions();

        let weak = Rc::downgrade(&viewer);
        viewer.web.connect_navigation(move |uri, clicked| {
            weak.upgrade().is_some_and(|v| v.navigate(uri, clicked))
        });
        let weak = Rc::downgrade(&viewer);
        viewer.pages.connect_picked(move |index| {
            if let Some(viewer) = weak.upgrade() {
                viewer.jump(|| {
                    // Thumbnails lead to a page, so show the pages.
                    if viewer.paged.is_enabled() {
                        viewer.set_paged(true);
                    }
                    viewer.pages.scroll_to_page(index);
                });
            }
        });
        let weak = Rc::downgrade(&viewer);
        viewer.web.connect_loaded(move || {
            if let Some(viewer) = weak.upgrade() {
                viewer.lay_out_pages();
            }
        });
        let weak = Rc::downgrade(&viewer);
        viewer.editor.connect_changed(move || {
            if let Some(viewer) = weak.upgrade() {
                viewer.stale.set(true);
                viewer.search_soon();
            }
        });
        let weak = Rc::downgrade(&viewer);
        viewer.window.connect_key_press_event(move |_, event| {
            if event.keyval() == gtk::gdk::keys::constants::Escape
                && let Some(viewer) = weak.upgrade()
                && viewer.find_bar.is_open()
            {
                viewer.handle_find(Request::Close);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&viewer);
        viewer.editor.connect_modified_changed(move || {
            if let Some(viewer) = weak.upgrade() {
                viewer.update_modified();
            }
        });
        let weak = Rc::downgrade(&viewer);
        viewer.window.connect_delete_event(move |_, _| {
            if weak.upgrade().is_none_or(|v| v.confirm_unsaved()) {
                glib::Propagation::Proceed
            } else {
                glib::Propagation::Stop
            }
        });
        // The window owns the viewer; everything else refers to it weakly.
        let owner = RefCell::new(Some(viewer.clone()));
        viewer.window.connect_destroy(move |_| {
            owner.take();
        });

        viewer.web.load_html(
            &render::message(
                "No document open",
                "Choose Open in the File menu, or press Ctrl+O.",
            ),
            "about:blank",
            None,
        );
        viewer.window.show_all();
        viewer
    }

    fn add_actions(self: &Rc<Self>) {
        self.update_history();
        self.add_action(&self.back, |v| v.go(Direction::Back));
        self.add_action(&self.forward, |v| v.go(Direction::Forward));
        self.find.set_enabled(false);
        self.replace.set_enabled(false);
        self.add_action(&self.find, |v| v.open_find(false));
        self.add_action(&self.replace, |v| v.open_find(true));
        self.print.set_enabled(false);
        self.reload.set_enabled(false);
        self.save.set_enabled(false);
        self.edit.set_enabled(false);
        self.paged.set_enabled(false);
        self.add_action(&self.print, |v| v.print());
        self.add_action(&self.reload, |v| v.reload());
        self.add_action(&self.save, |v| {
            v.save();
        });
        self.add_action(&self.edit, |v| v.set_editing(!v.is_editing()));
        self.add_action(&self.paged, |v| v.set_paged(!v.is_paged()));
        self.add_action(&self.show_sidebar, |v| {
            v.set_sidebar(!is_on(&v.show_sidebar));
        });
        let weak = Rc::downgrade(self);
        self.zoom.connect_activate(move |_, level| {
            if let Some(viewer) = weak.upgrade()
                && let Some(level) = level.and_then(|level| level.get::<i32>())
            {
                viewer.set_zoom(f64::from(level) / 100.0);
            }
        });
        self.window.add_action(&self.zoom);
        for (name, run) in [
            ("open", Self::choose as fn(&Rc<Self>)),
            ("open-folder", Self::choose_folder),
            ("find-next", |v| v.handle_find(Request::Next)),
            ("find-previous", |v| v.handle_find(Request::Previous)),
            ("copy", |v| v.copy()),
            ("select-all", |v| v.select_all()),
            ("about", |v| v.show_about()),
            ("zoom-in", |v| v.set_zoom((v.web.zoom() * 1.1).min(5.0))),
            ("zoom-out", |v| v.set_zoom((v.web.zoom() / 1.1).max(0.3))),
            ("zoom-reset", |v| v.set_zoom(1.0)),
            ("close", |v| v.window.close()),
        ] {
            self.add_action(&gio::SimpleAction::new(name, None), run);
        }
    }

    fn add_action(self: &Rc<Self>, action: &gio::SimpleAction, run: fn(&Rc<Self>)) {
        let weak = Rc::downgrade(self);
        action.connect_activate(move |_, _| {
            if let Some(viewer) = weak.upgrade() {
                run(&viewer);
            }
        });
        self.window.add_action(action);
    }

    /// Asks for a file or a folder to open.
    fn choose(self: &Rc<Self>) {
        // The native dialog can only offer one or the other.
        let dialog = gtk::FileChooserDialog::new(
            Some("Open File or Folder"),
            Some(&self.window),
            gtk::FileChooserAction::Open,
        );
        dialog.add_button("Cancel", gtk::ResponseType::Cancel);
        dialog
            .add_button("Open Folder", OPEN_FOLDER)
            .set_tooltip_text(Some("Open the selected folder, or else the one shown"));
        dialog.add_button("Open", gtk::ResponseType::Accept);
        dialog.set_default_response(gtk::ResponseType::Accept);

        let supported = gtk::FileFilter::new();
        supported.set_name(Some("Text files and images"));
        let images = files::IMAGES.iter().map(|(extension, _)| *extension);
        for extension in files::MARKDOWN.into_iter().chain(images) {
            supported.add_pattern(&format!("*.{extension}"));
            supported.add_pattern(&format!("*.{}", extension.to_uppercase()));
        }
        // This includes the many kinds of text, such as scripts.
        for media_type in [
            "text/plain",
            "text/*",
            "application/json",
            "application/xml",
        ] {
            supported.add_mime_type(media_type);
        }
        dialog.add_filter(supported);
        let all = gtk::FileFilter::new();
        all.set_name(Some("All files"));
        all.add_pattern("*");
        dialog.add_filter(all);

        let (response, selected, folder) = self.run_chooser(&dialog);
        let choice = match response {
            gtk::ResponseType::Accept => selected,
            OPEN_FOLDER => folder,
            _ => None,
        };
        if let Some(path) = choice {
            self.open_any(&path);
        }
    }

    fn choose_folder(self: &Rc<Self>) {
        let dialog = gtk::FileChooserDialog::new(
            Some("Open Folder"),
            Some(&self.window),
            gtk::FileChooserAction::SelectFolder,
        );
        dialog.add_button("Cancel", gtk::ResponseType::Cancel);
        dialog.add_button("Open", gtk::ResponseType::Accept);
        dialog.set_default_response(gtk::ResponseType::Accept);
        if let (gtk::ResponseType::Accept, _, Some(folder)) = self.run_chooser(&dialog) {
            self.open_folder(&folder);
        }
    }

    /// Shows a file dialog. Returns the answer, the selected item, and the
    /// selected folder or else the one shown.
    fn run_chooser(
        &self,
        dialog: &gtk::FileChooserDialog,
    ) -> (gtk::ResponseType, Option<PathBuf>, Option<PathBuf>) {
        if let Some(folder) = self.path.borrow().as_deref().and_then(Path::parent) {
            dialog.set_current_folder(folder);
        }
        // GTK selects the first item of every folder it shows. Undo that, so
        // that Open Folder does not take it for the user's choice.
        let is_new = Rc::new(Cell::new(false));
        let entered = is_new.clone();
        dialog.connect_current_folder_changed(move |_| entered.set(true));
        dialog.connect_selection_changed(move |dialog| {
            if is_new.get() && dialog.filename().is_some() {
                is_new.set(false);
                let dialog = dialog.clone();
                glib::idle_add_local_once(move || dialog.unselect_all());
            }
        });
        let response = dialog.run();
        let selected = dialog.filename();
        let folder = selected
            .clone()
            .filter(|path| path.is_dir())
            .or_else(|| dialog.current_folder());
        // SAFETY: both callers are done with the dialog.
        unsafe { dialog.destroy() };
        (response, selected, folder)
    }

    fn view(&self) -> View {
        if self.is_editing() {
            View::Editor
        } else if self.is_paged() && !self.is_image() {
            View::Pages
        } else {
            View::Web
        }
    }

    /// The text field that is being used, if any.
    fn focused_entry(&self) -> Option<gtk::Entry> {
        self.window.focused_widget()?.downcast().ok()
    }

    fn copy(&self) {
        if let Some(entry) = self.focused_entry() {
            entry.copy_clipboard();
            return;
        }
        match self.view() {
            View::Editor => self.editor.copy(),
            View::Pages => self.pages.copy(),
            View::Web => self.web.copy(),
        }
    }

    fn select_all(&self) {
        if let Some(entry) = self.focused_entry() {
            entry.select_region(0, -1);
            return;
        }
        match self.view() {
            View::Editor => self.editor.select_all(),
            View::Pages => self.pages.select_all(),
            View::Web => self.web.select_all(),
        }
    }

    fn open_find(&self, replace: bool) {
        // Start with the selected text, as VS Code does.
        let selected = match self.view() {
            _ if self.focused_entry().is_some() => String::new(),
            View::Editor => self.editor.selected_text(),
            View::Pages => self.pages.selected_text(),
            View::Web => String::new(),
        };
        let selected = selected.trim_end_matches('\n');
        let is_usable = !selected.is_empty() && !selected.contains('\n');
        if replace {
            self.show_replace();
        }
        self.find_bar.open(is_usable.then_some(selected));
        self.search(Step::Here);
    }

    /// Replacing only works in the editor.
    fn show_replace(&self) {
        if !self.is_editing() {
            self.set_editing(true);
        }
        self.find_bar.set_replacing(true);
    }

    fn handle_find(&self, request: Request) {
        match request {
            Request::Next | Request::Previous if !self.find_bar.is_open() => {
                if self.find.is_enabled() {
                    self.open_find(false);
                }
            }
            Request::Changed => self.search(Step::Here),
            Request::Next => self.search(Step::Next),
            Request::Previous => self.search(Step::Previous),
            Request::ShowReplace(true) => {
                self.show_replace();
                self.find_bar.focus();
            }
            Request::ShowReplace(false) => self.find_bar.set_replacing(false),
            Request::Replace | Request::ReplaceAll => {
                if let (View::Editor, Ok(Some(query))) = (self.view(), self.find_bar.query(false)) {
                    self.replace_found(&query, request == Request::ReplaceAll);
                }
            }
            Request::Close => {
                self.find_bar.close();
                self.clear_found();
                match self.view() {
                    View::Editor => self.editor.focus(),
                    View::Pages => self.pages.focus(),
                    View::Web => self.web.widget().grab_focus(),
                }
            }
        }
    }

    fn replace_found(&self, query: &Query, all: bool) {
        let (replacement, preserve_case) = self.find_bar.replacement();
        if all {
            let count = self.editor.replace_all(query, &replacement, preserve_case);
            // Leave the message until something else changes.
            self.is_search_due.set(false);
            self.search(Step::Stay);
            self.find_bar.show_replaced(count);
        } else {
            self.editor.replace(query, &replacement, preserve_case);
            self.search(Step::Here);
        }
    }

    fn clear_found(&self) {
        self.editor.clear_found();
        self.pages.clear_found();
        self.web.clear_found();
    }

    /// Searches the current view for the text in the find bar.
    fn search(&self, step: Step) {
        if !self.find_bar.is_open() {
            return;
        }
        let search = self.search.get() + 1;
        self.search.set(search);
        let view = self.view();
        let query = match self.find_bar.query(view == View::Pages) {
            Ok(Some(query)) => query,
            result => {
                self.clear_found();
                match result {
                    Err(reason) => self.find_bar.show_invalid(&reason),
                    Ok(_) => self.find_bar.show_empty(),
                }
                return;
            }
        };
        match view {
            View::Editor => self.find_bar.show_found(self.editor.find(&query, step)),
            View::Pages => {
                let found = self.pages.find(&query, step);
                if self.is_laying_out.get() && found.count == 0 && step != Step::Stay {
                    self.waiting_step.set(Some(step));
                }
                self.find_bar.show_found(found);
            }
            // The web view does not scroll while it is being printed.
            View::Web if self.is_laying_out.get() => {
                if step != Step::Stay {
                    self.waiting_step.set(Some(step));
                }
            }
            View::Web => {
                let (latest, bar) = (self.search.clone(), self.find_bar.clone());
                self.web.find(&query, step, move |found| {
                    if latest.get() == search {
                        bar.show_found(found);
                    }
                });
            }
        }
    }

    /// Searches again once the user stops typing in the editor.
    fn search_soon(self: &Rc<Self>) {
        if !self.is_editing() || !self.find_bar.is_open() || self.is_search_due.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
            if let Some(viewer) = weak.upgrade()
                && viewer.is_search_due.take()
                && viewer.is_editing()
            {
                viewer.search(Step::Stay);
            }
        });
    }

    fn open_any(&self, path: &Path) {
        if path.is_dir() {
            self.open_folder(path);
        } else {
            self.open(path);
        }
    }

    fn open_folder(&self, folder: &Path) {
        self.files.set_root(folder);
        self.sidebar.set_current_page(Some(FILES_TAB));
        self.set_sidebar(true);
        self.files.focus();
    }

    /// Opens a file that was picked in the side panel.
    fn open_picked(&self, path: &Path) {
        if self.path.borrow().as_deref() != Some(path) {
            self.open(path);
        }
        // The user may have kept the old file, or it may be the only one that
        // could be read.
        match self.path.borrow().as_deref() {
            Some(path) => self.files.show(path),
            None => self.files.unselect(),
        }
        self.files.focus();
    }

    fn set_sidebar(&self, shown: bool) {
        self.show_sidebar.set_state(&shown.to_variant());
        self.sidebar.set_visible(shown);
    }

    /// Opens a file in the preview, unless the user wants to keep unsaved
    /// changes to the current one.
    fn open(&self, path: &Path) {
        self.open_at(path, None);
    }

    /// Opens a file and scrolls to the element with an ID.
    fn open_at(&self, path: &Path, fragment: Option<&str>) {
        let from = self.here();
        if self.confirm_unsaved() && self.load(path) {
            if let Some(from) = from.filter(|from| from.path != path) {
                self.leave(from);
            }
            self.fragment.replace(fragment.map(str::to_owned));
            self.set_editing(false);
        }
    }

    /// The place being read, unless no document is open.
    fn here(&self) -> Option<Entry> {
        Some(Entry {
            path: self.path.borrow().clone()?,
            paged: self.is_paged(),
            place: self.pages.place(),
            fragment: self.fragment.borrow().clone(),
            scroll: self.web.position(),
        })
    }

    /// Remembers a place to go back to.
    fn leave(&self, from: Entry) {
        self.history.leave(from);
        self.update_history();
    }

    fn update_history(&self) {
        let has = |direction| self.history.next(direction).is_some();
        self.back.set_enabled(has(Direction::Back));
        self.forward.set_enabled(has(Direction::Forward));
    }

    /// Goes elsewhere on the pages, and remembers the old place if that is far
    /// enough away.
    fn jump(&self, run: impl FnOnce()) {
        let from = self.here();
        run();
        let Some(from) = from else {
            return;
        };
        let is_near = match (from.place, self.pages.place()) {
            (Some((page, y)), Some((new_page, new_y))) => {
                page == new_page && (y - new_y).abs() < 0.05
            }
            (from, to) => from == to,
        };
        if !is_near || from.paged != self.is_paged() {
            self.leave(from);
        }
    }

    fn go(&self, direction: Direction) {
        let Some(entry) = self.history.next(direction) else {
            return;
        };
        let from = self.here();
        if from.as_ref().is_some_and(|from| from.path == entry.path) {
            // Otherwise it might look as if nothing happened.
            self.paged.set_state(&entry.paged.to_variant());
        } else {
            if !self.confirm_unsaved() {
                return;
            }
            if !self.load(&entry.path) {
                // Do not get stuck at a file that is gone.
                self.history.skip(direction);
                self.update_history();
                return;
            }
        }
        self.history.go(direction, from);
        self.update_history();
        // These wait for the pages if they have not been laid out yet.
        if let Some(place) = entry.place {
            self.pages.scroll_to_place(place);
        }
        let waiting = entry.fragment.filter(|id| !self.pages.scroll_to(id));
        self.fragment.replace(waiting);
        self.scroll.replace(Some(entry.scroll));
        self.set_editing(false);
        // The preview may not have needed rendering.
        if let Some(position) = self.scroll.take() {
            self.web.scroll_to(position);
        }
    }

    /// Follows a link as written in the document.
    fn follow(&self, link: &str) {
        let base = match self.path.borrow().as_deref() {
            Some(path) => gio::File::for_path(path).uri(),
            None => return,
        };
        match glib::Uri::resolve_relative(Some(&base), link, glib::UriFlags::PARSE_RELAXED) {
            Ok(uri) => self.open_link(&uri),
            Err(error) => self.show_error(&format!("Could not open {link}: {error}")),
        }
    }

    /// Opens the address of a link, in this window if it is a file that can be
    /// shown here.
    fn open_link(&self, uri: &str) {
        let (address, fragment) = match uri.split_once('#') {
            Some((address, fragment)) => (address, Some(fragment)),
            None => (uri, None),
        };
        let fragment = fragment.map(|fragment| {
            glib::Uri::unescape_string(fragment, None::<&str>)
                .map_or_else(|| fragment.to_owned(), Into::into)
        });
        let path = gio::File::for_uri(address).path();
        if let Some(path) = path.filter(|_| address.starts_with("file:")) {
            if self.path.borrow().as_deref() == Some(&path) {
                self.jump(|| {
                    // Without a known element, go to the top like a browser.
                    if !fragment.is_some_and(|id| self.pages.scroll_to(&id)) {
                        self.pages.scroll_to_top();
                    }
                });
                return;
            }
            if !path.exists() {
                self.show_error(&format!("{} does not exist.", path.display()));
                return;
            }
            if path.is_dir() {
                self.open_folder(&path);
                return;
            }
            if files::is_supported(&path) {
                self.open_at(&path, fragment.as_deref());
                return;
            }
        }
        let time = gtk::current_event_time();
        if let Err(error) = gtk::show_uri_on_window(Some(&self.window), uri, time) {
            self.show_error(&format!("Could not open {uri}: {error}"));
        }
    }

    fn reload(&self) {
        let path = self.path.borrow().clone();
        if let Some(path) = path
            && self.confirm_unsaved()
            && self.load(&path)
        {
            // Stay in the editor, if that is still possible.
            self.set_editing(self.is_editing() && self.edit.is_enabled());
        }
    }

    /// Reads a file into the editor. Returns whether that worked.
    fn load(&self, path: &Path) -> bool {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.show_error(&format!("Could not open {}: {error}", path.display()));
                return false;
            }
        };
        if files::image_type(path).is_none() {
            let problem = if bytes.contains(&0) {
                Some("it is not a text file")
            } else if bytes.len() > MAX_TEXT_SIZE {
                Some("it is larger than 5 MB")
            } else {
                None
            };
            if let Some(problem) = problem {
                self.show_error(&format!("Could not open {}: {problem}.", path.display()));
                return false;
            }
        }
        // Images are only shown, even if they are text like SVG.
        let decoded = match files::image_type(path) {
            Some(_) => None,
            None => source::decode(&bytes),
        };
        self.reload.set_enabled(true);
        self.edit.set_enabled(decoded.is_some());
        let (text, line_ending) = decoded.unwrap_or_default();
        let previous = self.path.replace(Some(path.to_owned()));
        if previous.as_deref() != Some(path) {
            self.pages.clear();
            self.files.show(path);
        }
        if previous.is_none() {
            self.set_sidebar(true);
        }
        self.on_disk.replace(bytes);
        self.line_ending.set(line_ending);
        self.editor.load(&text, path);
        self.stale.set(true);

        let folder = path.parent().unwrap_or(Path::new(""));
        self.header.set_subtitle(Some(&folder.to_string_lossy()));
        self.update_modified();
        true
    }

    /// Writes the text to its file. Returns whether that worked.
    fn save(&self) -> bool {
        let Some(path) = self.path.borrow().clone() else {
            return false;
        };
        // A missing file is simply written again.
        if std::fs::read(&path).is_ok_and(|bytes| bytes != *self.on_disk.borrow())
            && !self.confirm_overwrite()
        {
            return false;
        }
        let bytes = source::encode(&self.editor.text(), self.line_ending.get());
        // This replaces the file in one step, so a failure cannot truncate it.
        let result = gio::File::for_path(&path).replace_contents(
            &bytes,
            None,
            false,
            gio::FileCreateFlags::NONE,
            gio::Cancellable::NONE,
        );
        if let Err(error) = result {
            self.show_error(&format!("Could not save {}: {error}", path.display()));
            return false;
        }
        self.on_disk.replace(bytes);
        self.editor.set_unmodified();
        true
    }

    fn is_editing(&self) -> bool {
        is_on(&self.edit)
    }

    fn is_paged(&self) -> bool {
        is_on(&self.paged)
    }

    fn set_paged(&self, paged: bool) {
        self.paged.set_state(&paged.to_variant());
        self.show_preview();
    }

    fn is_image(&self) -> bool {
        let path = self.path.borrow();
        path.as_deref().and_then(files::image_type).is_some()
    }

    fn show_preview(&self) {
        if self.view() == View::Pages {
            self.stack.set_visible_child(self.pages.sheets());
            self.pages.focus();
        } else {
            self.stack.set_visible_child(self.web.widget());
            self.web.widget().grab_focus();
        }
        self.search(Step::Stay);
    }

    /// Prints the preview in the background to find out what its pages are.
    fn lay_out_pages(self: &Rc<Self>) {
        if self.path.borrow().is_none() {
            return;
        }
        let layout = self.layout.get() + 1;
        self.layout.set(layout);
        // WebKit cannot print twice at the same time. The running layout is now
        // outdated, and starts this one when it is done.
        if self.is_laying_out.replace(true) {
            return;
        }
        // The runtime directory is private to the user.
        let name = format!(
            "markdown-viewer-{}-{}.pdf",
            std::process::id(),
            glib::uuid_string_random()
        );
        let file = glib::user_runtime_dir().join(name);
        let weak = Rc::downgrade(self);
        self.web.print_to_pdf(&file.clone(), move |result| {
            let data = std::fs::read(&file);
            // It does not exist if printing failed.
            let _ = std::fs::remove_file(&file);
            let Some(viewer) = weak.upgrade() else {
                return;
            };
            viewer.is_laying_out.set(false);
            let step = viewer.waiting_step.take().unwrap_or(Step::Stay);
            if viewer.layout.get() != layout {
                viewer.lay_out_pages();
                return;
            }
            let pages = result
                .map_err(|error| error.to_string())
                .and_then(|()| data.map_err(|error| error.to_string()))
                .and_then(|data| pdf::pages(data).map_err(|error| error.to_string()));
            match pages {
                Ok(pages) => {
                    viewer.pages.show(pages, viewer.links.borrow().clone());
                    if let Some(id) = viewer.fragment.take() {
                        viewer.pages.scroll_to(&id);
                    }
                    if !viewer.is_editing() {
                        viewer.search(step);
                    }
                }
                Err(error) => {
                    viewer.pages.clear();
                    viewer.paged.set_state(&false.to_variant());
                    if !viewer.is_editing() {
                        viewer.show_preview();
                    }
                    viewer.show_error(&format!("Could not lay out the pages: {error}"));
                }
            }
        });
    }

    fn set_editing(&self, editing: bool) {
        self.edit.set_state(&editing.to_variant());
        // Printing uses the preview, which may be out of date while editing.
        self.print.set_enabled(!editing);
        self.paged.set_enabled(!editing && !self.is_image());
        // While editing, the pages may be out of date too.
        self.pages.thumbnails().set_sensitive(!editing);
        self.find.set_enabled(!self.is_image());
        self.replace.set_enabled(self.edit.is_enabled());
        self.find_bar.set_editable(self.edit.is_enabled());
        if !editing {
            self.find_bar.set_replacing(false);
        }
        if self.is_image() {
            self.find_bar.close();
        }
        if editing {
            self.stack.set_visible_child(self.editor.widget());
            self.editor.focus();
            self.search(Step::Stay);
        } else {
            // An up-to-date preview keeps its scroll position.
            if self.stale.replace(false) {
                self.render();
            }
            self.show_preview();
        }
    }

    fn render(&self) {
        let path = self.path.borrow();
        let Some(path) = path.as_deref() else {
            return;
        };
        let mut links = Links::default();
        let html = if let Some(media_type) = files::image_type(path) {
            render::image(&self.on_disk.borrow(), media_type)
        } else {
            let text = if self.edit.is_enabled() {
                self.editor.text()
            } else {
                String::from_utf8_lossy(&self.on_disk.borrow()).into_owned()
            };
            if files::is_markdown(path) {
                let html;
                (html, links) = render::document(&text);
                html
            } else {
                render::source(
                    &highlight::html(&text, path, false),
                    &highlight::html(&text, path, true),
                )
            }
        };
        self.links.replace(Rc::new(links));
        let mut uri = gio::File::for_path(path).uri().to_string();
        if let Some(id) = self.fragment.borrow().as_deref() {
            // The web view scrolls there by itself.
            uri = format!("{uri}#{}", glib::Uri::escape_string(id, None, false));
        }
        self.web.load_html(&html, &uri, self.scroll.take());
    }

    /// Shows in the title whether there are unsaved changes.
    fn update_modified(&self) {
        let modified = self.editor.is_modified();
        self.save.set_enabled(modified);
        let title = format!("{}{}", if modified { "● " } else { "" }, self.file_name());
        self.header.set_title(Some(&title));
        self.window.set_title(&title);
    }

    fn file_name(&self) -> String {
        let path = self.path.borrow();
        let name = path.as_deref().and_then(Path::file_name);
        name.unwrap_or_default().to_string_lossy().into_owned()
    }

    fn set_zoom(&self, level: f64) {
        self.web.set_zoom(level);
        self.pages.set_zoom(level);
        self.editor.set_zoom(level);
        let percent = (level * 100.0).round() as i32;
        self.zoom.set_state(&percent.to_variant());
        self.zoom_label.set_text(&format!("{percent}%"));
    }

    /// Offers to save unsaved changes. Returns whether to go ahead with
    /// something that would lose them.
    fn confirm_unsaved(&self) -> bool {
        if !self.editor.is_modified() {
            return true;
        }
        let response = self.ask(
            &format!("Save changes to {}?", self.file_name()),
            "Your changes will be lost if you don't save them.",
            &[
                ("Don't Save", gtk::ResponseType::No),
                ("Cancel", gtk::ResponseType::Cancel),
                ("Save", gtk::ResponseType::Yes),
            ],
        );
        match response {
            gtk::ResponseType::Yes => self.save(),
            gtk::ResponseType::No => true,
            _ => false,
        }
    }

    fn confirm_overwrite(&self) -> bool {
        let response = self.ask(
            &format!("{} has changed on disk", self.file_name()),
            "Another program changed the file. Saving will overwrite those changes.",
            &[
                ("Overwrite", gtk::ResponseType::Yes),
                ("Cancel", gtk::ResponseType::Cancel),
            ],
        );
        response == gtk::ResponseType::Yes
    }

    /// Asks a question. The last button is the default.
    fn ask(
        &self,
        question: &str,
        details: &str,
        buttons: &[(&str, gtk::ResponseType)],
    ) -> gtk::ResponseType {
        let dialog = gtk::MessageDialog::new(
            Some(&self.window),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            gtk::MessageType::Question,
            gtk::ButtonsType::None,
            question,
        );
        dialog.set_secondary_text(Some(details));
        for &(label, response) in buttons {
            dialog.add_button(label, response);
            dialog.set_default_response(response);
        }
        let response = dialog.run();
        // SAFETY: the dialog was created above and is not used again. Closing
        // it instead would leave it on screen until the main loop is idle.
        unsafe { dialog.destroy() };
        response
    }

    fn print(&self) {
        let path = self.path.borrow().clone();
        let name = path
            .as_deref()
            .and_then(Path::file_stem)
            .unwrap_or_default();
        let window = self.window.clone();
        self.web.print(
            self.window.upcast_ref(),
            &name.to_string_lossy(),
            move |error| {
                error_dialog(&window, &format!("Printing failed: {error}"));
            },
        );
    }

    /// Decides whether the web view itself may go to `uri`. It only ever shows
    /// the open document, so other links are opened elsewhere.
    fn navigate(self: &Rc<Self>, uri: &str, clicked: bool) -> bool {
        let target = uri.split('#').next().unwrap_or_default();
        let current = self
            .path
            .borrow()
            .as_ref()
            .map(|p| gio::File::for_path(p).uri());
        if target == "about:blank" {
            return true;
        }
        if current.is_some_and(|c| c == target) {
            // The web view goes to another section by itself.
            if clicked && let Some(mut from) = self.here() {
                from.scroll = self.web.position_before_input();
                self.leave(from);
            }
            return true;
        }
        if clicked {
            // Opening may ask about unsaved changes, which has to wait until
            // the web view has its answer.
            let (viewer, uri) = (self.clone(), uri.to_owned());
            glib::idle_add_local_once(move || viewer.open_link(&uri));
        }
        false
    }

    fn show_about(&self) {
        let dialog = gtk::AboutDialog::new();
        dialog.set_transient_for(Some(&self.window));
        dialog.set_modal(true);
        dialog.set_logo(icon(128).as_ref());
        dialog.set_program_name(APP_NAME);
        dialog.set_version(Some(env!("CARGO_PKG_VERSION")));
        dialog.set_comments(Some(&format!(
            "Commit: {}\nBuilt: {}",
            env!("MARKDOWN_VIEWER_COMMIT"),
            build_time()
        )));
        dialog.connect_response(|dialog, _| dialog.close());
        dialog.set_website(Some("http://alientechlab.com"));
        dialog.set_website_label(Some("alientechlab.com"));
        // The header otherwise holds a switcher for pages that are not used.
        dialog.set_title("About");
        if let Some(header) = dialog
            .header_bar()
            .and_then(|header| header.downcast::<gtk::HeaderBar>().ok())
        {
            header.set_custom_title(gtk::Widget::NONE);
            header.set_title(Some("About"));
        }
        dialog.show();
        // Without this, a text cursor appears in the name.
        dialog.set_focus(gtk::Widget::NONE);
    }

    fn show_error(&self, text: &str) {
        error_dialog(&self.window, text);
    }
}

/// The contents of the menu bar. GTK adds the keyboard shortcuts.
fn menu() -> gio::Menu {
    let menu = gio::Menu::new();
    for (title, sections) in [
        (
            "_File",
            &[
                &[
                    ("_Open…", "win.open"),
                    ("Open _Folder…", "win.open-folder"),
                    ("_Save", "win.save"),
                ][..],
                &[("_Reload", "win.reload"), ("_Print…", "win.print")],
                &[("_Close", "win.close")],
            ][..],
        ),
        (
            "_Edit",
            &[
                &[("_Copy", "win.copy"), ("Select _All", "win.select-all")],
                &[
                    ("_Find…", "win.find"),
                    ("Find _Next", "win.find-next"),
                    ("Find _Previous", "win.find-previous"),
                    ("_Replace…", "win.replace"),
                ],
                &[("_Edit Document", "win.edit")],
            ],
        ),
        (
            "_View",
            &[
                &[("_Page View", "win.pages"), ("_Side Panel", "win.sidebar")],
                &[
                    ("Zoom _In", "win.zoom-in"),
                    ("Zoom _Out", "win.zoom-out"),
                    ("_Normal Size", "win.zoom-reset"),
                ],
                &[("_Back", "win.back"), ("_Forward", "win.forward")],
            ],
        ),
        ("_Help", &[&[("_About", "win.about")]]),
    ] {
        let submenu = gio::Menu::new();
        for items in sections {
            let section = gio::Menu::new();
            for (label, action) in *items {
                section.append(Some(label), Some(action));
            }
            submenu.append_section(None, &section);
        }
        menu.append_submenu(Some(title), &submenu);
    }
    menu
}

/// The state of an on/off action.
fn is_on(action: &gio::SimpleAction) -> bool {
    action.state().and_then(|s| s.get()).unwrap_or(false)
}

/// The app's icon, which is built in so that it does not need installing.
fn icon(size: i32) -> Option<gdk_pixbuf::Pixbuf> {
    let data = glib::Bytes::from_static(include_bytes!("../local.MarkdownViewer.svg"));
    let stream = gio::MemoryInputStream::from_bytes(&data);
    let cancellable = gio::Cancellable::NONE;
    gdk_pixbuf::Pixbuf::from_stream_at_scale(&stream, size, size, true, cancellable).ok()
}

/// The build time in the user's time zone.
fn build_time() -> String {
    env!("MARKDOWN_VIEWER_BUILD_TIME")
        .parse()
        .ok()
        .and_then(|seconds| glib::DateTime::from_unix_local(seconds).ok())
        .and_then(|time| time.format("%Y-%m-%d %H:%M:%S %Z").ok())
        .map_or_else(|| "unknown".into(), Into::into)
}

fn error_dialog(window: &gtk::ApplicationWindow, text: &str) {
    let dialog = gtk::MessageDialog::new(
        Some(window),
        gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
        gtk::MessageType::Error,
        gtk::ButtonsType::Close,
        text,
    );
    dialog.connect_response(|dialog, _| dialog.close());
    dialog.show();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle() {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while std::time::Instant::now() < until {
            while gtk::events_pending() {
                gtk::main_iteration();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Waits for the pages to be laid out, which takes longer on a busy computer.
    fn wait_for_pages(viewer: &Viewer, is_done: impl Fn(usize) -> bool) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !is_done(viewer.pages.state().0) && std::time::Instant::now() < until {
            settle();
        }
        settle();
    }

    /// Saves a picture of the window, if `SCREENSHOTS` names a folder for it.
    fn screenshot(window: &(impl IsA<gtk::Window> + IsA<gtk::Widget>), name: &str) {
        let Some(folder) = std::env::var_os("SCREENSHOTS") else {
            return;
        };
        let (width, height) = window.size();
        let format = gtk::cairo::Format::Rgb24;
        let mut surface = gtk::cairo::ImageSurface::create(format, width, height).unwrap();
        window.draw(&gtk::cairo::Context::new(&surface).unwrap());
        let mut image = format!("P6 {width} {height} 255\n").into_bytes();
        for pixel in surface.data().unwrap().chunks(4) {
            image.extend([pixel[2], pixel[1], pixel[0]]);
        }
        std::fs::write(Path::new(&folder).join(format!("{name}.ppm")), image).unwrap();
    }

    /// Answers the next question the viewer asks.
    fn answer(response: gtk::ResponseType) -> Rc<Cell<bool>> {
        let asked = Rc::new(Cell::new(false));
        let result = asked.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
            for window in gtk::Window::list_toplevels() {
                if let Ok(dialog) = window.downcast::<gtk::MessageDialog>()
                    && dialog.is_visible()
                {
                    asked.set(true);
                    dialog.response(response);
                    return glib::ControlFlow::Break;
                }
            }
            glib::ControlFlow::Continue
        });
        result
    }

    /// Goes to a folder in the next file dialog, selects one of its items if
    /// asked to, and presses Open Folder.
    fn press_open_folder(button: gtk::ResponseType, folder: PathBuf, selected: Option<PathBuf>) {
        let steps = Cell::new(0);
        glib::timeout_add_local(std::time::Duration::from_millis(700), move || {
            let dialog = gtk::Window::list_toplevels()
                .into_iter()
                .find_map(|window| window.downcast::<gtk::FileChooserDialog>().ok());
            let Some(dialog) = dialog else {
                return glib::ControlFlow::Break;
            };
            match steps.replace(steps.get() + 1) {
                0 => {
                    dialog.set_current_folder(&folder);
                }
                1 => {
                    if let Some(path) = &selected {
                        dialog.select_filename(path);
                    }
                }
                2 => {
                    let button = dialog.widget_for_response(button).unwrap();
                    button.downcast::<gtk::Button>().unwrap().clicked();
                }
                // The button did not work.
                _ => dialog.response(gtk::ResponseType::Cancel),
            }
            glib::ControlFlow::Continue
        });
    }

    /// Opens a window, and creates a folder for test files.
    fn start(name: &str) -> (Rc<Viewer>, PathBuf) {
        gtk::init().unwrap();
        // The virtual display has no resolution, which confuses WebKit.
        let settings = gtk::Settings::default().unwrap();
        settings.set_gtk_xft_dpi(96 * 1024);
        let app = gtk::Application::new(None, gio::ApplicationFlags::NON_UNIQUE);
        app.register(gio::Cancellable::NONE).unwrap();
        let folder = format!("markdown-viewer-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let viewer = Viewer::new(&app);
        // Tests run on a worker thread, but WebKit would destroy its shared
        // context on the main thread at exit, and abort. Keep it alive instead.
        let context: glib::Object = viewer.web.widget().property("web-context");
        std::mem::forget(context);
        (viewer, folder)
    }

    #[test]
    #[ignore = "needs a display"]
    fn edits_and_saves() {
        let (viewer, folder) = start("edits");
        let path = folder.join("test.md");
        std::fs::write(&path, "# One\r\n").unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();
        let run = |name: &str| viewer.window.lookup_action(name).unwrap().activate(None);
        let buffer = || {
            let scroller = viewer.editor.widget().clone();
            let view = scroller.downcast::<gtk::Bin>().unwrap().child().unwrap();
            view.downcast::<gtk::TextView>().unwrap().buffer().unwrap()
        };
        let append = |text: &str| buffer().insert(&mut buffer().end_iter(), text);
        assert!(!viewer.edit.is_enabled() && !viewer.reload.is_enabled());

        run("about");
        settle();
        let about = gtk::Window::list_toplevels()
            .into_iter()
            .find_map(|window| window.downcast::<gtk::AboutDialog>().ok())
            .unwrap();
        assert!(about.logo().is_some());
        assert_eq!(about.website_label().unwrap(), "alientechlab.com");
        screenshot(&about, "about");
        about.close();
        settle();

        viewer.open(&path);
        settle();
        assert!(!viewer.is_editing() && !viewer.save.is_enabled());

        // Every item in the menu bar has an action, and choosing one runs it.
        let content = viewer.window.child().unwrap().downcast::<gtk::Box>();
        let bar = content.unwrap().children().remove(0);
        let titles = bar.downcast::<gtk::MenuBar>().unwrap().children();
        let title = titles[1].downcast_ref::<gtk::MenuItem>().unwrap();
        let submenu = title.submenu().unwrap().downcast::<gtk::Menu>().unwrap();
        let edit = submenu.children().pop().unwrap();
        edit.downcast_ref::<gtk::MenuItem>().unwrap().activate();
        settle();
        assert!(viewer.is_editing());
        run("edit");
        let actions = viewer.window.list_actions();
        let model = menu();
        let mut items = 0;
        for title in 0..model.n_items() {
            let submenu = model.item_link(title, "submenu").unwrap();
            for section in 0..submenu.n_items() {
                let section = submenu.item_link(section, "section").unwrap();
                for item in 0..section.n_items() {
                    let action = section.item_attribute_value(item, "action", None).unwrap();
                    let action = action.str().unwrap().strip_prefix("win.").unwrap();
                    assert!(actions.iter().any(|name| name == action), "{action}");
                    items += 1;
                }
            }
        }
        assert_eq!(items, 21);

        // Reloading picks up a change by another program.
        std::fs::write(&path, "# New\r\n").unwrap();
        run("reload");
        assert_eq!(viewer.editor.text(), "# New\n");
        std::fs::write(&path, "# One\r\n").unwrap();
        run("reload");
        assert!(!viewer.is_editing());

        // Edit, preview and save.
        run("edit");
        settle();
        assert!(viewer.is_editing() && !viewer.print.is_enabled());
        append("two\n");
        assert!(viewer.save.is_enabled() && viewer.stale.get());
        assert_eq!(viewer.window.title().unwrap(), "● test.md");
        run("zoom-in");
        settle();
        run("edit");
        assert!(!viewer.is_editing() && !viewer.stale.get());
        assert_eq!(read(), "# One\r\n");
        run("save");
        assert_eq!(read(), "# One\r\ntwo\r\n");
        assert_eq!(viewer.window.title().unwrap(), "test.md");

        // A change by another program is only overwritten on request.
        append("three\n");
        std::fs::write(&path, "other").unwrap();
        let asked = answer(gtk::ResponseType::Cancel);
        assert!(!viewer.save() && asked.get());
        assert_eq!(read(), "other");
        let asked = answer(gtk::ResponseType::Yes);
        assert!(viewer.save() && asked.get());
        assert_eq!(read(), "# One\r\ntwo\r\nthree\r\n");

        // Unsaved changes survive cancelling, and closing asks about them.
        append("four\n");
        let asked = answer(gtk::ResponseType::Cancel);
        run("reload");
        assert!(asked.get() && viewer.editor.is_modified());
        let asked = answer(gtk::ResponseType::Cancel);
        run("close");
        settle();
        assert!(asked.get() && viewer.window.is_visible());
        let asked = answer(gtk::ResponseType::No);
        run("reload");
        assert!(asked.get() && !viewer.editor.is_modified());
        assert!(!viewer.editor.text().contains("four"));

        // The preview shows the pages that would be printed.
        let section = "## Section\n\nSome [linked](http://example.org) text.\n\n".repeat(400);
        std::fs::write(&path, &section).unwrap();
        run("reload");
        settle();
        settle();
        wait_for_pages(&viewer, |count| count > 1);
        let (count, selected, y) = viewer.pages.state();
        assert!(count > 20 && selected == Some(0) && y == 0.0, "{count} {y}");
        viewer.pages.click(count as i32 - 1);
        assert_eq!(viewer.pages.state().1, Some(count as i32 - 1));
        viewer.pages.click(15);
        let before = viewer.pages.state();
        assert_eq!(before.1, Some(15));
        // Refreshing and zooming stay on the same page.
        run("reload");
        settle();
        settle();
        assert_eq!(viewer.pages.state(), before);
        run("zoom-in");
        settle();
        assert_eq!(viewer.pages.state().1, Some(15));
        // Thumbnails follow the width of their panel, within limits.
        let before = viewer.pages.state();
        let resize = |width| {
            let paned = viewer.sidebar.parent().unwrap();
            paned.downcast::<gtk::Paned>().unwrap().set_position(width);
            settle();
            viewer.pages.thumbnail_width()
        };
        assert!((60..150).contains(&resize(10)));
        assert_eq!(resize(600), 400);
        assert_eq!(resize(276), 260);
        assert_eq!(viewer.pages.state(), before);
        screenshot(&viewer.window, "pages");
        run("zoom-reset");
        run("pages");
        assert_eq!(
            viewer.stack.visible_child().as_ref(),
            Some(viewer.web.widget())
        );
        // Picking a thumbnail goes back to the pages.
        viewer.pages.click(3);
        settle();
        assert!(viewer.is_paged());
        assert_eq!(viewer.pages.state().1, Some(3));

        // The zoom list.
        let zoom = |level: i32| {
            viewer.zoom.activate(Some(&level.to_variant()));
            settle();
            viewer.zoom_label.text().to_string()
        };
        assert_eq!(zoom(50), "50%");
        assert!((viewer.web.zoom() - 0.5).abs() < 0.001);
        assert_eq!(viewer.pages.state().1, Some(3));
        screenshot(&viewer.window, "small");
        run("zoom-in");
        assert_eq!(viewer.zoom_label.text(), "55%");
        assert_eq!(zoom(100), "100%");

        // Another file starts at the top.
        let other = folder.join("other.md");
        std::fs::write(&other, "# Short").unwrap();
        viewer.open(&other);
        settle();
        settle();
        wait_for_pages(&viewer, |count| count == 1);
        assert_eq!(viewer.pages.state(), (1, Some(0), 0.0));
        std::fs::write(&path, section.repeat(4)).unwrap();
        viewer.open(&path);
        settle();
        settle();
        settle();
        wait_for_pages(&viewer, |count| count > 1);
        let count = viewer.pages.state().0 as i32;
        viewer.pages.click(count - 2);
        settle();
        assert_eq!(viewer.pages.state().1, Some(count - 2));
        screenshot(&viewer.window, "long");

        // The folder tree.
        let tree = folder.join("tree");
        std::fs::create_dir_all(tree.join("Sub/deep")).unwrap();
        std::fs::create_dir_all(tree.join("empty")).unwrap();
        for name in ["b.md", "A.MD", "notes.txt", ".hidden.md", "Sub/deep/c.md"] {
            std::fs::write(tree.join(name), format!("# {name}")).unwrap();
        }
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='300' height='200'>\
                   <circle cx='150' cy='100' r='90' fill='teal'/></svg>";
        std::fs::write(tree.join("pic.svg"), svg).unwrap();
        std::fs::write(tree.join("data.bin"), b"a\0b").unwrap();
        let script = "#!/bin/bash\n# Hi <there>\nif true; then\n\techo \"done & dusted\"\nfi\n";
        std::fs::write(tree.join("run"), script).unwrap();
        let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(tree.join("run"), executable).unwrap();
        viewer.open_any(&tree);
        settle();
        assert!(viewer.sidebar.is_visible());
        assert_eq!(viewer.sidebar.current_page(), Some(FILES_TAB));

        // Open Folder opens the selected folder, or else the one shown.
        let root = || viewer.files.root().unwrap();
        let accept = gtk::ResponseType::Accept;
        for (action, button, selected) in [
            ("open", OPEN_FOLDER, Some(tree.join("Sub"))),
            ("open", OPEN_FOLDER, None),
            ("open-folder", accept, Some(tree.join("Sub"))),
            ("open-folder", accept, None),
        ] {
            let expected = selected.as_ref().unwrap_or(&tree).clone();
            viewer.set_sidebar(false);
            press_open_folder(button, tree.clone(), selected);
            run(action);
            // Twice, so that the helper notices that the dialog is gone.
            settle();
            settle();
            assert_eq!(root(), expected);
            assert!(viewer.sidebar.is_visible());
            assert_eq!(viewer.sidebar.current_page(), Some(FILES_TAB));
        }
        let names = [
            "empty",
            "Sub",
            "A.MD",
            "b.md",
            "[data.bin]",
            "notes.txt",
            "pic.svg",
            "run",
        ];
        assert_eq!(viewer.files.rows(), names);
        let opened = || viewer.path.borrow().clone().unwrap();
        viewer.files.click(&tree.join("b.md"));
        settle();
        assert_eq!(opened(), tree.join("b.md"));
        // Other files do nothing, and folders expand and collapse.
        viewer.files.click(&tree.join("data.bin"));
        assert_eq!(opened(), tree.join("b.md"));
        assert_eq!(viewer.files.selected(), Some(tree.join("b.md")));
        viewer.files.click(&tree.join("empty"));
        assert_eq!(viewer.files.rows()[..2], ["empty", "  [Empty folder]"]);
        viewer.files.click(&tree.join("empty"));
        assert_eq!(viewer.files.rows(), names);
        viewer.files.click(&tree.join("Sub/deep/c.md"));
        settle();
        assert_eq!(opened(), tree.join("Sub/deep/c.md"));
        assert_eq!(viewer.files.selected(), Some(opened()));
        assert_eq!(
            viewer.files.rows()[..4],
            ["empty", "Sub", "  deep", "    c.md"]
        );
        // Changes by other programs show up without disturbing the rest.
        std::fs::write(tree.join("Sub/new.md"), "").unwrap();
        std::fs::remove_file(tree.join("A.MD")).unwrap();
        settle();
        settle();
        assert_eq!(
            viewer.files.rows(),
            [
                "empty",
                "Sub",
                "  deep",
                "    c.md",
                "  new.md",
                "b.md",
                "[data.bin]",
                "notes.txt",
                "pic.svg",
                "run"
            ]
        );
        assert_eq!(viewer.files.selected(), Some(opened()));
        // Unsaved changes can be kept, which also keeps the selection.
        run("edit");
        append("more");
        let asked = answer(gtk::ResponseType::Cancel);
        viewer.files.click(&tree.join("b.md"));
        assert!(asked.get() && viewer.is_editing());
        assert_eq!(viewer.files.selected(), Some(tree.join("Sub/deep/c.md")));
        screenshot(&viewer.window, "files");
        let asked = answer(gtk::ResponseType::No);
        viewer.files.click(&tree.join("pic.svg"));
        settle();
        assert!(asked.get() && !viewer.edit.is_enabled() && !viewer.paged.is_enabled());
        assert_eq!(
            viewer.stack.visible_child().as_ref(),
            Some(viewer.web.widget())
        );
        settle();
        wait_for_pages(&viewer, |count| count == 1);
        assert_eq!(viewer.pages.state().0, 1);
        assert!(!viewer.pages.is_blank(0));
        screenshot(&viewer.window, "image");

        // Text files have colours, here recognised by the script's first line.
        viewer.files.click(&tree.join("run"));
        settle();
        settle();
        assert!(viewer.is_paged() && viewer.edit.is_enabled());
        wait_for_pages(&viewer, |count| count == 1);
        assert!(!viewer.pages.is_blank(0));
        for dark in [false, true] {
            let html = highlight::html(script, &opened(), dark);
            assert!(html.matches("color:#").count() >= 4, "{html}");
            let mut plain = html;
            while let (Some(start), Some(end)) = (plain.find('<'), plain.find('>')) {
                plain.replace_range(start..=end, "");
            }
            assert_eq!(plain, render::escape(script));
        }
        screenshot(&viewer.window, "script");
        run("edit");
        append("# end\n");
        settle();
        screenshot(&viewer.window, "code");
        run("save");
        let saved = tree.join("run");
        let expected = format!("{script}# end\n");
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), expected);
        // The file stays executable.
        let permissions = std::fs::metadata(&saved).unwrap().permissions();
        let mode = std::os::unix::fs::PermissionsExt::mode(&permissions);
        assert_eq!(mode & 0o777, 0o755);
        let start = std::time::Instant::now();
        let large = script.repeat(highlight::MAX_LENGTH / script.len());
        highlight::html(&large, &saved, false);
        println!("Coloured {} bytes in {:?}", large.len(), start.elapsed());
        viewer.open(&path);
        settle();
        assert!(viewer.is_paged() && viewer.edit.is_enabled());

        // Files that cannot be saved faithfully are only shown.
        std::fs::write(&path, b"caf\xe9").unwrap();
        run("edit");
        run("reload");
        assert!(!viewer.is_editing() && !viewer.edit.is_enabled());

        // Closing the window frees everything, even with pages on their way.
        run("close");
        let gone = Rc::downgrade(&viewer);
        drop(viewer);
        settle();
        assert!(gone.upgrade().is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    // GTK only works on one thread, so run each of these tests on its own.
    #[test]
    #[ignore = "needs a display"]
    fn follows_links_and_goes_back() {
        let (viewer, tree) = start("links");
        let run = |name: &str| viewer.window.lookup_action(name).unwrap().activate(None);
        let buffer = || {
            let scroller = viewer.editor.widget().clone();
            let view = scroller.downcast::<gtk::Bin>().unwrap().child().unwrap();
            view.downcast::<gtk::TextView>().unwrap().buffer().unwrap()
        };
        let append = |text: &str| buffer().insert(&mut buffer().end_iter(), text);
        let opened = || viewer.path.borrow().clone().unwrap();
        std::fs::create_dir_all(tree.join("Sub")).unwrap();
        std::fs::write(tree.join("b.md"), "# b.md").unwrap();
        std::fs::write(tree.join("run"), "#!/bin/bash\necho done\n").unwrap();
        assert!(!viewer.back.is_enabled() && !viewer.forward.is_enabled());

        // Links on the pages.
        let docs = tree.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let filler = "Some text.\n\n".repeat(150);
        let contents = "1. [Part `two`](two%20b.md#far-żółw)\n2. [Script](../run)\n\
                        3. [Folder](../Sub)\n4. ([Below](#below)),[x](y)\n\n";
        let first = docs.join("contents.md");
        let second = docs.join("two b.md");
        std::fs::write(&first, format!("{contents}{filler}## Below\n\n{filler}")).unwrap();
        std::fs::write(&second, format!("{filler}## Far żółw\n\n{filler}")).unwrap();
        let open_first = || {
            viewer.open(&first);
            wait_for_pages(&viewer, |count| count > 1);
            assert_eq!(viewer.pages.state().2, 0.0);
            assert!(viewer.pages.missing_links().is_empty());
        };
        open_first();
        viewer.pages.click_link("#below");
        settle();
        assert!(opened() == first && viewer.pages.state().2 > 1000.0);
        viewer.open(&tree.join("b.md"));
        wait_for_pages(&viewer, |count| count == 1);
        open_first();
        viewer
            .pages
            .click_link("two%20b.md#far-%C5%BC%C3%B3%C5%82w");
        settle();
        wait_for_pages(&viewer, |count| count > 1);
        assert!(opened() == second && viewer.pages.state().2 > 1000.0);
        assert_eq!(viewer.files.selected(), Some(second.clone()));
        screenshot(&viewer.window, "links");
        open_first();
        viewer.pages.click_link("../run");
        settle();
        assert_eq!(opened(), tree.join("run"));
        open_first();
        viewer.pages.click_link("../Sub");
        settle();
        assert_eq!(viewer.files.root(), Some(tree.join("Sub")));

        // Selecting text on the pages.
        use gtk::gdk::EventType;
        let clipboard = || {
            run("copy");
            let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
            clipboard
                .wait_for_text()
                .map(String::from)
                .unwrap_or_default()
        };
        std::fs::write(
            tree.join("text.md"),
            format!(
                "# Title here\n\nSome words with a [link](b.md) in them.\n\n\
                 - First\n- Second\n\n```\nif x {{\n    indented\n}}\n```\n\n{filler}The end.\n"
            ),
        )
        .unwrap();
        viewer.open(&tree.join("text.md"));
        wait_for_pages(&viewer, |count| count > 1);
        run("select-all");
        let text = clipboard();
        println!("SELECTED {:?}", &text[..150]);
        assert!(text.starts_with("Title here\n"), "{text}");
        assert!(text.contains("Some words with a link in them."), "{text}");
        assert!(text.trim_end().ends_with("The end."), "{text}");
        assert_eq!(text.matches("Some text.").count(), 150);
        settle();
        screenshot(&viewer.window, "select-all");
        // A click clears the selection, and copying keeps the old text.
        viewer.pages.send(EventType::ButtonPress, 0, (5.0, 5.0));
        viewer.pages.send(EventType::ButtonRelease, 0, (5.0, 5.0));
        assert_eq!(viewer.pages.selected_text(), "");
        assert_eq!(clipboard(), text);
        // Dragging across two pages, forward and backward.
        let (top, below) = ((0, (0.0, 0.0)), (1, (300.0, 200.0)));
        for (from, to) in [(top, below), (below, top)] {
            viewer.pages.send(EventType::ButtonPress, from.0, from.1);
            // The pointer has to be inside the window.
            viewer.pages.scroll_to_place((1, -0.2));
            settle();
            viewer.pages.send(EventType::MotionNotify, to.0, to.1);
            viewer.pages.send(EventType::ButtonRelease, to.0, to.1);
            let selected = viewer.pages.selected_text();
            assert!(!selected.contains("The end."));
            assert!(selected.matches("Some text.").count() > 5, "{selected}");
        }
        settle();
        screenshot(&viewer.window, "select-drag");
        viewer.pages.scroll_to_top();
        settle();
        // Holding the pointer below the window scrolls.
        viewer.pages.send(EventType::ButtonPress, 0, (0.0, 0.0));
        viewer
            .pages
            .send(EventType::MotionNotify, 0, (300.0, 850.0));
        settle();
        assert!(viewer.pages.state().2 > 300.0);
        viewer
            .pages
            .send(EventType::ButtonRelease, 0, (300.0, 850.0));
        let stopped = viewer.pages.state().2;
        settle();
        assert_eq!(viewer.pages.state().2, stopped);
        assert!(viewer.pages.selected_text().starts_with("Title here\n"));
        // Double and triple clicks, here on a link, which is not followed.
        viewer.pages.scroll_to_top();
        settle();
        let link = viewer.pages.link_position("b.md");
        for (kind, expected) in [
            (EventType::DoubleButtonPress, "link"),
            (
                EventType::TripleButtonPress,
                "Some words with a link in them.",
            ),
        ] {
            viewer.pages.send(kind, link.0, link.1);
            viewer.pages.send(EventType::ButtonRelease, link.0, link.1);
            settle();
            assert_eq!(clipboard().trim(), expected);
            assert_eq!(opened(), tree.join("text.md"));
        }
        screenshot(&viewer.window, "select-line");
        // The other views copy too.
        viewer.set_paged(false);
        settle();
        run("select-all");
        run("copy");
        settle();
        assert!(clipboard().contains("if x {\n    indented\n}"));
        run("edit");
        run("select-all");
        assert!(clipboard().starts_with("# Title here\n"));
        run("edit");
        viewer.set_paged(true);

        // Back and forward, on the pages.
        let is_at = |path: &Path, y: f64| {
            wait_for_pages(&viewer, |count| count > 0);
            let state = viewer.pages.state();
            assert!(
                opened() == path && (state.2 - y).abs() < 2.0,
                "{state:?} {y}"
            );
        };
        open_first();
        viewer.pages.click_link("#below");
        settle();
        let below = viewer.pages.state().2;
        viewer.pages.click(1);
        settle();
        let page = viewer.pages.state().2;
        // Picking the same page again is not a new place.
        viewer.pages.click(1);
        settle();
        viewer
            .pages
            .click_link("two%20b.md#far-%C5%BC%C3%B3%C5%82w");
        settle();
        wait_for_pages(&viewer, |count| count > 1);
        let far = viewer.pages.state().2;
        assert!(viewer.back.is_enabled() && !viewer.forward.is_enabled());
        run("back");
        is_at(&first, page);
        assert_eq!(viewer.files.selected(), Some(first.clone()));
        run("back");
        is_at(&first, below);
        run("back");
        is_at(&first, 0.0);
        run("forward");
        is_at(&first, below);
        run("forward");
        run("forward");
        is_at(&second, far);
        assert!(viewer.back.is_enabled() && !viewer.forward.is_enabled());
        screenshot(&viewer.window, "history");
        // Without waiting for the pages in between.
        run("back");
        run("back");
        run("forward");
        run("forward");
        is_at(&second, far);
        run("back");
        is_at(&first, page);
        // Unsaved changes can be kept.
        run("edit");
        append("more");
        let asked = answer(gtk::ResponseType::Cancel);
        run("forward");
        assert!(asked.get() && viewer.is_editing() && opened() == first);
        let asked = answer(gtk::ResponseType::No);
        run("forward");
        assert!(asked.get());
        is_at(&second, far);
        // A file that is gone does not get in the way.
        run("back");
        is_at(&first, page);
        std::fs::remove_file(&second).unwrap();
        let closed = answer(gtk::ResponseType::Close);
        run("forward");
        settle();
        assert!(closed.get() && opened() == first && !viewer.forward.is_enabled());

        // The same in the web view, which also ignores scripts.
        let web = docs.join("web.md");
        let script = "<img src='data:x' onerror='document.title=1'>\
                      <script>document.title=1</script>";
        let link = "# [Below, a rather long link](#below)";
        let contents = format!("{link}\n\n{filler}{script}\n\n## Below\n\n{filler}");
        std::fs::write(&web, contents).unwrap();
        let position = || {
            let position = viewer.web.position();
            settle();
            position.get().unwrap()
        };
        run("pages");
        viewer.open(&web);
        settle();
        settle();
        assert_eq!(position(), 0.0);
        viewer.web.click(150.0, 60.0);
        settle();
        let below = position();
        assert!(below > 0.3, "{below}");
        assert_ne!(viewer.web.title().as_deref(), Some("1"));
        run("back");
        assert_eq!(position(), 0.0);
        run("forward");
        assert!((position() - below).abs() < 0.01);
        viewer.open(&tree.join("b.md"));
        settle();
        run("back");
        settle();
        assert!(opened() == web && (position() - below).abs() < 0.01);
        assert!(!viewer.is_paged());
        screenshot(&viewer.window, "web");
        // Going back from a picked page shows the web view again.
        viewer.pages.click(0);
        settle();
        assert!(viewer.is_paged());
        run("back");
        assert!(!viewer.is_paged() && (position() - below).abs() < 0.01);
        // Leaving documents before they have loaded.
        viewer.open(&tree.join("b.md"));
        for direction in ["back", "forward", "back", "forward", "back"] {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(30);
            while std::time::Instant::now() < until {
                gtk::main_iteration_do(false);
            }
            run(direction);
        }
        settle();
        assert!(opened() == web && (position() - below).abs() < 0.01);

        std::fs::remove_dir_all(&tree).unwrap();
    }

    #[test]
    #[ignore = "needs a display"]
    fn finds_and_replaces() {
        use gtk::gdk::{self, keys::constants as key};
        let (viewer, folder) = start("find");
        let run = |name: &str| viewer.window.lookup_action(name).unwrap().activate(None);
        let bar = &viewer.find_bar;
        let press = |widget: &gtk::Entry, key: gdk::keys::Key, state: gdk::ModifierType| {
            let mut event = gdk::Event::new(gdk::EventType::KeyPress);
            // SAFETY: this type of event is a GdkEventKey, and it takes over
            // the reference to the window.
            unsafe {
                use gtk::glib::translate::*;
                let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none_mut().0;
                let raw: *mut gdk::ffi::GdkEventKey = raw.cast();
                (*raw).window = widget.window().unwrap().to_glib_full();
                (*raw).keyval = *key;
                (*raw).state = state.bits();
            }
            widget.event(&event);
            settle();
        };
        let none = gdk::ModifierType::empty();
        let (shift, alt) = (gdk::ModifierType::SHIFT_MASK, gdk::ModifierType::MOD1_MASK);
        let control = gdk::ModifierType::CONTROL_MASK;
        let (entry, replacement) = bar.entries();
        // The entry waits a little before it reports a change.
        let find = |text: &str, options: &str| {
            bar.fill(text, options, "");
            settle();
            bar.status()
        };
        assert!(!viewer.find.is_enabled() && !viewer.replace.is_enabled());

        let filler = "Some text.\n\n".repeat(100);
        let contents = format!(
            "# Apple pie\n\nAn apple, pine**apple** and\nAPPLE [juice](x.md).\n\n{filler}\
             The last apple.\n\n```\napple_tart = 1\n```\n"
        );
        let path = folder.join("test.md");
        std::fs::write(&path, &contents).unwrap();
        viewer.open(&path);
        wait_for_pages(&viewer, |count| count > 1);

        // On the pages. Each view has the same text, apart from the markup.
        let check_options = |words: [&str; 2]| {
            // Where it starts depends on the match before.
            let find = |text: &str, options: &str| {
                let status = find(text, options);
                status.split(" of ").last().unwrap().to_owned()
            };
            find("", "");
            assert_eq!(find("apple", ""), "6");
            assert_eq!(find("apple", "c"), "4");
            assert_eq!(find("apple", "w"), words[0]);
            assert_eq!(find("apple", "cw"), words[1]);
            assert_eq!(find("a.ple", ""), "No results");
            assert_eq!(find("a.ple", "r"), "6");
            assert_eq!(find("a(ple", "r"), "Not valid");
            assert_eq!(find("^The last", "r"), "1");
            assert_eq!(find("", ""), "");
        };
        run("find");
        settle();
        assert!(bar.is_open() && !viewer.is_editing());
        check_options(["4", "2"]);
        // Words may be on different lines.
        assert_eq!(find("and apple juice", ""), "1 of 1");
        find("", "");
        viewer.pages.scroll_to_top();
        assert_eq!(find("apple", ""), "1 of 6");
        screenshot(&viewer.window, "find-pages");
        let y = || viewer.pages.state().2;
        assert_eq!(y(), 0.0);
        press(&entry, key::Return, none);
        assert_eq!(bar.status(), "2 of 6");
        press(&entry, key::Return, shift);
        press(&entry, key::Return, shift);
        assert_eq!(bar.status(), "6 of 6");
        assert!(y() > 1000.0);
        screenshot(&viewer.window, "find-pages-last");
        run("find-next");
        assert_eq!(bar.status(), "1 of 6");
        run("find-previous");
        press(&entry, key::c, alt);
        assert_eq!(bar.status(), "4 of 4");
        press(&entry, key::c, alt);
        // Copying in the field takes the field's text.
        run("select-all");
        run("copy");
        let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
        assert_eq!(clipboard.wait_for_text().unwrap(), "apple");
        // Reloading finds the same again.
        run("reload");
        settle();
        wait_for_pages(&viewer, |count| count > 1);
        assert_eq!(bar.status(), "6 results");
        press(&entry, key::Escape, none);
        run("find-next");
        settle();
        assert!(bar.is_open());

        // In the web view.
        viewer.set_paged(false);
        settle();
        check_options(["4", "2"]);
        assert_eq!(find("and apple juice", ""), "1 of 1");
        find("", "");
        viewer.web.scroll_to(Rc::new(Cell::new(Some(0.0))));
        settle();
        assert_eq!(find("apple", ""), "1 of 6");
        let position = || {
            let position = viewer.web.position();
            settle();
            position.get().unwrap()
        };
        assert_eq!(position(), 0.0);
        screenshot(&viewer.window, "find-web");
        press(&entry, key::Return, shift);
        assert_eq!(bar.status(), "6 of 6");
        assert!(position() > 0.3);
        screenshot(&viewer.window, "find-web-last");
        press(&entry, key::Return, none);
        press(&entry, key::Return, none);
        assert_eq!(bar.status(), "2 of 6");
        // Quotes and backslashes reach the page unharmed.
        assert_eq!(find("\"'\\`${x}</script>", ""), "No results");
        assert_eq!(find(r"\bapple\s\w+", "r"), "1 of 2");

        // In the editor.
        run("replace");
        settle();
        assert!(viewer.is_editing() && bar.is_replacing());
        // The asterisks separate words here.
        check_options(["5", "3"]);
        let text = || viewer.editor.text();
        let view = viewer.editor.widget().clone().downcast::<gtk::Bin>();
        let view = view.unwrap().child().unwrap();
        let buffer = view.downcast_ref::<gtk::TextView>().unwrap().buffer();
        let buffer = buffer.unwrap();
        buffer.place_cursor(&buffer.start_iter());
        bar.fill("apple", "cp", "pear");
        settle();
        assert_eq!(bar.status(), "1 of 4");
        assert_eq!(viewer.editor.selected_text(), "apple");
        screenshot(&viewer.window, "find-editor");
        press(&replacement, key::Return, none);
        assert!(text().contains("An pear, pine**apple**"));
        assert_eq!(bar.status(), "1 of 3");
        press(&entry, key::c, alt);
        press(&replacement, key::Return, control | alt);
        assert_eq!(bar.status(), "5 replaced");
        assert!(buffer.cursor_position() < 40);
        assert!(text().starts_with("# Pear pie\n\nAn pear, pine**pear** and\nPEAR ["));
        assert!(text().ends_with("The last pear.\n\n```\npear_tart = 1\n```\n"));
        assert_eq!(text().matches("Some text.").count(), 100);
        // Replacing everything is one step to undo.
        view.emit_by_name::<()>("undo", &[]);
        settle();
        assert_eq!(text().matches("pear").count(), 1);
        bar.fill(r"(\w+)\.$", "r", r"$1!");
        settle();
        press(&replacement, key::Return, control | alt);
        assert_eq!(bar.status(), "101 replaced");
        assert!(text().contains("Some text!\n") && text().contains("The last apple!\n"));
        // The results follow the text.
        let status = find("apple", "");
        assert!(status.ends_with(" of 5"), "{status}");
        buffer.insert(&mut buffer.end_iter(), "apple");
        settle();
        assert!(bar.status().ends_with("6"), "{}", bar.status());

        // The preview has the new text, and no fields for replacing.
        viewer.set_paged(true);
        viewer.set_editing(false);
        settle();
        wait_for_pages(&viewer, |count| count > 1);
        assert!(!bar.is_replacing());
        assert_eq!(bar.status(), "6 results");
        press(&entry, key::Return, none);
        assert_eq!(bar.status(), "4 of 6");
        // Ctrl+F starts with the selected text.
        run("select-all");
        viewer.pages.focus();
        viewer.handle_find(Request::Close);
        assert!(!bar.is_open());
        run("edit");
        buffer.select_range(&buffer.start_iter(), &buffer.iter_at_offset(7));
        run("find");
        settle();
        assert_eq!(entry.text(), "# Apple");
        assert_eq!(bar.status(), "1 of 1");

        // A large document stays quick.
        let start = std::time::Instant::now();
        buffer.set_text(&"apple and more words\n".repeat(20_000));
        let took = start.elapsed();
        let start = std::time::Instant::now();
        bar.fill("apple", "", "pear");
        viewer.search(Step::Here);
        println!("LARGE loaded {took:?}, found {:?}", start.elapsed());
        assert_eq!(bar.status(), "1 of 10000+");
        let start = std::time::Instant::now();
        viewer.handle_find(Request::ReplaceAll);
        println!("LARGE replaced {:?}", start.elapsed());
        assert_eq!(bar.status(), "20000 replaced");
        let asked = answer(gtk::ResponseType::No);
        viewer.window.close();
        settle();
        assert!(asked.get());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
