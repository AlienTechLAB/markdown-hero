mod change_bar;
mod diagram;
mod editor;
mod files;
mod find;
mod find_bar;
mod find_files;
mod format_bar;
mod formatted;
mod highlight;
mod history;
mod links;
mod pages;
mod pdf;
mod pictures;
mod render;
mod search_panel;
mod selection;
mod source;
mod status_bar;
mod theme;
mod webkit;

use change_bar::ChangeBar;
use editor::Editor;
use files::Files;
use find::{Query, Step};
use find_bar::{FindBar, Request};
use find_files::Hit;
use format_bar::{Format, FormatBar};
use gtk::prelude::*;
use gtk::{gdk_pixbuf, gio, glib};
use history::{Direction, Entry, History};
use links::Links;
use pages::Pages;
use pictures::Pictures;
use search_panel::SearchPanel;
use source::LineEnding;
use status_bar::StatusBar;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use webkit::{Position, WebView};

const APP_ID: &str = "local.MarkdownHero";
const APP_NAME: &str = "Markdown Hero";
/// The sizes offered in the zoom list, in percent.
const ZOOM_LEVELS: [i32; 9] = [50, 75, 100, 125, 150, 200, 300, 400, 500];
/// The largest text file to open, in bytes. Laying out more takes too long.
const MAX_TEXT_SIZE: usize = 5_000_000;
const SIDEBAR_WIDTH: i32 = 220;
/// The answer of the button that opens a folder. GTK handles its own accepting
/// answers, such as Apply, by going into the selected folder instead.
const OPEN_FOLDER: gtk::ResponseType = gtk::ResponseType::Other(1);
/// How many files to name when asking about unsaved changes.
const MAX_NAMES: usize = 10;
// Tabs in the side panel.
const FILES_TAB: u32 = 0;
const PAGES_TAB: u32 = 1;
const SEARCH_TAB: u32 = 2;

fn main() -> glib::ExitCode {
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_OPEN);
    app.connect_startup(|app| {
        theme::set_up(app, theme::settings_file());
        for (action, keys) in [
            ("win.back", &["<Alt>Left"][..]),
            ("win.forward", &["<Alt>Right"]),
            ("win.open", &["<Ctrl>o"]),
            ("win.open-folder", &["<Ctrl><Shift>o"]),
            ("win.save", &["<Ctrl>s"]),
            ("win.save-all", &["<Ctrl><Shift>s"]),
            ("win.undo", &["<Ctrl>z"]),
            ("win.redo", &["<Ctrl><Shift>z", "<Ctrl>y"]),
            ("win.copy", &["<Ctrl>c"]),
            ("win.select-all", &["<Ctrl>a"]),
            ("win.find", &["<Ctrl>f"]),
            ("win.replace", &["<Ctrl>h"]),
            ("win.find-next", &["F3"]),
            ("win.find-in-files", &["<Ctrl><Shift>f"]),
            ("win.find-previous", &["<Shift>F3"]),
            ("win.edit", &["<Ctrl>e"]),
            ("win.source", &["<Ctrl><Shift>e"]),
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
    /// Editing the formatted text in the web view.
    Formatted,
    Pages,
    Web,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Preview,
    Formatted,
    Source,
}

/// A file with unsaved changes that is not shown at the moment.
struct Unsaved {
    document: editor::Document,
    on_disk: Vec<u8>,
    line_ending: LineEnding,
}

struct Viewer {
    this: Weak<Self>,
    window: gtk::ApplicationWindow,
    header: gtk::HeaderBar,
    sidebar: gtk::Notebook,
    files: Rc<Files>,
    search_panel: Rc<SearchPanel>,
    /// A match in the file to go to once the pages have been laid out.
    waiting_hit: RefCell<Option<Hit>>,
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
    save_all: gio::SimpleAction,
    undo: gio::SimpleAction,
    redo: gio::SimpleAction,
    /// Whether the formatted text was last changed by undoing (`false`) or
    /// redoing (`true`), until that has been taken over.
    undone: Cell<Option<bool>>,
    unsaved: RefCell<BTreeMap<PathBuf, Unsaved>>,
    mode: Cell<Mode>,
    format_bar: Rc<FormatBar>,
    /// The document as it was when editing the formatted text began.
    formatted: RefCell<Option<formatted::Document>>,
    /// Whether that can be edited already.
    is_formatted_ready: Cell<bool>,
    /// Whether to look for changes to the formatted text shortly.
    is_sync_due: Cell<bool>,
    /// Edits the text of the file, rather than the formatted text.
    source: gio::SimpleAction,
    source_button: gtk::ToggleButton,
    /// Edits the document in the way that suits it best.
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
    /// Whether the web view still has to finish loading the preview. The pages
    /// of the one before are not wanted any more.
    is_rendering: Cell<bool>,
    path: RefCell<Option<PathBuf>>,
    /// The file's contents when last read or written.
    on_disk: RefCell<Vec<u8>>,
    /// Reports changes to the file for as long as it exists.
    monitor: RefCell<Option<gio::FileMonitor>>,
    is_check_due: Cell<bool>,
    change_bar: ChangeBar,
    pictures: Pictures,
    status_bar: StatusBar,
    /// Contents by another program that the user does not want to load.
    ignored: RefCell<Option<Vec<u8>>>,
    line_ending: Cell<LineEnding>,
    links: RefCell<Rc<Links>>,
    /// The ID of the element to scroll to once the preview is ready.
    fragment: RefCell<Option<String>>,
    /// The position to give the web view when it is next rendered.
    scroll: RefCell<Option<Position>>,
    history: History,
    /// Whether the preview has to be rendered again before it is shown.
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

        let modes = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        modes.style_context().add_class("linked");
        let [_, source_button] = [
            (
                "document-edit-symbolic",
                "win.edit",
                "Edit the document (Ctrl+E)",
            ),
            (
                "format-text-plaintext-symbolic",
                "win.source",
                "Edit the raw Markdown text (Ctrl+Shift+E)",
            ),
        ]
        .map(|(icon, action, tooltip)| {
            let button = gtk::ToggleButton::new();
            button.set_image(Some(&gtk::Image::from_icon_name(
                Some(icon),
                gtk::IconSize::Button,
            )));
            button.set_tooltip_text(Some(tooltip));
            button.set_action_name(Some(action));
            modes.add(&button);
            button
        });

        let history = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        history.style_context().add_class("linked");
        for (icon, action, tooltip) in [
            ("edit-undo-symbolic", "win.undo", "Undo (Ctrl+Z)"),
            ("edit-redo-symbolic", "win.redo", "Redo (Ctrl+Shift+Z)"),
        ] {
            let button = gtk::Button::from_icon_name(Some(icon), gtk::IconSize::Button);
            button.set_tooltip_text(Some(tooltip));
            // The text keeps the cursor.
            button.set_focus_on_click(false);
            button.set_action_name(Some(action));
            history.add(&button);
        }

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
        header.pack_start(&modes);
        header.pack_start(&history);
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

        let (opener, revealer) = (created.clone(), created.clone());
        let (renamer, hoverer) = (created.clone(), created.clone());
        let files = Files::new(
            move |path| {
                let viewer = opener.borrow().upgrade();
                if let Some(viewer) = viewer {
                    viewer.open_picked(path);
                }
            },
            move |path| {
                let viewer = revealer.borrow().upgrade();
                if let Some(viewer) = viewer {
                    viewer.reveal(path);
                }
            },
            move |path, name| {
                let viewer = renamer.borrow().upgrade();
                if let Some(viewer) = viewer {
                    viewer.rename(path, name);
                }
            },
            move |path| {
                let viewer = hoverer.borrow().upgrade();
                if let Some(viewer) = viewer {
                    viewer.status_bar.set_path(path);
                }
            },
        );
        let (viewer, other) = (created.clone(), created.clone());
        let search_panel = SearchPanel::new(
            move |path, hit| {
                let viewer = viewer.borrow().upgrade();
                if let Some(viewer) = viewer {
                    viewer.open_hit(path, hit);
                }
            },
            move || {
                let viewer = other.borrow().upgrade();
                viewer.map_or_else(HashMap::new, |viewer| viewer.unsaved_texts())
            },
        );
        let sidebar = gtk::Notebook::new();
        sidebar.set_show_border(false);
        // Lets the panel be narrower than all tabs together.
        sidebar.set_scrollable(true);
        for (widget, title) in [
            (files.widget(), "Files"),
            (pages.thumbnails(), "Pages"),
            (search_panel.widget(), "Search"),
        ] {
            sidebar.append_page(widget, Some(&gtk::Label::new(Some(title))));
            sidebar.child_set_property(widget, "tab-expand", &true.to_value());
        }
        let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
        // Shows that the panel can be resized, see the style sheet in pages.rs.
        paned.set_wide_handle(true);
        paned.style_context().add_class("split");
        paned.pack1(&sidebar, false, false);
        let viewer = created.clone();
        let find_bar = FindBar::new(move |request| {
            let viewer = viewer.borrow().upgrade();
            if let Some(viewer) = viewer {
                viewer.handle_find(request);
            }
        });
        let document = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let viewer = created.clone();
        let format_bar = FormatBar::new(move |format| {
            let viewer = viewer.borrow().upgrade();
            if let Some(viewer) = viewer {
                viewer.apply(format);
            }
        });
        let viewer = created.clone();
        let change_bar = ChangeBar::new(move |reload| {
            let viewer = viewer.borrow().upgrade();
            if let Some(viewer) = viewer {
                viewer.answer_change(reload);
            }
        });
        document.add(change_bar.widget());
        let viewer = created.clone();
        let pictures = Pictures::new(move || {
            let viewer = viewer.borrow().upgrade();
            if let Some(viewer) = viewer {
                viewer.check_disk_soon();
            }
        });
        document.add(find_bar.widget());
        document.add(format_bar.widget());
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
        // The default size is what the window returns to when it is unmaximized.
        window.maximize();
        window.set_icon(icon(128).as_ref());
        window.set_titlebar(Some(&header));
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.add(&gtk::MenuBar::from_model(&menu()));
        content.pack_start(&paned, true, true, 0);
        let status_bar = StatusBar::new(pages.number_label());
        content.add(status_bar.widget());
        window.add(&content);

        let viewer = Rc::new_cyclic(|this| Self {
            this: this.clone(),
            window,
            header,
            sidebar,
            files,
            search_panel,
            waiting_hit: RefCell::default(),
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
            save_all: gio::SimpleAction::new("save-all", None),
            undo: gio::SimpleAction::new("undo", None),
            redo: gio::SimpleAction::new("redo", None),
            undone: Cell::default(),
            unsaved: RefCell::default(),
            mode: Cell::new(Mode::Preview),
            format_bar,
            formatted: RefCell::default(),
            is_formatted_ready: Cell::default(),
            is_sync_due: Cell::default(),
            source_button,
            source: gio::SimpleAction::new_stateful("source", None, &false.to_variant()),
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
            is_rendering: Cell::default(),
            path: RefCell::new(None),
            on_disk: RefCell::default(),
            monitor: RefCell::default(),
            is_check_due: Cell::default(),
            change_bar,
            pictures,
            status_bar,
            ignored: RefCell::default(),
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
                viewer.is_rendering.set(false);
                if viewer.mode.get() == Mode::Formatted {
                    viewer.start_formatted();
                } else {
                    viewer.lay_out_pages();
                }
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
        viewer
            .web
            .widget()
            .connect_button_release_event(move |_, _| {
                if let Some(viewer) = weak.upgrade() {
                    viewer.sync_soon();
                }
                glib::Propagation::Proceed
            });
        let weak = Rc::downgrade(&viewer);
        viewer.window.connect_key_press_event(move |_, event| {
            if weak.upgrade().is_some_and(|v| v.press_formatted(event)) {
                return glib::Propagation::Stop;
            }
            if event.keyval() == gtk::gdk::keys::constants::Escape
                && let Some(viewer) = weak.upgrade()
                && viewer.find_bar.is_open()
                && !viewer.files.is_renaming()
            {
                viewer.handle_find(Request::Close);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&viewer);
        viewer.editor.connect_state_changed(move || {
            if let Some(viewer) = weak.upgrade() {
                viewer.update_modified();
            }
        });
        // Not every file system reports changes, so look when coming back, too.
        let weak = Rc::downgrade(&viewer);
        viewer.window.connect_is_active_notify(move |window| {
            if window.is_active()
                && let Some(viewer) = weak.upgrade()
            {
                viewer.check_disk_soon();
            }
        });
        let weak = Rc::downgrade(&viewer);
        viewer.window.connect_delete_event(move |_, _| {
            if weak.upgrade().is_none_or(|v| v.confirm_close()) {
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
        for action in [&self.save, &self.save_all, &self.undo, &self.redo] {
            action.set_enabled(false);
        }
        self.edit.set_enabled(false);
        self.source.set_enabled(false);
        self.paged.set_enabled(false);
        self.add_action(&self.print, |v| v.print());
        self.add_action(&self.reload, |v| v.reload());
        self.add_action(&self.save, |v| {
            v.save();
        });
        self.add_action(&self.save_all, |v| {
            v.save_all();
        });
        self.add_action(&self.undo, |v| v.undo(false));
        self.add_action(&self.redo, |v| v.undo(true));
        self.add_action(&self.edit, |v| {
            let mode = v.best_mode();
            v.set_mode(if v.mode.get() == mode {
                Mode::Preview
            } else {
                mode
            });
        });
        self.add_action(&self.source, |v| {
            v.set_editing(v.mode.get() != Mode::Source)
        });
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
            ("find-in-files", |v| v.find_in_files()),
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
        if self.mode.get() == Mode::Formatted {
            View::Formatted
        } else if self.is_editing() {
            View::Editor
        } else if self.is_paged() && !self.is_image() {
            View::Pages
        } else {
            View::Web
        }
    }

    /// Makes the page for editing the formatted text editable.
    fn start_formatted(&self) {
        let Some((id, script)) = self
            .formatted
            .borrow()
            .as_ref()
            .map(|document| (document.id(), document.start_script()))
        else {
            return;
        };
        let weak = self.this.clone();
        self.web.read(&script, move |records| {
            let Some(viewer) = weak.upgrade() else {
                return;
            };
            let formatted = viewer.formatted.borrow();
            // Another page may still have been there.
            let (Some(document), Some(records)) = (&*formatted, records) else {
                return;
            };
            if document.id() != id {
                return;
            }
            let locked = document.locked(&records);
            viewer.web.run(&format!(
                "for (const block of {locked:?}) {{
                    const element = document.querySelector(`[data-block='${{block}}']`);
                    element.contentEditable = false;
                    element.title = 'Edit this part in the source (Ctrl+Shift+E)';
                }}
                document.body.focus();"
            ));
            viewer.is_formatted_ready.set(true);
            drop(formatted);
            viewer.show_formats();
        });
    }

    /// Takes over changes to the formatted text. Returns whether that worked,
    /// or was not needed.
    fn sync(&self) -> bool {
        let Some((id, script)) = self.changes() else {
            return true;
        };
        let result = Rc::new(RefCell::new(None));
        let answer = result.clone();
        self.web.read(&script, move |records| {
            answer.replace(Some(records));
        });
        // Saving and closing cannot go on without the answer.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while result.borrow().is_none() && std::time::Instant::now() < until {
            if !gtk::events_pending() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            gtk::main_iteration_do(false);
        }
        let records = result.take().flatten();
        self.take_over(id, records.as_deref())
    }

    /// The formatted document and the script that returns its changes, if it is
    /// being edited.
    fn changes(&self) -> Option<(u32, String)> {
        let formatted = self.formatted.borrow();
        let document = formatted
            .as_ref()
            .filter(|_| self.is_formatted_ready.get())?;
        Some((document.id(), document.read_script()))
    }

    /// Takes over what the script returned, unless another document has been
    /// opened since.
    fn take_over(&self, id: u32, records: Option<&str>) -> bool {
        let text = match (&*self.formatted.borrow(), records) {
            (Some(document), Some(records)) if document.id() == id => document.assemble(records),
            _ => return false,
        };
        let undone = self.undone.take();
        if !undone.is_some_and(|redo| self.editor.undo_to(&text, redo)) {
            self.editor.change(&text);
        }
        if self.editor.is_modified()
            && source::encode(&text, self.line_ending.get()) == *self.on_disk.borrow()
        {
            self.editor.set_unmodified();
        }
        true
    }

    /// Undoes the last change to the text in any view, or redoes it.
    fn undo(&self, redo: bool) {
        if self.mode.get() != Mode::Formatted {
            self.editor.undo(redo);
            if self.mode.get() == Mode::Preview {
                self.set_mode(Mode::Preview);
            }
            return;
        }
        let Some((id, _)) = self.changes() else {
            return;
        };
        let (name, command) = if redo {
            ("redo", c"Redo")
        } else {
            ("undo", c"Undo")
        };
        let weak = self.this.clone();
        let script = format!("document.queryCommandEnabled('{name}') + ''");
        self.web.read(&script, move |is_enabled| {
            let Some(viewer) = weak.upgrade() else {
                return;
            };
            if viewer.changes().is_none_or(|(now, _)| now != id) {
                return;
            }
            if is_enabled.as_deref() == Some("true") {
                viewer.web.execute(command);
                viewer.undone.set(Some(redo));
                viewer.sync_soon();
            } else if viewer.sync() && viewer.editor.can_undo(redo) {
                // The page only knows about changes since it was loaded.
                viewer.editor.undo(redo);
                viewer.is_formatted_ready.set(false);
                viewer.show_formatted(Mode::Formatted);
            }
        });
    }

    /// Looks for changes to the formatted text a little later.
    fn sync_soon(&self) {
        if self.mode.get() != Mode::Formatted || self.is_sync_due.replace(true) {
            return;
        }
        let weak = self.this.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            if let Some(viewer) = weak.upgrade()
                && viewer.is_sync_due.take()
                && let Some((id, script)) = viewer.changes()
            {
                viewer.show_formats();
                let weak = viewer.this.clone();
                viewer.web.read(&script, move |records| {
                    if let Some(viewer) = weak.upgrade() {
                        viewer.take_over(id, records.as_deref());
                    }
                });
            }
        });
    }

    /// Shows the formats at the cursor in the bar.
    fn show_formats(&self) {
        let bar = self.format_bar.clone();
        self.web.read(FORMATS, move |formats| {
            if let Some(formats) = formats {
                bar.show(&formats);
            }
        });
    }

    fn apply(&self, format: Format) {
        if !self.is_formatted_ready.get() {
            return;
        }
        let web = &self.web;
        match format {
            Format::Block(tag) => {
                // Lists have their own paragraphs.
                web.run(&format!(
                    "(() => {{
                        const at = getSelection().anchorNode;
                        const list = (at?.nodeType === 1 ? at : at?.parentElement)?.closest('ul, ol');
                        if (list) document.execCommand(list.nodeName === 'UL'
                            ? 'insertUnorderedList' : 'insertOrderedList');
                        document.execCommand('outdent');
                        document.execCommand('formatBlock', false, '{tag}');
                    }})()"
                ));
            }
            Format::Bold => web.execute(c"Bold"),
            Format::Italic => web.execute(c"Italic"),
            Format::Strikethrough => web.execute(c"Strikethrough"),
            Format::Code => web.run(CODE),
            Format::Link => self.edit_link(),
            Format::BulletList => web.execute(c"InsertUnorderedList"),
            Format::NumberedList => web.execute(c"InsertOrderedList"),
            Format::Indent | Format::Outdent => {
                let command = if format == Format::Indent {
                    "indent"
                } else {
                    "outdent"
                };
                web.run(&INDENT.replace("COMMAND", command));
            }
        }
        web.widget().grab_focus();
        self.sync_soon();
    }

    fn edit_link(&self) {
        let weak = self.this.clone();
        let script = "(() => {
            const at = getSelection().anchorNode;
            const link = (at?.nodeType === 1 ? at : at?.parentElement)?.closest('a');
            if (link) getSelection().selectAllChildren(link);
            return link?.getAttribute('href') ?? '';
        })()";
        self.web.read(script, move |address| {
            // The dialog has to wait until the web view is done with this.
            glib::idle_add_local_once(move || {
                let Some(viewer) = weak.upgrade() else {
                    return;
                };
                let current = address.unwrap_or_default();
                let address = format_bar::ask_address(&viewer.window, &current);
                if let Some(address) = address {
                    viewer.set_link(address.trim());
                } else {
                    viewer.show_formats();
                }
            });
        });
    }

    fn set_link(&self, address: &str) {
        let script = "(address => {
            const selection = getSelection();
            if (!address) document.execCommand('unlink');
            else if (!selection.isCollapsed) document.execCommand('createLink', false, address);
            else {
                const link = document.createElement('a');
                link.setAttribute('href', address);
                link.textContent = address;
                document.execCommand('insertHTML', false, link.outerHTML);
            }
        })";
        self.web
            .run(&format!("{script}({})", webkit::quote(address)));
        self.web.widget().grab_focus();
        self.sync_soon();
    }

    /// Handles a key while editing the formatted text. Returns whether it did.
    fn press_formatted(&self, event: &gtk::gdk::EventKey) -> bool {
        use gtk::gdk::{ModifierType as Modifiers, keys::constants as key};
        if self.view() != View::Formatted || !self.web.widget().has_focus() {
            return false;
        }
        // Any key may change the text.
        self.sync_soon();
        let modifiers = event.state()
            & (Modifiers::SHIFT_MASK | Modifiers::CONTROL_MASK | Modifiers::MOD1_MASK);
        let control = Modifiers::CONTROL_MASK;
        let format = match event.keyval() {
            key::Tab if modifiers.is_empty() => Format::Indent,
            key::ISO_Left_Tab | key::Tab if modifiers == Modifiers::SHIFT_MASK => Format::Outdent,
            keyval if modifiers == control || modifiers == control | Modifiers::SHIFT_MASK => {
                let is_shifted = modifiers != control;
                match keyval.to_lower().to_unicode() {
                    Some('z') => {
                        self.undo(is_shifted);
                        return true;
                    }
                    Some('y') if !is_shifted => {
                        self.undo(true);
                        return true;
                    }
                    Some('b') if !is_shifted => Format::Bold,
                    Some('i') if !is_shifted => Format::Italic,
                    Some('k') if !is_shifted => Format::Link,
                    // Formats from elsewhere would mostly be unwanted.
                    Some('v') => {
                        self.web.execute(c"PasteAsPlainText");
                        return true;
                    }
                    Some(digit @ '1'..='6') if !is_shifted => {
                        let tags = ["h1", "h2", "h3", "h4", "h5", "h6"];
                        Format::Block(tags[digit as usize - '1' as usize])
                    }
                    _ => return false,
                }
            }
            _ => return false,
        };
        self.apply(format);
        true
    }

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
            View::Web | View::Formatted => self.web.copy(),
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
            View::Web | View::Formatted => self.web.select_all(),
        }
    }

    /// The selected text, if it is suitable to search for.
    fn text_to_find(&self) -> Option<String> {
        let selected = match self.view() {
            _ if self.focused_entry().is_some() => String::new(),
            View::Editor => self.editor.selected_text(),
            View::Pages => self.pages.selected_text(),
            View::Web | View::Formatted => String::new(),
        };
        let selected = selected.trim_end_matches('\n');
        let is_usable = !selected.is_empty() && !selected.contains('\n');
        is_usable.then(|| selected.to_owned())
    }

    fn find_in_files(&self) {
        let selected = self.text_to_find();
        self.set_sidebar(true);
        self.sidebar.set_current_page(Some(SEARCH_TAB));
        self.search_panel.focus(selected.as_deref());
    }

    /// Goes to a match that was found by searching the folder.
    fn open_hit(&self, path: &Path, hit: &Hit) {
        let is_open = self.path.borrow().as_deref() == Some(path);
        if !is_open {
            self.open(path);
            // It may not have been possible to read it.
            if self.path.borrow().as_deref() != Some(path) {
                return;
            }
        }
        let (text, options) = self.search_panel.text();
        self.find_bar.show_search(&text, options);
        if self.is_editing() {
            self.edit_hit(hit);
        } else if self.view() == View::Formatted {
            self.show_hit(hit);
        } else if !is_open || self.is_laying_out.get() {
            self.waiting_hit.replace(Some(hit.clone()));
        } else {
            self.show_hit(hit);
        }
        self.search_panel.focus_results();
    }

    /// Goes to a match in the preview, or else in the editor.
    fn show_hit(&self, hit: &Hit) {
        let view = self.view();
        let Ok(Some(query)) = self.find_bar.query(view == View::Pages) else {
            return;
        };
        let search = self.search.get() + 1;
        self.search.set(search);
        if view == View::Pages {
            let mut found = None;
            self.jump(|| found = self.pages.find_hit(&query, hit));
            match found {
                Some(found) => self.find_bar.show_found(found),
                None => self.edit_hit(hit),
            }
            return;
        }
        let (weak, hit) = (self.this.clone(), hit.clone());
        self.web.find_hit(&query, &hit.clone(), move |found| {
            let viewer = weak.upgrade().filter(|v| v.search.get() == search);
            match (viewer, found) {
                (Some(viewer), Some(found)) => viewer.find_bar.show_found(found),
                (Some(viewer), None) => {
                    viewer.edit_hit(&hit);
                    viewer.search_panel.focus_results();
                }
                (None, _) => {}
            }
        });
    }

    /// Goes to a match in the editor, which also shows what the preview does
    /// not, such as the addresses of links.
    fn edit_hit(&self, hit: &Hit) {
        if !self.edit.is_enabled() {
            self.search(Step::Stay);
            return;
        }
        if !self.is_editing() {
            self.set_editing(true);
        }
        self.editor.select(&hit.range);
        self.search(Step::Here);
    }

    fn open_find(&self, replace: bool) {
        // Start with the selected text, as VS Code does.
        let selected = self.text_to_find();
        if replace {
            self.show_replace();
        }
        self.find_bar.open(selected.as_deref());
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
                    View::Web | View::Formatted => self.web.widget().grab_focus(),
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
            View::Web | View::Formatted => {
                let (latest, bar) = (self.search.clone(), self.find_bar.clone());
                self.web.find(&query, step, move |found| {
                    if latest.get() == search {
                        bar.show_found(found);
                    }
                });
            }
        }
    }

    /// Searches again shortly after a change in the editor.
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
        self.search_panel.set_root(self.files.root());
        self.sidebar.set_current_page(Some(FILES_TAB));
        self.set_sidebar(true);
        self.files.focus();
    }

    fn open_picked(&self, path: &Path) {
        if self.path.borrow().as_deref() != Some(path) {
            self.open(path);
        }
        // The old file may be the only one that could be read.
        match self.path.borrow().as_deref() {
            Some(path) => self.files.show(path),
            None => self.files.unselect(),
        }
        self.files.focus();
    }

    /// Shows a file or folder in the folder that it is in, in the file manager.
    fn reveal(&self, path: &Path) {
        let uri = gio::File::for_path(path).uri();
        let folder = gio::File::for_path(path.parent().unwrap_or(path)).uri();
        // Lets the file manager come to the front.
        let time = gtk::current_event_time();
        let token = gio::AppInfo::default_for_type("inode/directory", false)
            .zip(gtk::gdk::Display::default())
            .and_then(|(app, display)| {
                let context = display.app_launch_context()?;
                context.set_timestamp(time);
                context.startup_notify_id(&app, &[])
            });
        let this = self.this.clone();
        glib::MainContext::default().spawn_local(async move {
            let arguments = (vec![uri.as_str()], token.as_deref().unwrap_or_default());
            let show = async {
                let bus = gio::bus_get_future(gio::BusType::Session).await?;
                bus.call_future(
                    Some("org.freedesktop.FileManager1"),
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1",
                    "ShowItems",
                    Some(&arguments.to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    -1,
                )
                .await
            };
            // Not every file manager can select a file, but all open folders.
            if show.await.is_err()
                && let Some(viewer) = this.upgrade()
                && let Err(error) = gtk::show_uri_on_window(Some(&viewer.window), &folder, time)
            {
                viewer.show_error(&format!("Could not open {folder}: {error}"));
            }
        });
    }

    /// Gives a file or folder another name, or says why that is not possible.
    fn rename(&self, old: &Path, new_name: &str) {
        if name(old) == new_name {
            return;
        }
        let new = match self.try_rename(old, new_name) {
            Ok(new) => new,
            Err(problem) => {
                self.show_error(&format!("Could not rename {}: {problem}.", name(old)));
                return;
            }
        };
        // Everything that knows the old path has to follow.
        self.history.rename(old, &new);
        let unsaved = self.unsaved.take().into_iter();
        let unsaved =
            unsaved.map(|(path, file)| (files::renamed(&path, old, &new).unwrap_or(path), file));
        self.unsaved.replace(unsaved.collect());
        self.files.follow(old, &new);
        let current = self.path.borrow().clone();
        if let Some(before) = current
            && let Some(path) = files::renamed(&before, old, &new)
        {
            self.path.replace(Some(path.clone()));
            if before.extension() == path.extension() {
                self.watch(&path);
                self.show_folder(&path);
                // Links and pictures are relative to the file.
                self.stale.set(true);
                self.set_mode(self.mode.get());
            } else if self.load(&path) {
                // It may be another kind of file now.
                self.set_editing(false);
            }
        }
        self.update_modified();
        self.search_panel.start();
        // The rows may be new, so select the open file again.
        if let (Some(path), Some(root)) = (self.path.borrow().as_deref(), self.files.root())
            && path.starts_with(root)
        {
            self.files.show(path);
        }
        self.files.focus();
    }

    fn try_rename(&self, old: &Path, new_name: &str) -> Result<PathBuf, String> {
        if !self.sync() {
            return Err("could not read the changes to the open file".into());
        }
        // It might become a kind of file that cannot show the changes.
        if self.unsaved_files().iter().any(|path| path == old)
            && Path::new(new_name).extension() != old.extension()
        {
            return Err("save its changes before you change the extension".into());
        }
        // Changes to a file that is gone would get lost under its name.
        let new = old.with_file_name(new_name);
        let is_taken = |path: &PathBuf| path.starts_with(&new) && !path.starts_with(old);
        if new.file_name().is_some_and(|name| name == new_name)
            && !new.exists()
            && self.unsaved_files().iter().any(is_taken)
        {
            return Err(format!("there are unsaved changes to {new_name}"));
        }
        files::rename(old, new_name)
    }

    fn show_folder(&self, path: &Path) {
        let folder = path.parent().unwrap_or(Path::new(""));
        self.header.set_subtitle(Some(&folder.to_string_lossy()));
    }

    fn set_sidebar(&self, shown: bool) {
        self.show_sidebar.set_state(&shown.to_variant());
        self.sidebar.set_visible(shown);
    }

    /// Opens a file in the preview. Unsaved changes to the current one are
    /// kept for later.
    fn open(&self, path: &Path) {
        self.open_at(path, None);
    }

    /// Opens a file and scrolls to the element with an ID.
    fn open_at(&self, path: &Path, fragment: Option<&str>) {
        let from = self.here();
        if self.switch(path) {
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
            if !self.switch(&entry.path) {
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
        {
            self.reload_now(&path);
        }
    }

    /// Reads the file again, which loses unsaved changes.
    fn reload_now(&self, path: &Path) {
        if self.load(path) {
            // Stay in the editor, if that is still possible.
            let mode = self.mode.get();
            self.set_mode(if self.edit.is_enabled() {
                mode
            } else {
                Mode::Preview
            });
        }
    }

    /// Reports changes to the current file by other programs.
    fn watch(&self, path: &Path) {
        let monitor = gio::File::for_path(path)
            .monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            .ok();
        if let Some(monitor) = &monitor {
            let weak = self.this.clone();
            monitor.connect_changed(move |_, _, _, _| {
                if let Some(viewer) = weak.upgrade() {
                    viewer.check_disk_soon();
                }
            });
        }
        self.monitor.replace(monitor);
    }

    /// Checks the file after a moment, as it may still be being written.
    fn check_disk_soon(&self) {
        if self.is_check_due.replace(true) {
            return;
        }
        let weak = self.this.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            if let Some(viewer) = weak.upgrade() {
                viewer.is_check_due.set(false);
                viewer.check_disk();
            }
        });
    }

    /// Whether another program has changed the current file, unless the user
    /// does not want to know.
    fn is_changed_on_disk(&self, path: &Path) -> bool {
        // A missing file may be about to be replaced, and cannot be reloaded.
        std::fs::read(path).is_ok_and(|bytes| {
            bytes != *self.on_disk.borrow() && Some(&bytes) != self.ignored.borrow().as_ref()
        })
    }

    /// Offers to reload the file if another program has changed it, or else the
    /// pictures in it.
    fn check_disk(&self) {
        let Some(path) = self.path.borrow().clone() else {
            return;
        };
        if self.is_changed_on_disk(&path) {
            self.change_bar
                .show(&format!("{} has", name(&path)), self.editor.is_modified());
            return;
        }
        // The text of the file does not show pictures.
        let pictures = match self.mode.get() {
            Mode::Source => Vec::new(),
            _ => self.pictures.changed(),
        };
        match &pictures[..] {
            [] => self.change_bar.hide(),
            [picture] => {
                let what = format!("The picture {} has", name(picture));
                self.change_bar.show(&what, false);
            }
            _ => {
                let what = format!("{} pictures have", pictures.len());
                self.change_bar.show(&what, false);
            }
        }
    }

    fn answer_change(&self, reload: bool) {
        let Some(path) = self.path.borrow().clone() else {
            return;
        };
        let is_changed = self.is_changed_on_disk(&path);
        if !reload {
            if is_changed {
                self.ignored.replace(std::fs::read(&path).ok());
            } else {
                self.pictures.ignore();
            }
            self.check_disk();
            return;
        }
        if !is_changed {
            // Showing the text again also loads the pictures, and keeps unsaved
            // changes.
            self.stale.set(true);
            self.set_mode(self.mode.get());
            return;
        }
        // Do not lose something that was typed just now without a warning.
        let was_modified = self.editor.is_modified();
        if self.sync() && self.editor.is_modified() && !was_modified {
            self.check_disk();
            return;
        }
        self.reload_now(&path);
    }

    /// Changes to another file. Returns whether that worked.
    fn switch(&self, path: &Path) -> bool {
        if !self.sync() {
            self.show_error("Could not read the changes. Please try again.");
            return false;
        }
        let is_open = self.path.borrow().as_deref() == Some(path);
        // Opening a file again must not lose changes either.
        is_open && self.editor.is_modified() || self.load(path)
    }

    /// Reads a file into the editor, unless there are unsaved changes to it from
    /// before. Returns whether that worked.
    fn load(&self, path: &Path) -> bool {
        let kept = self.unsaved.borrow_mut().remove(path);
        let bytes = match std::fs::read(path) {
            _ if kept.is_some() => Vec::new(),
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
        let is_text = kept.is_some() || decoded.is_some();
        self.reload.set_enabled(true);
        self.formatted.take();
        self.is_formatted_ready.set(false);
        self.edit.set_enabled(is_text);
        self.source.set_enabled(is_text);
        // Other files only have one way of editing.
        self.source_button.set_visible(files::is_markdown(path));
        let previous = self.path.replace(Some(path.to_owned()));
        if previous.as_deref() != Some(path) {
            self.pages.clear();
            self.files.show(path);
            self.search_panel.set_root(self.files.root());
        }
        self.waiting_hit.take();
        if previous.is_none() {
            self.set_sidebar(true);
        }
        let was_modified = self.editor.is_modified();
        let (document, on_disk, line_ending) = match kept {
            Some(kept) => (
                self.editor.show(kept.document),
                kept.on_disk,
                kept.line_ending,
            ),
            None => {
                let (text, line_ending) = decoded.unwrap_or_default();
                (self.editor.load(&text, path), bytes, line_ending)
            }
        };
        let old = Unsaved {
            document,
            on_disk: self.on_disk.replace(on_disk),
            line_ending: self.line_ending.replace(line_ending),
        };
        if let Some(previous) = previous.filter(|previous| was_modified && previous != path) {
            self.unsaved.borrow_mut().insert(previous, old);
        }
        self.undone.take();
        self.ignored.take();
        self.pictures.clear();
        self.watch(path);
        self.stale.set(true);

        self.show_folder(path);
        self.update_modified();
        // Unsaved changes from before may be based on older contents.
        self.check_disk();
        true
    }

    /// Writes the text to its file. Returns whether that worked.
    fn save(&self) -> bool {
        let Some(path) = self.path.borrow().clone() else {
            return false;
        };
        if !self.sync() {
            self.show_error("Could not read the changes. Please try to save again.");
            return false;
        }
        let on_disk = self.on_disk.borrow().clone();
        let bytes = source::encode(&self.editor.text(), self.line_ending.get());
        if !self.write(&path, &on_disk, &bytes) {
            return false;
        }
        self.on_disk.replace(bytes);
        self.editor.set_unmodified();
        self.check_disk();
        self.search_panel.start();
        true
    }

    /// Saves all files with unsaved changes. Returns whether that worked.
    fn save_all(&self) -> bool {
        let mut is_done = self.sync();
        if self.editor.is_modified() || !is_done {
            is_done = self.save();
        }
        let paths: Vec<PathBuf> = self.unsaved.borrow().keys().cloned().collect();
        for path in paths {
            let (on_disk, bytes) = match self.unsaved.borrow().get(&path) {
                Some(unsaved) => (
                    unsaved.on_disk.clone(),
                    source::encode(&unsaved.document.text(), unsaved.line_ending),
                ),
                None => continue,
            };
            if self.write(&path, &on_disk, &bytes) {
                self.unsaved.borrow_mut().remove(&path);
            } else {
                is_done = false;
            }
        }
        self.update_modified();
        self.search_panel.start();
        is_done
    }

    /// Writes a file, unless another program has changed it and the user does
    /// not want to overwrite that. Returns whether it was written.
    fn write(&self, path: &Path, on_disk: &[u8], bytes: &[u8]) -> bool {
        // A missing file is simply written again.
        if std::fs::read(path).is_ok_and(|bytes| bytes != on_disk) && !self.confirm_overwrite(path)
        {
            return false;
        }
        // This replaces the file in one step, so a failure cannot truncate it.
        let result = gio::File::for_path(path).replace_contents(
            bytes,
            None,
            false,
            gio::FileCreateFlags::NONE,
            gio::Cancellable::NONE,
        );
        let is_written = result.is_ok();
        if let Err(error) = result {
            self.show_error(&format!("Could not save {}: {error}", path.display()));
        }
        is_written
    }

    fn unsaved_texts(&self) -> HashMap<PathBuf, String> {
        let unsaved = self.unsaved.borrow();
        let kept = unsaved
            .iter()
            .map(|(path, unsaved)| (path.clone(), unsaved.document.text()));
        let current = self.path.borrow().clone();
        let current = current.filter(|_| self.editor.is_modified());
        kept.chain(current.map(|path| (path, self.editor.text())))
            .collect()
    }

    fn unsaved_files(&self) -> Vec<PathBuf> {
        let current = self.path.borrow().clone();
        let current = current.filter(|_| self.editor.is_modified());
        let unsaved = self.unsaved.borrow();
        current.into_iter().chain(unsaved.keys().cloned()).collect()
    }

    fn is_editing(&self) -> bool {
        self.mode.get() == Mode::Source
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
        if self.path.borrow().is_none() || self.mode.get() == Mode::Formatted {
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
            "markdown-hero-{}-{}.pdf",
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
            if viewer.is_rendering.get() {
                // This starts again once it has been loaded.
                return;
            }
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
                        match viewer.waiting_hit.take() {
                            Some(hit) => viewer.show_hit(&hit),
                            None => viewer.search(step),
                        }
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

    /// Switches between editing the text of the file and the preview.
    fn set_editing(&self, editing: bool) {
        self.set_mode(if editing { Mode::Source } else { Mode::Preview });
    }

    /// The way of editing that suits the document best.
    fn best_mode(&self) -> Mode {
        if self
            .path
            .borrow()
            .as_deref()
            .is_some_and(files::is_markdown)
        {
            Mode::Formatted
        } else {
            Mode::Source
        }
    }

    fn set_mode(&self, mode: Mode) {
        if self.formatted.borrow().is_some() {
            if !self.sync() {
                self.show_error("Could not read the changes. Please try again.");
                return;
            }
            self.formatted.take();
            self.is_formatted_ready.set(false);
        }
        let old = self.mode.replace(mode);
        if old == Mode::Formatted || mode == Mode::Formatted {
            // The web view has another page then.
            self.stale.set(true);
        }
        let editing = mode != Mode::Preview;
        self.edit
            .set_state(&(mode == self.best_mode()).to_variant());
        self.source.set_state(&(mode == Mode::Source).to_variant());
        // Printing uses the preview, which may be out of date while editing.
        self.print.set_enabled(!editing);
        self.paged.set_enabled(!editing && !self.is_image());
        // While editing, the pages may be out of date too.
        self.pages.thumbnails().set_sensitive(!editing);
        self.find.set_enabled(!self.is_image());
        self.replace.set_enabled(self.edit.is_enabled());
        self.find_bar.set_editable(self.edit.is_enabled());
        self.format_bar.set_visible(mode == Mode::Formatted);
        self.update_undo();
        if mode != Mode::Source {
            self.find_bar.set_replacing(false);
        }
        if self.is_image() {
            self.find_bar.close();
        }
        match mode {
            Mode::Source => {
                self.stack.set_visible_child(self.editor.widget());
                self.editor.focus();
                self.search(Step::Stay);
            }
            Mode::Formatted => self.show_formatted(old),
            Mode::Preview => {
                // An up-to-date preview keeps its scroll position.
                if self.stale.replace(false) {
                    self.render();
                }
                self.show_preview();
            }
        }
        // Whether pictures matter depends on the mode.
        self.check_disk();
    }

    fn show_formatted(&self, old: Mode) {
        let Some(document) = formatted::Document::new(&self.editor.text()) else {
            // This is rare, but then the source still works.
            self.set_mode(Mode::Source);
            return;
        };
        let path = self.path.borrow().clone().unwrap_or_default();
        // Start at about the same place.
        let position = if old == Mode::Preview && self.is_paged() {
            Rc::new(Cell::new(self.pages.position()))
        } else {
            self.web.position()
        };
        let uri = gio::File::for_path(path).uri();
        let html = document.html();
        self.pictures.watch(&html, &uri);
        self.web.load_html(&html, &uri, Some(position));
        self.formatted.replace(Some(document));
        self.stack.set_visible_child(self.web.widget());
        self.web.widget().grab_focus();
    }

    fn render(&self) {
        let path = self.path.borrow();
        let Some(path) = path.as_deref() else {
            return;
        };
        let mut links = Links::default();
        let html = if files::is_diagram(path) {
            render::diagram(path, &self.on_disk.borrow())
        } else if let Some(media_type) = files::image_type(path) {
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
                render::source(&highlight::html(&text, path))
            }
        };
        self.links.replace(Rc::new(links));
        let mut uri = gio::File::for_path(path).uri().to_string();
        self.pictures.watch(&html, &uri);
        if let Some(id) = self.fragment.borrow().as_deref() {
            // The web view scrolls there by itself.
            uri = format!("{uri}#{}", glib::Uri::escape_string(id, None, false));
        }
        self.is_rendering.set(true);
        self.web.load_html(&html, &uri, self.scroll.take());
    }

    /// Updates everything that depends on which files have unsaved changes.
    fn update_modified(&self) {
        let modified = self.editor.is_modified();
        self.save.set_enabled(modified);
        if self.change_bar.is_visible() {
            self.check_disk();
        }
        let unsaved = self.unsaved_files();
        self.save_all.set_enabled(!unsaved.is_empty());
        self.files.set_changed(unsaved.into_iter().collect());
        self.update_undo();
        let title = format!("{}{}", if modified { "● " } else { "" }, self.file_name());
        self.header.set_title(Some(&title));
        self.window.set_title(&title);
    }

    fn update_undo(&self) {
        // The page has its own history, too.
        let is_formatted = self.mode.get() == Mode::Formatted;
        for (action, redo) in [(&self.undo, false), (&self.redo, true)] {
            let is_possible = is_formatted || self.editor.can_undo(redo);
            action.set_enabled(self.edit.is_enabled() && is_possible);
        }
    }

    fn file_name(&self) -> String {
        self.path.borrow().as_deref().map_or_else(String::new, name)
    }

    fn set_zoom(&self, level: f64) {
        self.web.set_zoom(level);
        self.pages.set_zoom(level);
        self.editor.set_zoom(level);
        let percent = (level * 100.0).round() as i32;
        self.zoom.set_state(&percent.to_variant());
        self.zoom_label.set_text(&format!("{percent}%"));
    }

    /// Offers to save the unsaved changes to all files. Returns whether to go
    /// ahead with closing the window.
    fn confirm_close(&self) -> bool {
        self.sync();
        let files = self.unsaved_files();
        if files.is_empty() {
            return true;
        }
        let (question, save) = match &files[..] {
            [file] => (format!("Save changes to {}?", name(file)), "Save"),
            _ => (
                format!("Save changes to {} files?", files.len()),
                "Save All",
            ),
        };
        let mut details = "Your changes will be lost if you don't save them.".to_owned();
        if files.len() > 1 {
            details += "\n";
            for file in files.iter().take(MAX_NAMES) {
                details += &format!("\n{}", name(file));
            }
            if files.len() > MAX_NAMES {
                details += "\n…";
            }
        }
        let response = self.ask(
            &question,
            &details,
            &[
                ("Don't Save", gtk::ResponseType::No),
                ("Cancel", gtk::ResponseType::Cancel),
                (save, gtk::ResponseType::Yes),
            ],
        );
        match response {
            gtk::ResponseType::Yes => self.save_all(),
            gtk::ResponseType::No => true,
            _ => false,
        }
    }

    /// Offers to save unsaved changes to the current file. Returns whether to
    /// go ahead with something that would lose them.
    fn confirm_unsaved(&self) -> bool {
        self.sync();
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

    fn confirm_overwrite(&self, path: &Path) -> bool {
        let response = self.ask(
            &format!("{} has changed on disk", name(path)),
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
            // Opening loads another page, which has to wait until the web view
            // has its answer.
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
            env!("MARKDOWN_HERO_COMMIT"),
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

/// The kind of paragraph at the cursor, and the names of the formats there.
const FORMATS: &str = "(() => {
    const at = getSelection().anchorNode;
    const element = at?.nodeType === 1 ? at : at?.parentElement;
    if (!element) return 'p';
    const block = element.closest('h1, h2, h3, h4, h5, h6, pre, blockquote');
    const formats = [block?.nodeName.toLowerCase() ?? 'p'];
    if (document.queryCommandState('bold') && !element.closest('h1, h2, h3, h4, h5, h6, th'))
        formats.push('b');
    if (document.queryCommandState('italic')) formats.push('i');
    if (document.queryCommandState('strikethrough')) formats.push('s');
    if (element.closest('code, span[style*=monospace]') && !element.closest('pre')) formats.push('code');
    if (element.closest('a')) formats.push('a');
    const list = element.closest('ul, ol');
    if (list) formats.push(list.nodeName.toLowerCase());
    return formats.join(' ');
})()";

/// Turns the selected text into code, or code into plain text.
const CODE: &str = "(() => {
    const selection = getSelection(), at = selection.anchorNode;
    const code = (at?.nodeType === 1 ? at : at?.parentElement)?.closest(
        'code, span[style*=monospace]');
    if (at && code && !code.closest('pre')) {
        selection.selectAllChildren(code);
        document.execCommand('removeFormat');
    } else if (!selection.isCollapsed) {
        const code = document.createElement('code');
        code.textContent = selection.toString();
        document.execCommand('insertHTML', false, code.outerHTML);
    }
})()";

/// Moves a list item in or out. In code, this inserts a tab.
const INDENT: &str = "(() => {
    const at = getSelection().anchorNode;
    const element = at?.nodeType === 1 ? at : at?.parentElement;
    if (element?.closest('li')) document.execCommand('COMMAND');
    else if (element?.closest('pre') && 'COMMAND' === 'indent')
        document.execCommand('insertText', false, '\\t');
})()";

fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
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
                    ("Save _All", "win.save-all"),
                ][..],
                &[("_Reload", "win.reload"), ("_Print…", "win.print")],
                &[("_Close", "win.close")],
            ][..],
        ),
        (
            "_Edit",
            &[
                &[("_Undo", "win.undo"), ("_Redo", "win.redo")],
                &[("_Copy", "win.copy"), ("Select _All", "win.select-all")],
                &[
                    ("_Find…", "win.find"),
                    ("Find _Next", "win.find-next"),
                    ("Find _Previous", "win.find-previous"),
                    ("Find in F_older…", "win.find-in-files"),
                    ("_Replace…", "win.replace"),
                ],
                &[
                    ("_Edit Document", "win.edit"),
                    ("Edit _Source", "win.source"),
                ],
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
                &[
                    ("_Light Theme", "app.theme::light"),
                    ("_Dark Theme", "app.theme::dark"),
                    ("Same _Theme as Desktop", "app.theme::desktop"),
                ],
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

fn is_on(action: &gio::SimpleAction) -> bool {
    action.state().and_then(|s| s.get()).unwrap_or(false)
}

/// The app's icon, which is built in so that it does not need installing.
fn icon(size: i32) -> Option<gdk_pixbuf::Pixbuf> {
    let data = glib::Bytes::from_static(include_bytes!("../local.MarkdownHero.svg"));
    let stream = gio::MemoryInputStream::from_bytes(&data);
    let cancellable = gio::Cancellable::NONE;
    gdk_pixbuf::Pixbuf::from_stream_at_scale(&stream, size, size, true, cancellable).ok()
}

/// The build time in the user's time zone.
fn build_time() -> String {
    env!("MARKDOWN_HERO_BUILD_TIME")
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

    /// The longest that the window may be busy. Usually, it is far less.
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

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
        let folder = format!("markdown-hero-{name}-{}", std::process::id());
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

        // The status bar is always there, even without a document.
        settle();
        assert_eq!(viewer.status_bar.path().unwrap(), "");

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
        run("source");
        let actions = viewer.window.list_actions();
        let model = menu();
        let mut items = 0;
        let mut themes = Vec::new();
        for title in 0..model.n_items() {
            let submenu = model.item_link(title, "submenu").unwrap();
            for section in 0..submenu.n_items() {
                let section = submenu.item_link(section, "section").unwrap();
                for item in 0..section.n_items() {
                    let action = section.item_attribute_value(item, "action", None).unwrap();
                    if action.str() == Some("app.theme") {
                        let theme = section.item_attribute_value(item, "target", None);
                        themes.push(theme.unwrap().get::<String>().unwrap());
                        continue;
                    }
                    let action = action.str().unwrap().strip_prefix("win.").unwrap();
                    assert!(actions.iter().any(|name| name == action), "{action}");
                    items += 1;
                }
            }
        }
        assert_eq!(items, 26);
        assert_eq!(themes, ["light", "dark", "desktop"]);

        // Reloading picks up a change by another program.
        std::fs::write(&path, "# New\r\n").unwrap();
        run("reload");
        assert_eq!(viewer.editor.text(), "# New\n");
        std::fs::write(&path, "# One\r\n").unwrap();
        run("reload");
        assert!(!viewer.is_editing());

        // Edit, preview and save.
        run("source");
        settle();
        assert!(viewer.is_editing() && !viewer.print.is_enabled());
        append("two\n");
        assert!(viewer.save.is_enabled() && viewer.stale.get());
        assert_eq!(viewer.window.title().unwrap(), "● test.md");
        run("zoom-in");
        settle();
        run("source");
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
        let number = |page| Some(format!("Page {page} of {count}"));
        assert_eq!(viewer.pages.number(), number(1));
        viewer.pages.click(count as i32 - 1);
        assert_eq!(viewer.pages.state().1, Some(count as i32 - 1));
        assert_eq!(viewer.pages.number(), number(count));
        viewer.pages.click(15);
        assert_eq!(viewer.pages.number(), number(16));
        let before = viewer.pages.state();
        assert_eq!(before.1, Some(15));
        // Refreshing and zooming stay on the same page.
        run("reload");
        settle();
        settle();
        assert_eq!(viewer.pages.state(), before);
        assert_eq!(viewer.pages.number(), number(16));
        run("zoom-in");
        settle();
        assert_eq!(viewer.pages.state().1, Some(15));
        // Thumbnails follow the width of their panel, within limits.
        let before = viewer.pages.state();
        let resize = |width, expected: std::ops::Range<i32>| {
            let paned = viewer.sidebar.parent().unwrap();
            paned.downcast::<gtk::Paned>().unwrap().set_position(width);
            settle();
            // The layout takes longer on a busy computer.
            wait_for_pages(&viewer, |_| {
                expected.contains(&viewer.pages.thumbnail_width())
            });
            let width = viewer.pages.thumbnail_width();
            assert!(expected.contains(&width), "{width}");
        };
        resize(10, 60..150);
        resize(600, 400..401);
        resize(276, 260..261);
        assert_eq!(viewer.pages.state(), before);
        screenshot(&viewer.window, "pages");
        run("zoom-reset");
        run("pages");
        assert_eq!(
            viewer.stack.visible_child().as_ref(),
            Some(viewer.web.widget())
        );
        settle();
        assert_eq!(viewer.pages.number(), None);
        assert!(viewer.status_bar.path().is_some());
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
        assert_eq!(viewer.pages.number().unwrap(), "Page 1 of 1");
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
        assert_eq!(viewer.files.title(), "tree");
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
        // The status bar has the path of what the pointer is on.
        assert_eq!(viewer.status_bar.path().unwrap(), "");
        for name in ["b.md", "data.bin", "Sub"] {
            viewer.files.point_at(Some(&tree.join(name)));
            let path = tree.join(name).display().to_string();
            assert_eq!(viewer.status_bar.path().unwrap(), path);
        }
        settle();
        screenshot(&viewer.window, "status-bar");
        viewer.files.point_at(None);
        assert_eq!(viewer.status_bar.path().unwrap(), "");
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
        // Unsaved changes are kept when opening another file.
        run("source");
        append("more");
        viewer.files.click(&tree.join("b.md"));
        settle();
        assert_eq!(viewer.files.selected(), Some(tree.join("b.md")));
        assert_eq!(viewer.files.changed(), [tree.join("Sub/deep/c.md")]);
        screenshot(&viewer.window, "files");
        run("save-all");
        assert!(viewer.files.changed().is_empty());
        viewer.files.click(&tree.join("pic.svg"));
        settle();
        assert!(!viewer.edit.is_enabled() && !viewer.paged.is_enabled());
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
        let html = highlight::html(script, &opened());
        assert!(html.matches("color:#").count() >= 4, "{html}");
        let mut plain = html;
        while let (Some(start), Some(end)) = (plain.find('<'), plain.find('>')) {
            plain.replace_range(start..=end, "");
        }
        assert_eq!(plain, render::escape(script));
        screenshot(&viewer.window, "script");
        run("source");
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
        viewer.open(&path);
        settle();
        assert!(viewer.is_paged() && viewer.edit.is_enabled());

        // Files that cannot be saved faithfully are only shown.
        std::fs::write(&path, b"caf\xe9").unwrap();
        run("source");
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
        run("source");
        run("select-all");
        assert!(clipboard().starts_with("# Title here\n"));
        run("source");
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
        // Unsaved changes are still there after coming back.
        run("source");
        append("more");
        run("forward");
        is_at(&second, far);
        assert!(!viewer.editor.is_modified());
        run("back");
        is_at(&first, page);
        assert!(viewer.editor.is_modified() && viewer.editor.text().ends_with("more"));
        run("undo");
        is_at(&first, page);
        assert!(!viewer.editor.is_modified());
        // A file that is gone does not get in the way.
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
        run("source");
        buffer.select_range(&buffer.start_iter(), &buffer.iter_at_offset(7));
        run("find");
        settle();
        assert_eq!(entry.text(), "# Apple");
        assert_eq!(bar.status(), "1 of 1");

        // A large document stays quick.
        buffer.set_text(&"apple and more words\n".repeat(20_000));
        let start = std::time::Instant::now();
        bar.fill("apple", "", "pear");
        viewer.search(Step::Here);
        assert!(start.elapsed() < LIMIT);
        assert_eq!(bar.status(), "1 of 10000+");
        let start = std::time::Instant::now();
        viewer.handle_find(Request::ReplaceAll);
        assert!(start.elapsed() < LIMIT);
        assert_eq!(bar.status(), "20000 replaced");
        let asked = answer(gtk::ResponseType::No);
        viewer.window.close();
        settle();
        assert!(asked.get());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    #[ignore = "needs a display"]
    fn searches_the_folder() {
        let (viewer, folder) = start("folder");
        let run = |name: &str| viewer.window.lookup_action(name).unwrap().activate(None);
        let panel = viewer.search_panel.clone();
        let filler = "Some text.\n\n".repeat(150);
        std::fs::create_dir_all(folder.join("docs")).unwrap();
        let (one, two) = (folder.join("one.md"), folder.join("docs/two.md"));
        std::fs::write(
            &one,
            format!("# One\n\nAn apple [here](apple.html).\n\n{filler}Last *Apple* pie\n"),
        )
        .unwrap();
        std::fs::write(&two, format!("{filler}A green apple\n")).unwrap();
        std::fs::write(folder.join("run.sh"), "#!/bin/sh\necho apple\n").unwrap();
        let opened = || viewer.path.borrow().clone();
        let y = || viewer.pages.state().2;
        let find = |text: &str, options: &str, include: &str, exclude: &str| {
            panel.fill(text, options, include, exclude);
            settle();
            panel.status()
        };

        run("find-in-files");
        settle();
        assert!(viewer.sidebar.is_visible());
        assert_eq!(find("apple", "", "", ""), "Open a folder first.");
        viewer.open_folder(&folder);
        run("find-in-files");
        settle();
        assert_eq!(viewer.sidebar.current_page(), Some(SEARCH_TAB));
        assert_eq!(panel.status(), "5 results in 3 files");
        assert_eq!(find("apple", "c", "", ""), "4 results in 3 files");
        assert_eq!(find("a.ple", "r", "*.md", ""), "4 results in 2 files");
        assert_eq!(find("apple", "", "", "docs"), "4 results in 2 files");
        assert_eq!(find("ppl", "w", "", ""), "No results");
        assert_eq!(find("a(", "r", "", ""), "Not valid: unclosed group");
        assert_eq!(find("", "", "", ""), "");
        assert_eq!(find("apple", "", "", ""), "5 results in 3 files");
        screenshot(&viewer.window, "folder");

        // On the pages. Folders and files are in order: docs, one.md, run.sh.
        panel.click(0, 0);
        settle();
        wait_for_pages(&viewer, |count| count > 1);
        assert_eq!(opened(), Some(two.clone()));
        assert!(y() > 1000.0 && viewer.find_bar.is_open());
        assert_eq!(viewer.find_bar.status(), "1 of 1");
        // The results stay, for the next one.
        assert_eq!(viewer.sidebar.current_page(), Some(SEARCH_TAB));
        assert_eq!(panel.status(), "5 results in 3 files");
        panel.click(1, 2);
        settle();
        wait_for_pages(&viewer, |count| count > 1);
        assert_eq!(opened(), Some(one.clone()));
        assert_eq!(viewer.find_bar.status(), "2 of 2");
        assert!(y() > 1000.0);
        screenshot(&viewer.window, "folder-hit");
        panel.click(1, 0);
        settle();
        assert_eq!(viewer.find_bar.status(), "1 of 2");
        assert_eq!(y(), 0.0);
        // Going back works as with links.
        run("back");
        settle();
        assert!(y() > 1000.0);
        // The address of a link only shows in the editor.
        panel.click(1, 1);
        settle();
        assert!(viewer.is_editing());
        assert_eq!(viewer.editor.selected_text(), "apple");
        assert_eq!(viewer.find_bar.status(), "2 of 3");
        panel.click(1, 2);
        settle();
        assert_eq!(viewer.find_bar.status(), "3 of 3");

        // Unsaved changes count, and saving searches again.
        let view = viewer.editor.widget().clone().downcast::<gtk::Bin>();
        let view = view.unwrap().child().unwrap();
        let buffer = view.downcast_ref::<gtk::TextView>().unwrap().buffer();
        let buffer = buffer.unwrap();
        buffer.insert(&mut buffer.end_iter(), "apple apple\n");
        assert_eq!(find("apple", "", "one.md", ""), "5 results in 1 file");
        std::fs::write(folder.join("docs/new.md"), "apple").unwrap();
        panel.fill("apple", "", "", "");
        run("save");
        settle();
        assert_eq!(panel.status(), "8 results in 4 files");

        // In the web view.
        viewer.set_editing(false);
        viewer.set_paged(false);
        settle();
        wait_for_pages(&viewer, |count| count > 1);
        let position = || {
            let position = viewer.web.position();
            settle();
            position.get().unwrap()
        };
        panel.click(2, 2);
        settle();
        assert_eq!(viewer.find_bar.status(), "2 of 4");
        assert!(position() > 0.5);
        panel.click(2, 0);
        settle();
        assert_eq!(viewer.find_bar.status(), "1 of 4");
        assert!(position() < 0.1);
        panel.click(1, 0);
        settle();
        wait_for_pages(&viewer, |count| count > 1);
        assert_eq!(opened(), Some(two));
        assert_eq!(viewer.find_bar.status(), "1 of 1");
        assert!(position() > 0.5);
        panel.click(2, 0);
        settle();
        wait_for_pages(&viewer, |count| count > 1);
        panel.click(2, 1);
        settle();
        assert!(viewer.is_editing());
        assert_eq!(viewer.find_bar.status(), "2 of 5");

        // Many results neither block the window nor go on forever.
        for index in 0..60 {
            let text = "apple and more\n".repeat(200);
            std::fs::write(folder.join(format!("many{index}.txt")), text).unwrap();
        }
        panel.start();
        let mut longest = std::time::Duration::ZERO;
        while panel.status() == "Searching…" || panel.status().ends_with("searching…") {
            let step = std::time::Instant::now();
            gtk::main_iteration_do(false);
            longest = longest.max(step.elapsed());
        }
        assert!(longest < LIMIT, "{longest:?}");
        assert!(
            panel.status().starts_with("The first 10000 results"),
            "{}",
            panel.status()
        );
        run("close");
        settle();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Selects a text in the web view. An empty one after `|` puts the cursor
    /// there.
    fn select_text(viewer: &Viewer, text: &str) {
        let script = "(text => {
            const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
            const cursor = text.indexOf('|'), wanted = text.replace('|', '');
            let node;
            while ((node = walker.nextNode())) {
                const start = node.data.indexOf(wanted);
                if (start < 0) continue;
                if (cursor < 0) getSelection().setBaseAndExtent(node, start, node, start + wanted.length);
                else getSelection().collapse(node, start + cursor);
                return 'found';
            }
            return 'missing';
        })";
        let found = Rc::new(RefCell::new(None));
        let result = found.clone();
        viewer.web.read(
            &format!("{script}({})", webkit::quote(text)),
            move |found| {
                result.replace(found);
            },
        );
        while found.borrow().is_none() {
            gtk::main_iteration_do(false);
        }
        assert_eq!(found.take().as_deref(), Some("found"), "{text}");
    }

    fn type_text(viewer: &Viewer, text: &str) {
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                viewer.web.run("document.execCommand('insertParagraph')");
            }
            let line = webkit::quote(line);
            viewer.web.run(&format!(
                "document.execCommand('insertText', false, {line})"
            ));
        }
    }

    /// Waits until the formatted text can be edited. Returns the locked blocks.
    fn wait_for_formatted(viewer: &Viewer) -> usize {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !viewer.is_formatted_ready.get() && std::time::Instant::now() < until {
            gtk::main_iteration_do(false);
        }
        assert!(viewer.is_formatted_ready.get());
        let locked = Rc::new(RefCell::new(None));
        let result = locked.clone();
        let script = "document.querySelectorAll('[contenteditable=false]').length + ''";
        viewer.web.read(script, move |count| {
            result.replace(count);
        });
        while locked.borrow().is_none() {
            gtk::main_iteration_do(false);
        }
        locked.take().unwrap().parse().unwrap()
    }

    #[test]
    #[ignore = "needs a display"]
    fn edits_formatted_text() {
        let (viewer, folder) = start("formatted");
        let run = |name: &str| viewer.window.lookup_action(name).unwrap().activate(None);
        let path = folder.join("test.md");
        let original = "---\ntitle: Test\n---\n\nTitle here\n==========\nFirst paragraph with __bold__, _italic_ and\n\
            a second line, snake_case, 2 * 3 [link][ref] and `code`.\n\n\n\
            * one\n* two\n    * inner\n* three\n\n\
            1) first\n2) next\n\n- [ ] open\n- [x] done\n\n\
            | Name | Count |\n|------|------:|\n| a | 1 |\n| b \\| c | 22 |\n\n\
            ```rust ignore\nfn main() {\n    a_b();\n}\n```\n\n\
            > A quote\n> goes on\n\n<div align=\"center\">raw</div>\n\n\
            [ref]: https://example.org \"Title\"\n\n***\n\nNote[^1] and www.example.org.\n\n[^1]: The note.\n\nLast.\n";
        std::fs::write(&path, original).unwrap();
        viewer.open(&path);
        settle();
        assert!(!viewer.format_bar.widget().is_visible());
        let text = || {
            assert!(viewer.sync());
            viewer.editor.text()
        };
        let begin = || {
            run("edit");
            let locked = wait_for_formatted(&viewer);
            settle();
            locked
        };
        // Only the HTML and the footnote are locked. Nothing changes by itself.
        assert_eq!(begin(), 2);
        assert_eq!(viewer.view(), View::Formatted);
        assert_eq!(text(), original);
        assert!(!viewer.editor.is_modified() && !viewer.print.is_enabled());
        screenshot(&viewer.window, "formatted");

        // Every edit starts from the original.
        let edit = |change: &dyn Fn()| {
            change();
            let result = text();
            if !viewer.editor.is_modified() {
                return "nothing changed".to_owned();
            }
            let asked = answer(gtk::ResponseType::No);
            run("reload");
            assert!(asked.get());
            wait_for_formatted(&viewer);
            assert_eq!(text(), original);
            result
        };
        let failures = Cell::new(0);
        let check = |changed: String, expected: String| {
            if changed != expected {
                failures.set(failures.get() + 1);
                let start = changed.bytes().zip(expected.bytes());
                let start = start.take_while(|(a, b)| a == b).count().saturating_sub(15);
                let show = |text: &str| {
                    let end = (start + 110).min(text.len());
                    String::from_utf8_lossy(&text.as_bytes()[start.min(end)..end]).into_owned()
                };
                println!("WRONG {:?}\n   not {:?}", show(&changed), show(&expected));
            }
        };
        let expect = |old: &str, new: &str| {
            assert!(original.contains(old), "{old}");
            original.replacen(old, new, 1)
        };
        let select = |text: &str| select_text(&viewer, text);
        let write = |text: &str| type_text(&viewer, text);
        let changed = edit(&|| {
            select("First|");
            write(" new");
        });
        let line = "First new paragraph with **bold**, *italic* and\na second line, snake_case, 2 \\* 3 \
                    [link](https://example.org \"Title\") and `code`.";
        let end = original.find("\n\n\n* one").unwrap();
        let first = original.find("First").unwrap();
        let start = first;
        // The heading now has an empty line below it.
        let expected = format!("{}\n{line}{}", &original[..start], &original[end..]);
        check(changed, expected);
        // Typed text that looks like markup stays text.
        let changed = edit(&|| {
            select("Last.|");
            write("\n# no *heading* <b> [a](b) 1_a_\n1. no list\n- none");
        });
        let new =
            "Last.\n\n\\# no \\*heading\\* \\<b> \\[a](b) 1_a\\_\n\n1\\. no list\n\n\\- none\n";
        check(changed, expect("Last.\n", new));
        // Formats.
        for (format, wanted) in [
            (Format::Bold, "**Last**."),
            (Format::Italic, "*Last*."),
            (Format::Strikethrough, "~~Last~~."),
            (Format::Code, "`Last`."),
            (Format::Block("h2"), "## Last."),
            (Format::Block("blockquote"), "> Last."),
            (Format::BulletList, "- Last."),
            (Format::NumberedList, "1. Last."),
        ] {
            let changed = edit(&|| {
                select("Last");
                viewer.apply(format);
            });
            check(changed, expect("Last.", wanted));
        }
        let changed = edit(&|| {
            select("Last");
            viewer.set_link("other file.md");
        });
        check(changed, expect("Last", "[Last](<other file.md>)"));
        // Headings keep their level, and turn into text.
        let changed = edit(&|| {
            select("Title here|");
            write("!\nBelow");
        });
        let heading = "Title here\n==========\n";
        check(changed, expect(heading, "# Title here!\n\nBelow\n\n"));
        let changed = edit(&|| {
            select("Title here");
            viewer.apply(Format::Block("p"));
        });
        check(changed, expect(heading, "Title here\n\n"));
        // Lists.
        let changed = edit(&|| {
            select("two|");
            write("\nnew");
        });
        check(
            changed,
            expect("* two\n    * inner\n", "* two\n* new\n  * inner\n"),
        );
        let changed = edit(&|| {
            select("three|");
            write("\nnew");
            settle();
            viewer.apply(Format::Indent);
        });
        check(
            changed,
            expect("    * inner\n* three\n", "  * inner\n* three\n  * new\n"),
        );
        let changed = edit(&|| {
            select("next|");
            write("\nthird");
        });
        check(changed, expect("2) next\n", "2) next\n3) third\n"));
        let changed = edit(&|| {
            select("done|");
            write("!");
        });
        check(changed, expect("done", "done!"));
        // Code turns back into text.
        let changed = edit(&|| {
            select("|code");
            viewer.apply(Format::Code);
        });
        check(
            changed,
            format!(
                "{}\n{}{}",
                &original[..first],
                line.replace("First new", "First").replace("`", ""),
                &original[end..]
            ),
        );
        // Tables and code.
        let changed = edit(&|| {
            select("22");
            write("3|4");
        });
        let table =
            "| Name   | Count |\n| ------ | ----: |\n| a      | 1     |\n| b \\| c | 3\\|4  |\n";
        let start = original.find("| Name").unwrap();
        let end = original.find("\n```rust").unwrap();
        check(
            changed,
            format!("{}{table}{}", &original[..start], &original[end..]),
        );
        let changed = edit(&|| {
            select("a_b();|");
            viewer.web.run("document.execCommand('insertLineBreak')");
            write("  *c;");
        });
        check(changed, expect("a_b();\n", "a_b();\n  *c;\n"));
        let changed = edit(&|| {
            select("goes on|");
            write(" and on");
        });
        check(changed, expect("goes on", "goes on and on"));
        // Joining and removing blocks.
        let changed = edit(&|| {
            select("First paragraph with ");
            viewer.web.run(
                "const p = getSelection().anchorNode.parentElement;
                getSelection().selectAllChildren(p); document.execCommand('delete');",
            );
        });
        assert!(!changed.contains("First") && changed.contains("[ref]: https"));
        assert!(changed.contains("==========\n") && changed.contains("\n* one\n"));

        assert_eq!(failures.get(), 0);
        // Undo gives the exact original back.
        select("Last");
        viewer.apply(Format::Bold);
        settle();
        assert_eq!(viewer.format_bar.state(), "p b");
        assert_ne!(text(), original);
        run("undo");
        settle();
        assert_eq!(text(), original);
        select("|inner");
        viewer.show_formats();
        settle();
        assert_eq!(viewer.format_bar.state(), "p ul");

        // Keys, some of which do something else elsewhere.
        let press = |key: gtk::gdk::keys::Key, state: gtk::gdk::ModifierType| {
            for kind in [
                gtk::gdk::EventType::KeyPress,
                gtk::gdk::EventType::KeyRelease,
            ] {
                let mut event = gtk::gdk::Event::new(kind);
                let seat = viewer.window.display().default_seat().unwrap();
                event.set_device(seat.keyboard().as_ref());
                // SAFETY: these types of event are GdkEventKeys, and take over
                // the reference to the window.
                unsafe {
                    use gtk::glib::translate::*;
                    let raw: *mut gtk::gdk::ffi::GdkEvent = event.to_glib_none_mut().0;
                    let raw: *mut gtk::gdk::ffi::GdkEventKey = raw.cast();
                    (*raw).window = viewer.window.window().unwrap().to_glib_full();
                    (*raw).keyval = *key;
                    (*raw).state = state.bits();
                }
                viewer.window.event(&event);
            }
            settle();
        };
        use gtk::gdk::{ModifierType as Modifiers, keys::constants as key};
        select("Last");
        press(key::b, Modifiers::CONTROL_MASK);
        assert!(viewer.sidebar.is_visible());
        assert_eq!(viewer.editor.text(), expect("Last.", "**Last**."));
        press(key::z, Modifiers::CONTROL_MASK);
        assert_eq!(viewer.editor.text(), original);
        select("Last|");
        press(key::_3, Modifiers::CONTROL_MASK);
        assert_eq!(viewer.editor.text(), expect("Last.", "### Last."));
        press(key::z, Modifiers::CONTROL_MASK);
        press(key::x, Modifiers::empty());
        assert_eq!(viewer.editor.text(), expect("Last.", "Lastx."));
        assert_eq!(viewer.window.title().unwrap(), "● test.md");
        press(key::z, Modifiers::CONTROL_MASK);
        select("three|");
        press(key::Tab, Modifiers::empty());
        assert!(
            viewer
                .editor
                .text()
                .contains("* two\n  * inner\n  * three\n")
        );
        press(key::z, Modifiers::CONTROL_MASK);
        // These are what Backspace and Delete do.
        let delete = |place: &str, command: &std::ffi::CStr| {
            if place == "note|" {
                viewer.web.run(
                    "for (const p of document.querySelectorAll('p'))
                        if (p.textContent.startsWith('Note'))
                            getSelection().collapse(p.lastChild, p.lastChild.length);",
                );
            } else {
                select(place);
            }
            viewer.web.execute(command);
            settle();
            let result = text();
            if result != original {
                press(key::z, Modifiers::CONTROL_MASK);
                assert_eq!(text(), original);
            }
            result
        };
        assert_eq!(delete("Last|", c"DeleteBackward"), expect("Last.", "Las."));
        assert_eq!(delete("|Last.", c"DeleteForward"), expect("Last.", "ast."));
        assert_eq!(delete("Last", c"DeleteBackward"), expect("Last.", "."));
        // Locked blocks do not disappear along the way, but others are joined.
        assert_eq!(delete("|Last.", c"DeleteBackward"), original);
        assert_eq!(delete("note|", c"DeleteForward"), original);
        let joined = delete("|First", c"DeleteBackward");
        assert!(joined.contains("Title hereFirst"), "{joined}");
        gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).set_text("*a*\nb");
        select("Last|");
        press(key::v, Modifiers::CONTROL_MASK);
        let pasted = viewer.editor.text();
        assert!(pasted.contains("Last\\*a\\*"), "{pasted}");
        press(key::z, Modifiers::CONTROL_MASK);
        assert_eq!(viewer.editor.text(), original);

        // The title shows changes, and saving keeps the mode.
        select("Last");
        write("Final");
        viewer.sync_soon();
        settle();
        assert_eq!(viewer.window.title().unwrap(), "● test.md");
        run("save");
        let saved = expect("Last", "Final");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
        assert_eq!(viewer.view(), View::Formatted);
        // Closing at once does not lose anything.
        select("Final");
        write("Very last");
        let asked = answer(gtk::ResponseType::Cancel);
        run("close");
        settle();
        assert!(asked.get());
        // Both ways of editing have the same text, and so does the preview.
        run("source");
        assert_eq!(viewer.view(), View::Editor);
        assert_eq!(viewer.editor.text(), expect("Last", "Very last"));
        // The buttons switch between both, and back to the preview.
        let modes = viewer.source_button.parent().unwrap();
        let buttons: Vec<gtk::ToggleButton> = modes
            .downcast::<gtk::Box>()
            .unwrap()
            .children()
            .into_iter()
            .map(|button| button.downcast().unwrap())
            .collect();
        let pressed = || (buttons[0].is_active(), buttons[1].is_active());
        assert_eq!(pressed(), (false, true));
        settle();
        screenshot(&viewer.window, "raw");
        buttons[0].clicked();
        wait_for_formatted(&viewer);
        assert_eq!((viewer.view(), pressed()), (View::Formatted, (true, false)));
        buttons[1].clicked();
        settle();
        assert_eq!((viewer.view(), pressed()), (View::Editor, (false, true)));
        assert_eq!(viewer.editor.text(), expect("Last", "Very last"));
        buttons[1].clicked();
        settle();
        assert_eq!((viewer.view(), pressed()), (View::Pages, (false, false)));
        wait_for_pages(&viewer, |count| count > 0);
        run("find");
        viewer.find_bar.fill("very last", "", "");
        settle();
        assert_eq!(viewer.find_bar.status(), "1 of 1");
        begin();
        viewer.search(Step::Here);
        settle();
        assert_eq!(viewer.find_bar.status(), "1 of 1");
        screenshot(&viewer.window, "formatted-end");
        // The page of the last document does not get mixed up with the next.
        run("save");
        let other = folder.join("other.md");
        std::fs::write(&other, "# Other\n\nText __here__.\n").unwrap();
        viewer.open(&other);
        viewer.set_mode(Mode::Formatted);
        viewer.start_formatted();
        assert_eq!(wait_for_formatted(&viewer), 0);
        assert_eq!(text(), "# Other\n\nText __here__.\n");
        settle();
        select("Other");
        write("Another");
        let asked = answer(gtk::ResponseType::No);
        run("close");
        settle();
        assert!(asked.get());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    #[ignore = "needs a display"]
    fn keeps_several_files() {
        let (viewer, folder) = start("several");
        let run = |name: &str| viewer.window.lookup_action(name).unwrap().activate(None);
        let is_enabled = |name: &str| viewer.window.is_action_enabled(name);
        let sub = folder.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let [one, two, code] = [
            folder.join("one.md"),
            sub.join("two.md"),
            folder.join("x.py"),
        ];
        std::fs::write(&one, "# One\r\n\r\nFirst.\r\n").unwrap();
        std::fs::write(&two, "# Two\n\nSecond.\n").unwrap();
        std::fs::write(&code, "a = 1\n").unwrap();
        let read = |path: &Path| std::fs::read_to_string(path).unwrap();
        let text = || viewer.editor.text();
        let replace = |old: &str, new: &str| {
            select_text(&viewer, old);
            type_text(&viewer, new);
            settle();
            assert!(viewer.sync());
        };
        let begin = || {
            run("edit");
            assert_eq!(wait_for_formatted(&viewer), 0);
            settle();
        };

        viewer.open(&one);
        settle();
        assert!(
            !["save", "save-all", "undo", "redo"]
                .into_iter()
                .any(is_enabled)
        );
        begin();
        replace("First", "Changed");
        assert_eq!(viewer.files.changed(), std::slice::from_ref(&one));
        // Opening others does not ask, and nothing is written.
        viewer.open(&two);
        settle();
        begin();
        replace("Second", "Other");
        viewer.open(&code);
        settle();
        run("source");
        viewer.editor.change("a = 2\n");
        assert_eq!(
            viewer.files.changed(),
            [&one, &two, &code].map(Clone::clone)
        );
        assert_eq!(read(&one), "# One\r\n\r\nFirst.\r\n");
        // Opening a changed file again, or one that cannot be read, is safe.
        viewer.open(&code);
        assert_eq!(text(), "a = 2\n");
        let closed = answer(gtk::ResponseType::Close);
        viewer.open(&folder.join("none.md"));
        settle();
        assert!(closed.get() && text() == "a = 2\n");

        // Undoing works after coming back, in every view.
        viewer.open(&one);
        settle();
        let (first, changed) = ("# One\n\nFirst.\n", "# One\n\nChanged.\n");
        assert_eq!(text(), changed);
        assert!(is_enabled("save") && is_enabled("undo") && !is_enabled("redo"));
        viewer.sidebar.set_current_page(Some(FILES_TAB));
        wait_for_pages(&viewer, |count| count > 0);
        screenshot(&viewer.window, "several");
        run("undo");
        settle();
        assert_eq!(text(), first);
        assert_eq!(viewer.files.changed(), [&two, &code].map(Clone::clone));
        assert!(!is_enabled("save") && is_enabled("save-all") && is_enabled("redo"));
        run("redo");
        run("source");
        run("undo");
        assert_eq!(text(), first);
        run("redo");
        assert_eq!(text(), changed);
        begin();
        replace("Changed", "Again");
        let again = "# One\n\nAgain.\n";
        assert_eq!(text(), again);
        let step = |name: &str, expected: &str| {
            // Typing may be several steps.
            for _ in 0..4 {
                run(name);
                settle();
                wait_for_formatted(&viewer);
                settle();
                assert!(viewer.sync());
                if text() == expected {
                    return;
                }
            }
            panic!("{name}: {:?}", text());
        };
        step("undo", changed);
        step("undo", first);
        assert!(!viewer.editor.is_modified());
        assert_eq!(viewer.view(), View::Formatted);
        step("redo", changed);
        step("redo", again);

        // Cancelling keeps everything open.
        let asked = answer(gtk::ResponseType::Cancel);
        run("close");
        settle();
        assert!(asked.get() && viewer.window.is_visible());
        // Saving all only leaves out what the user wants to keep.
        std::fs::write(&two, "elsewhere").unwrap();
        let asked = answer(gtk::ResponseType::Cancel);
        assert!(!viewer.save_all() && asked.get());
        assert_eq!(read(&one), "# One\r\n\r\nAgain.\r\n");
        assert_eq!(
            (read(&two).as_str(), read(&code).as_str()),
            ("elsewhere", "a = 2\n")
        );
        assert_eq!(viewer.files.changed(), std::slice::from_ref(&two));
        std::fs::write(&two, "# Two\n\nSecond.\n").unwrap();
        replace("Again", "End");
        // Closing asks once, and saves all files.
        let asked = answer(gtk::ResponseType::Yes);
        run("close");
        settle();
        assert!(asked.get());
        assert_eq!(read(&one), "# One\r\n\r\nEnd.\r\n");
        assert_eq!(read(&two), "# Two\n\nOther.\n");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    #[ignore = "needs a display"]
    fn renames_files_and_folders() {
        let (viewer, folder) = start("renames");
        let run = |name: &str| viewer.window.lookup_action(name).unwrap().activate(None);
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
        let opened = || viewer.path.borrow().clone().unwrap();
        std::fs::create_dir_all(folder.join("sub/deep")).unwrap();
        for name in ["a.md", "b.md", "sub/deep/c.md"] {
            std::fs::write(folder.join(name), format!("# {name}\n")).unwrap();
        }
        std::fs::write(folder.join("data.bin"), b"a\0b").unwrap();
        let rename = |old: &str, new: &str| {
            viewer.files.type_name(&folder.join(old), new);
            settle();
        };
        viewer.open_any(&folder);
        viewer.open(&folder.join("sub/deep/c.md"));
        settle();
        run("source");
        viewer.editor.change("changed c\n");
        viewer.open(&folder.join("a.md"));
        settle();
        run("source");
        viewer.editor.change("changed a\n");

        // Unsaved changes follow the open file, and are saved there.
        rename("a.md", "ż ó.md");
        assert_eq!(opened(), folder.join("ż ó.md"));
        assert_eq!(viewer.files.selected(), Some(opened()));
        assert_eq!(viewer.window.title().unwrap(), "● ż ó.md");
        assert_eq!(viewer.editor.text(), "changed a\n");
        assert!(viewer.is_editing() && !viewer.change_bar.is_visible());
        assert_eq!(read("ż ó.md"), "# a.md\n");
        // They also follow a folder, which stays expanded.
        rename("sub", "dir");
        assert_eq!(
            viewer.files.rows(),
            ["dir", "  deep", "    c.md", "b.md", "[data.bin]", "ż ó.md"]
        );
        let changed = [folder.join("dir/deep/c.md"), opened()];
        assert_eq!(viewer.files.changed(), changed);
        rename("data.bin", "data2.bin");
        assert_eq!(std::fs::read(folder.join("data2.bin")).unwrap(), b"a\0b");
        assert_eq!(opened(), folder.join("ż ó.md"));

        // Names that are not possible change nothing, and it says why.
        let rows = viewer.files.rows();
        let long = "x".repeat(300);
        for (old, new) in [
            ("b.md", ""),
            ("b.md", "  "),
            ("b.md", "."),
            ("b.md", ".."),
            ("b.md", "dir/b.md"),
            ("b.md", "ż ó.md"),
            ("b.md", "dir"),
            ("b.md", &long),
            ("dir", "b.md"),
            // It has unsaved changes.
            ("ż ó.md", "a.png"),
        ] {
            let told = answer(gtk::ResponseType::Close);
            rename(old, new);
            assert!(told.get(), "{old} to {new}");
            assert_eq!(viewer.files.rows(), rows, "{old} to {new}");
        }
        assert_eq!(read("b.md"), "# b.md\n");
        assert_eq!(read("ż ó.md"), "# a.md\n");
        // Neither do unsaved changes to a file that is gone get lost.
        std::fs::remove_file(folder.join("dir/deep/c.md")).unwrap();
        std::fs::write(folder.join("dir/deep/d.md"), "# d\n").unwrap();
        settle();
        settle();
        let told = answer(gtk::ResponseType::Close);
        rename("dir/deep/d.md", "c.md");
        assert!(told.get());
        assert_eq!(viewer.files.changed(), changed);
        // The same name is not a problem.
        rename("b.md", "b.md");
        assert_eq!(read("b.md"), "# b.md\n");

        run("save-all");
        assert_eq!(read("ż ó.md"), "changed a\n");
        assert_eq!(read("dir/deep/c.md"), "changed c\n");
        assert!(!folder.join("a.md").exists() && !folder.join("sub").exists());
        // Another extension makes it another kind of file.
        rename("ż ó.md", "a.txt");
        assert_eq!(opened(), folder.join("a.txt"));
        assert_eq!(viewer.best_mode(), Mode::Source);
        assert_eq!(viewer.window.title().unwrap(), "a.txt");
        // Going back finds the renamed file.
        run("back");
        settle();
        assert_eq!(opened(), folder.join("dir/deep/c.md"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    #[ignore = "needs a display"]
    fn notices_changes_by_other_programs() {
        let (viewer, folder) = start("changes");
        let run = |name: &str| viewer.window.lookup_action(name).unwrap().activate(None);
        let (path, other) = (folder.join("one.md"), folder.join("two.md"));
        std::fs::write(&path, "One\n").unwrap();
        std::fs::write(&other, "Two\n").unwrap();
        let bar = &viewer.change_bar;
        // Some programs write to the file, and others replace it.
        let write = |text: &str| {
            std::fs::write(&path, text).unwrap();
            settle();
            settle();
        };
        let replace = |text: &str| {
            std::fs::write(folder.join("new"), text).unwrap();
            std::fs::rename(folder.join("new"), &path).unwrap();
            settle();
            settle();
        };
        let text = || viewer.editor.text();
        viewer.open(&path);
        settle();
        assert!(!bar.is_visible());

        // Without unsaved changes, there is nothing to lose.
        write("Changed\n");
        assert_eq!(bar.text(), "one.md has been changed by another program.");
        assert!(bar.is_visible() && text() == "One\n");
        screenshot(&viewer.window, "changed");
        bar.respond(true);
        assert!(!bar.is_visible() && text() == "Changed\n");
        // A change that is taken back does not matter any more.
        replace("Replaced\n");
        assert!(bar.is_visible());
        replace("Changed\n");
        assert!(!bar.is_visible());

        // The warning comes and goes with unsaved changes.
        run("source");
        replace("Again\n");
        assert!(bar.is_visible() && !bar.text().contains("lost"));
        viewer.editor.change("Mine\n");
        assert!(bar.text().contains("will be lost"));
        run("undo");
        assert!(!bar.text().contains("lost"));
        run("redo");
        settle();
        screenshot(&viewer.window, "changed-both");
        // Ignoring lasts until the next change, and saving still asks.
        bar.respond(false);
        viewer.check_disk();
        assert!(!bar.is_visible() && text() == "Mine\n");
        let asked = answer(gtk::ResponseType::Cancel);
        assert!(!viewer.save() && asked.get());
        write("Newer\n");
        assert!(bar.is_visible());
        bar.respond(true);
        assert!(!bar.is_visible() && text() == "Newer\n");
        assert!(viewer.is_editing() && !viewer.editor.is_modified());

        // Saving is not a change by another program.
        viewer.editor.change("Saved\n");
        run("save");
        settle();
        settle();
        assert!(!bar.is_visible());
        // Neither are changes to a file that is not open, until it is.
        viewer.editor.change("Kept\n");
        viewer.open(&other);
        settle();
        write("Elsewhere\n");
        assert!(!bar.is_visible());
        viewer.open(&path);
        assert!(bar.is_visible() && bar.text().contains("will be lost"));
        assert_eq!(text(), "Kept\n");

        // Text typed just before reloading is not lost without a warning.
        bar.respond(true);
        run("edit");
        wait_for_formatted(&viewer);
        settle();
        write("Last\n");
        assert!(!bar.text().contains("lost"));
        select_text(&viewer, "Elsewhere");
        type_text(&viewer, "Typed");
        bar.respond(true);
        assert!(bar.is_visible() && bar.text().contains("will be lost"));
        assert_eq!(text(), "Typed\n");
        bar.respond(true);
        assert_eq!(wait_for_formatted(&viewer), 0);
        assert_eq!(
            (viewer.view(), text().as_str()),
            (View::Formatted, "Last\n")
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    #[ignore = "needs a display"]
    fn ends_without_a_blank_page() {
        let (viewer, folder) = start("ends");
        let path = folder.join("test.md");
        let mut counts = Vec::new();
        // A growing picture moves the end over the edge of the page.
        for height in (820..900).step_by(8) {
            let svg = format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='90' height='{height}'>\
                 <rect width='90' height='{height}' fill='teal'/></svg>"
            );
            std::fs::write(folder.join("a.svg"), svg).unwrap();
            std::fs::write(&path, "![a](a.svg)\n\n> Text\n").unwrap();
            viewer.pages.clear();
            if counts.is_empty() {
                viewer.open(&path);
            } else {
                viewer.reload_now(&path);
            }
            wait_for_pages(&viewer, |count| count > 0);
            let count = viewer.pages.state().0;
            assert!(!viewer.pages.is_blank(count - 1), "{height}");
            counts.push(count);
        }
        // Otherwise, the test would have missed the edge.
        assert!(counts.starts_with(&[1]) && counts.ends_with(&[2]));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[ignore = "needs a display"]
    fn opens_empty_files() {
        let (viewer, folder) = start("empty");
        let errors = || -> Vec<String> {
            gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|window| window.downcast::<gtk::MessageDialog>().ok())
                .filter_map(|dialog| dialog.text())
                .map(Into::into)
                .collect()
        };
        // Some files are not empty, but have nothing to show either.
        for (name, text) in [
            ("empty.md", ""),
            ("lines.md", "\n\n"),
            ("comment.md", "<!-- Later -->\n"),
            ("matter.md", "---\ntitle: Later\n---\n"),
            ("empty.txt", ""),
        ] {
            let path = folder.join(name);
            std::fs::write(&path, text).unwrap();
            viewer.open(&path);
            wait_for_pages(&viewer, |count| count > 0);
            assert_eq!(errors(), [""; 0], "{name}");
            assert_eq!(viewer.pages.state().0, 1, "{name}");
            assert!(viewer.is_paged() && viewer.pages.is_blank(0), "{name}");
        }

        // They can be filled, too.
        let path = folder.join("empty.md");
        viewer.open(&path);
        wait_for_pages(&viewer, |count| count > 0);
        viewer.set_mode(Mode::Formatted);
        settle();
        assert!(viewer.mode.get() == Mode::Formatted);
        viewer.web.run("document.execCommand('insertText', false, 'Hello')");
        settle();
        assert!(viewer.save());
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim_end(), "Hello");
        assert_eq!(errors(), [""; 0]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[ignore = "needs a display"]
    fn shows_diagrams() {
        let (viewer, folder) = start("diagrams");
        let run = |name: &str| viewer.window.lookup_action(name).unwrap().activate(None);
        let diagram = |width: i32| {
            let page = |name: &str, style: &str| {
                format!(
                    "<diagram name='{name}'><mxGraphModel><root><mxCell id='0'/>\
                     <mxCell id='1' parent='0'/><mxCell id='2' value='Some &lt;b&gt;text&lt;/b&gt;' \
                     style='{style}html=1;fillColor=#dae8fc;' vertex='1' parent='1'>\
                     <mxGeometry width='{width}' height='80' as='geometry'/></mxCell>\
                     </root></mxGraphModel></diagram>"
                )
            };
            let first = page("One", "shape=mxgraph.flowchart.database;");
            format!("<mxfile>{first}{}</mxfile>", page("Two &amp; more", ""))
        };
        let widths = || {
            let result = Rc::new(RefCell::new(None));
            let answer = result.clone();
            let query = "[...document.images].map(image => image.naturalWidth).join()";
            viewer.web.read(query, move |text| {
                answer.replace(text);
            });
            settle();
            result.take().unwrap_or_default()
        };
        // The first one takes a little longer.
        let expect = |expected: &str| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
            let mut now = widths();
            while now != expected && std::time::Instant::now() < until {
                now = widths();
            }
            assert_eq!(now, expected);
        };

        let (file, path) = (folder.join("a ż.drawio"), folder.join("test.md"));
        std::fs::write(&file, diagram(200)).unwrap();
        std::fs::write(folder.join("bad.drawio"), "<html/>").unwrap();
        std::fs::write(folder.join("empty.dio"), "").unwrap();
        let text = "Before ![one](a%20ż.drawio) after\n\n![bad](bad.drawio) ![empty](empty.dio) \
                    ![none](none.drawio)\n\nEnd\n";
        std::fs::write(&path, text).unwrap();
        viewer.open(&path);
        expect("210,360,360,0");
        wait_for_pages(&viewer, |count| count == 1);
        assert!(!viewer.pages.is_blank(0));
        screenshot(&viewer.window, "diagram-pages");

        // Shapes from draw.io's libraries are more than a rectangle.
        let svg = Rc::new(RefCell::new(None));
        let result = svg.clone();
        diagram::load(&diagram::address(&file, 0), move |svg| {
            result.replace(svg);
        });
        settle();
        let svg = svg.take().unwrap();
        assert!(
            svg.contains("<path") && svg.contains("<b>text</b>"),
            "{svg}"
        );

        // Changes are noticed, as for other pictures.
        std::fs::write(&file, diagram(300)).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !viewer.change_bar.is_visible() && std::time::Instant::now() < until {
            settle();
        }
        assert!(viewer.change_bar.is_visible());
        run("reload");
        expect("310,360,360,0");

        // Editing keeps the address as it was written.
        viewer.set_mode(Mode::Formatted);
        while !viewer.is_formatted_ready.get() {
            settle();
        }
        expect("310,360,360,0");
        let script = "document.querySelector('[data-block]').firstElementChild.firstChild.data";
        viewer.web.run(&format!("{script} = 'Changed '"));
        settle();
        viewer.sync();
        let changed = viewer.editor.text();
        assert_eq!(changed, text.replacen("Before", "Changed", 1));
        run("save");
        viewer.set_mode(Mode::Preview);

        // A file of its own shows all of its pages.
        viewer.open(&file);
        expect("310,310");
        assert!(viewer.is_image() && !viewer.edit.is_enabled());
        screenshot(&viewer.window, "diagram");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[ignore = "needs a display"]
    fn switches_themes() {
        // It would win over the settings.
        // SAFETY: nothing else in this test uses the environment by now.
        unsafe { std::env::remove_var("GTK_THEME") };
        let (viewer, folder) = start("themes");
        let app = viewer.window.application().unwrap();
        let file = folder.join("config/settings.ini");
        let set_up = || theme::set_up(&app, file.clone());
        let state = || app.action_state("theme").unwrap().get::<String>().unwrap();
        // Everything has to follow, including the web view.
        let expect = |theme: &str, is_dark: bool| {
            assert_eq!(state(), theme);
            let query = "String(matchMedia('(prefers-color-scheme: dark)').matches)";
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let result = Rc::new(RefCell::new(None));
                let answer = result.clone();
                viewer.web.read(query, move |text| {
                    answer.replace(text);
                });
                settle();
                let web = result.take();
                let window = editor::is_dark(&viewer.window);
                if window == is_dark && web == Some(is_dark.to_string()) {
                    return;
                }
                let is_late = std::time::Instant::now() > until;
                assert!(!is_late, "{theme}: window {window}, web {web:?}");
            }
        };
        let choose = |theme: &str| app.activate_action("theme", Some(&theme.to_variant()));

        let path = folder.join("test.md");
        std::fs::write(&path, "# Title\n\nSome text.\n").unwrap();
        viewer.open(&path);
        wait_for_pages(&viewer, |count| count == 1);
        // It is dark unless the user chooses something else.
        set_up();
        expect("dark", true);
        assert!(!file.exists());
        screenshot(&viewer.window, "theme-dark");
        // Documents stay white without pages, but the space around pictures
        // does not.
        viewer.set_paged(false);
        let background = || {
            settle();
            let result = Rc::new(RefCell::new(None));
            let answer = result.clone();
            let query = "getComputedStyle(document.body).backgroundColor";
            viewer.web.read(query, move |text| {
                answer.replace(text);
            });
            settle();
            result.take().unwrap()
        };
        assert_eq!(background(), "rgb(255, 255, 255)");
        screenshot(&viewer.window, "theme-dark-unpaged");
        for (name, contents, expected) in [
            ("run.sh", "#!/bin/sh\necho done\n", "rgb(255, 255, 255)"),
            (
                "pic.svg",
                "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>",
                "rgb(30, 30, 30)",
            ),
        ] {
            let other = folder.join(name);
            std::fs::write(&other, contents).unwrap();
            viewer.open(&other);
            assert_eq!(background(), expected, "{name}");
            screenshot(&viewer.window, &format!("theme-dark-{name}"));
        }
        viewer.open(&path);
        viewer.set_paged(true);
        settle();
        choose("light");
        expect("light", false);
        screenshot(&viewer.window, "theme-light");
        // The choice is still there the next time.
        set_up();
        expect("light", false);
        choose("dark");
        expect("dark", true);
        choose("nonsense");
        expect("dark", true);
        choose("desktop");
        expect("desktop", false);
        // A dark desktop can be overruled too.
        let settings = gtk::Settings::default().unwrap();
        settings.set_gtk_theme_name(Some("Adwaita-dark"));
        expect("desktop", true);
        choose("light");
        expect("light", false);
        // Paper stays white while editing, on a dark desk.
        choose("dark");
        viewer.set_mode(Mode::Formatted);
        settle();
        expect("dark", true);
        screenshot(&viewer.window, "theme-dark-edit");
        choose("light");
        expect("light", false);
        screenshot(&viewer.window, "theme-light-edit");
        // Something unknown in the file counts as no choice.
        std::fs::write(&file, "[Appearance]\ntheme=pink\n").unwrap();
        set_up();
        expect("dark", true);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[ignore = "needs a display"]
    fn reloads_pictures() {
        let (viewer, folder) = start("pictures");
        let run = |name: &str| viewer.window.lookup_action(name).unwrap().activate(None);
        let path = folder.join("test.md");
        let draw = |width: i32| {
            // One picture is a kind of text, and the other is not.
            let svg = format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='{width}' height='10'>\
                 <rect width='{width}' height='10' fill='teal'/></svg>"
            );
            std::fs::write(folder.join("a.svg"), svg).unwrap();
            let pixels = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, width, 10);
            pixels
                .unwrap()
                .savev(folder.join("b.png"), "png", &[])
                .unwrap();
        };
        let widths = || {
            let widths = Rc::new(RefCell::new(None));
            let result = widths.clone();
            viewer.web.read(
                "[...document.images].slice(0, 2).map(image => image.naturalWidth).join()",
                move |widths| {
                    result.replace(widths);
                },
            );
            settle();
            widths.take().unwrap_or_default()
        };
        // Loading takes longer on a busy computer.
        let expect = |expected: &str| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while widths() != expected && std::time::Instant::now() < until {}
            assert_eq!(widths(), expected);
        };
        std::fs::write(
            &path,
            "![a](a.svg)\n\n<img src='b.png'> ![none](none.png)\n\nEnd\n",
        )
        .unwrap();
        draw(100);
        viewer.open(&path);
        expect("100,100");
        draw(200);
        run("reload");
        expect("200,200");
        // The bar offers it, too, and does not lose unsaved changes.
        let bar = &viewer.change_bar;
        assert!(!bar.is_visible());
        draw(250);
        settle();
        settle();
        assert!(bar.is_visible());
        assert_eq!(
            bar.text(),
            "2 pictures have been changed by another program."
        );
        screenshot(&viewer.window, "pictures");
        bar.respond(true);
        expect("250,250");
        assert!(!bar.is_visible());
        // Other programs often replace a file.
        std::fs::copy(folder.join("b.png"), folder.join("new")).unwrap();
        std::fs::rename(folder.join("new"), folder.join("b.png")).unwrap();
        settle();
        settle();
        assert_eq!(
            bar.text(),
            "The picture b.png has been changed by another program."
        );
        bar.respond(false);
        settle();
        assert!(!bar.is_visible());

        // While editing.
        run("edit");
        wait_for_formatted(&viewer);
        draw(300);
        run("reload");
        wait_for_formatted(&viewer);
        expect("300,300");
        settle();
        select_text(&viewer, "End");
        type_text(&viewer, "Mine");
        assert!(viewer.sync());
        draw(350);
        settle();
        settle();
        assert!(bar.is_visible() && !bar.text().contains("lost"));
        // The file itself comes first.
        std::fs::write(&path, "Other").unwrap();
        settle();
        settle();
        assert!(bar.text().starts_with("test.md") && bar.text().contains("lost"));
        bar.respond(false);
        assert!(bar.is_visible() && bar.text().starts_with("2 pictures"));
        bar.respond(true);
        wait_for_formatted(&viewer);
        expect("350,350");
        assert!(viewer.editor.text().ends_with("Mine\n") && viewer.editor.is_modified());
        // The text of the file does not show them, but the preview does.
        run("source");
        draw(400);
        settle();
        settle();
        assert!(!bar.is_visible());
        run("source");
        expect("400,400");
        settle();
        assert!(!bar.is_visible());
        let asked = answer(gtk::ResponseType::Yes);
        assert!(viewer.save_all() && asked.get());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    #[ignore = "needs a display"]
    fn fits_wide_content_on_the_sheet() {
        let (viewer, folder) = start("wide");
        let path = folder.join("wide.md");
        let text = "One instance, four listeners:\n\n\
            | Listener | Endpoint | Security | For |\n|---|---|---|---|\n\
            | `public` | `https://0.0.0.0:443` | TLS | players' browsers |\n\
            | `accounts` | `example+unix:///run/service/game/accounts.sock` | file permissions | the game server, on the same machine |\n\
            | `accounts-remote` | `example+tls://10.0.0.5:7000` | mTLS | the game server, from another machine |\n\
            | `admin` | `example://127.0.0.1:9000` | none (local only) | administration tools |\n\n\
            ```text\nclient ──► listener ──► sessions queue ──► worker ──────────────────► request handler\n\
            \x20             │  accept only                   │  IP check, TLS / mTLS handshake,\n\
            \x20             │                                │  repeat until the connection closes\n```\n\n\
            | A | B |\n|---|---|\n| short | `code` |\n";
        std::fs::write(&path, text).unwrap();
        viewer.open(&path);
        settle();
        wait_for_pages(&viewer, |count| count > 0);
        screenshot(&viewer.window, "wide-pages");
        viewer.window.lookup_action("edit").unwrap().activate(None);
        assert_eq!(wait_for_formatted(&viewer), 0);
        settle();
        screenshot(&viewer.window, "wide-sheet");
        let widths = Rc::new(RefCell::new(None));
        let result = widths.clone();
        viewer.web.read(
            "[...document.querySelectorAll('table, pre')].map(e =>
                Math.max(e.scrollWidth, e.offsetWidth) - e.parentElement.clientWidth).join()",
            move |widths| {
                result.replace(widths);
            },
        );
        settle();
        let all = widths.take().unwrap();
        let mut widths = all.split(',').map(|width| width.parse::<i32>().unwrap());
        assert!(widths.all(|width| width <= 0), "{all}");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Opens all documents in the folder `DOCUMENTS` to edit them, without
    /// saving anything.
    #[test]
    #[ignore = "needs a display and documents"]
    fn leaves_real_documents_alone() {
        let Some(root) = std::env::var_os("DOCUMENTS") else {
            return;
        };
        let (viewer, _) = start("documents");
        let (mut count, mut blocks, mut locked) = (0, 0, 0);
        for entry in ignore::Walk::new(root).flatten() {
            let path = entry.path();
            if !path.is_file() || !files::is_markdown(path) {
                continue;
            }
            viewer.open(path);
            let original = viewer.editor.text();
            viewer.set_mode(Mode::Formatted);
            if viewer.mode.get() != Mode::Formatted {
                println!("DOCS source only: {}", path.display());
                continue;
            }
            let now = wait_for_formatted(&viewer);
            assert!(viewer.sync());
            assert!(viewer.editor.text() == original, "{}", path.display());
            // Type a letter into every block. Nothing else may change.
            viewer.web.run(
                "for (const block of document.querySelectorAll('[data-block]')) {
                    const walker = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
                    let node, last;
                    while ((node = walker.nextNode())) if (node.data.trim()) last = node;
                    if (!last) continue;
                    getSelection().collapse(last, last.data.trimEnd().length);
                    document.execCommand('insertText', false, 'Ω');
                }",
            );
            assert!(viewer.sync());
            let (old, new) = (formatted::Document::new(&original), viewer.editor.text());
            let new = formatted::Document::new(&new);
            for (old, new) in old.unwrap().blocks().zip(new.unwrap().blocks()) {
                let new = new.replacen('Ω', "", 1);
                assert_eq!(old, new, "{}", path.display());
            }
            viewer.formatted.take();
            viewer.editor.load(&original, path);
            let all = formatted::Document::new(&original)
                .unwrap()
                .blocks()
                .count();
            println!("DOCS {now} of {all} locked: {}", path.display());
            (count, blocks, locked) = (count + 1, blocks + all, locked + now);
        }
        println!("DOCS {count} documents, {locked} of {blocks} blocks locked");
    }
}
