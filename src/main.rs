mod editor;
mod pages;
mod pdf;
mod render;
mod source;
mod webkit;

use editor::Editor;
use gtk::prelude::*;
use gtk::{gio, glib};
use pages::Pages;
use source::LineEnding;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use webkit::WebView;

const APP_ID: &str = "local.MarkdownViewer";
const APP_NAME: &str = "Markdown Viewer";
const EXTENSIONS: [&str; 4] = ["md", "markdown", "mdown", "mkd"];

fn main() -> glib::ExitCode {
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_OPEN);
    app.connect_startup(|app| {
        for (action, keys) in [
            ("win.open", &["<Ctrl>o"][..]),
            ("win.save", &["<Ctrl>s"]),
            ("win.edit", &["<Ctrl>e"]),
            ("win.pages", &["F9"]),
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
                Some(path) => viewer.open(&path),
                None => viewer.show_error("Only local files can be opened."),
            }
        }
    });
    app.run()
}

struct Viewer {
    window: gtk::ApplicationWindow,
    header: gtk::HeaderBar,
    stack: gtk::Stack,
    web: WebView,
    pages: Rc<Pages>,
    editor: Editor,
    print: gio::SimpleAction,
    reload: gio::SimpleAction,
    save: gio::SimpleAction,
    /// Whether the editor is shown instead of the preview.
    edit: gio::SimpleAction,
    /// Whether the preview is shown as printed pages.
    paged: gio::SimpleAction,
    /// Counts page layouts, to recognise outdated ones.
    layout: Cell<u32>,
    path: RefCell<Option<PathBuf>>,
    /// The file's contents when last read or written.
    on_disk: RefCell<Vec<u8>>,
    line_ending: Cell<LineEnding>,
    /// Whether the text has changed since the preview was rendered.
    stale: Cell<bool>,
}

impl Viewer {
    fn new(app: &gtk::Application) -> Rc<Self> {
        let open = gtk::Button::with_label("Open");
        open.set_tooltip_text(Some("Open a file (Ctrl+O)"));
        open.set_action_name(Some("win.open"));

        let reload =
            gtk::Button::from_icon_name(Some("view-refresh-symbolic"), gtk::IconSize::Button);
        reload.set_tooltip_text(Some("Reload the file from disk (Ctrl+R or F5)"));
        reload.set_action_name(Some("win.reload"));

        let edit = gtk::ToggleButton::with_label("Edit");
        edit.set_tooltip_text(Some("Switch between editing and preview (Ctrl+E)"));
        edit.set_action_name(Some("win.edit"));

        let paged = gtk::ToggleButton::with_label("Pages");
        paged.set_tooltip_text(Some(
            "Show the preview as printed pages (F9)\nTurn off to click links and select text",
        ));
        paged.set_action_name(Some("win.pages"));

        let save = gtk::Button::with_label("Save");
        save.set_tooltip_text(Some("Save (Ctrl+S)"));
        save.set_action_name(Some("win.save"));

        let print =
            gtk::Button::from_icon_name(Some("document-print-symbolic"), gtk::IconSize::Button);
        print.set_tooltip_text(Some("Print (Ctrl+P)"));
        print.set_action_name(Some("win.print"));

        let about = gtk::Button::from_icon_name(Some("help-about-symbolic"), gtk::IconSize::Button);
        about.set_tooltip_text(Some("About"));
        about.set_action_name(Some("win.about"));

        let header = gtk::HeaderBar::new();
        header.set_show_close_button(true);
        header.set_title(Some(APP_NAME));
        header.pack_start(&open);
        header.pack_start(&reload);
        header.pack_start(&edit);
        header.pack_start(&save);
        header.pack_end(&about);
        header.pack_end(&print);
        header.pack_end(&paged);

        let web = WebView::new();
        let pages = Pages::new();
        let editor = Editor::new();
        let stack = gtk::Stack::new();
        stack.add(web.widget());
        stack.add(pages.widget());
        stack.add(editor.widget());
        let window = gtk::ApplicationWindow::new(app);
        window.set_default_size(1080, 1000);
        window.set_icon_name(Some("text-x-generic"));
        window.set_titlebar(Some(&header));
        window.add(&stack);

        let viewer = Rc::new(Self {
            window,
            header,
            stack,
            web,
            pages,
            editor,
            print: gio::SimpleAction::new("print", None),
            reload: gio::SimpleAction::new("reload", None),
            save: gio::SimpleAction::new("save", None),
            edit: gio::SimpleAction::new_stateful("edit", None, &false.to_variant()),
            paged: gio::SimpleAction::new_stateful("pages", None, &true.to_variant()),
            layout: Cell::new(0),
            path: RefCell::new(None),
            on_disk: RefCell::default(),
            line_ending: Cell::default(),
            stale: Cell::new(false),
        });
        viewer.add_actions();

        let weak = Rc::downgrade(&viewer);
        viewer.web.connect_navigation(move |uri, clicked| {
            weak.upgrade().is_some_and(|v| v.navigate(uri, clicked))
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
            }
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
            &render::message("No document open", "Press Open to choose a Markdown file."),
            "about:blank",
        );
        viewer.window.show_all();
        viewer
    }

    fn add_actions(self: &Rc<Self>) {
        self.print.set_enabled(false);
        self.reload.set_enabled(false);
        self.save.set_enabled(false);
        self.edit.set_enabled(false);
        self.paged.set_enabled(false);
        self.add_action(&self.print, Self::print);
        self.add_action(&self.reload, Self::reload);
        self.add_action(&self.save, |v| {
            v.save();
        });
        self.add_action(&self.edit, |v| v.set_editing(!v.is_editing()));
        self.add_action(&self.paged, |v| v.set_paged(!v.is_paged()));
        for (name, run) in [
            ("open", Self::choose_file as fn(&Self)),
            ("about", Self::show_about),
            ("zoom-in", |v| v.set_zoom((v.web.zoom() * 1.1).min(5.0))),
            ("zoom-out", |v| v.set_zoom((v.web.zoom() / 1.1).max(0.3))),
            ("zoom-reset", |v| v.set_zoom(1.0)),
            ("close", |v| v.window.close()),
        ] {
            self.add_action(&gio::SimpleAction::new(name, None), run);
        }
    }

    fn add_action(self: &Rc<Self>, action: &gio::SimpleAction, run: fn(&Self)) {
        let weak = Rc::downgrade(self);
        action.connect_activate(move |_, _| {
            if let Some(viewer) = weak.upgrade() {
                run(&viewer);
            }
        });
        self.window.add_action(action);
    }

    fn choose_file(&self) {
        let dialog = gtk::FileChooserNative::new(
            Some("Open Markdown File"),
            Some(&self.window),
            gtk::FileChooserAction::Open,
            Some("Open"),
            Some("Cancel"),
        );
        let markdown = gtk::FileFilter::new();
        markdown.set_name(Some("Markdown files"));
        for extension in EXTENSIONS {
            markdown.add_pattern(&format!("*.{extension}"));
            markdown.add_pattern(&format!("*.{}", extension.to_uppercase()));
        }
        dialog.add_filter(markdown);
        let all = gtk::FileFilter::new();
        all.set_name(Some("All files"));
        all.add_pattern("*");
        dialog.add_filter(all);

        if let Some(folder) = self.path.borrow().as_deref().and_then(Path::parent) {
            dialog.set_current_folder(folder);
        }
        if dialog.run() == gtk::ResponseType::Accept
            && let Some(path) = dialog.filename()
        {
            self.open(&path);
        }
    }

    /// Opens a file in the preview, unless the user wants to keep unsaved
    /// changes to the current one.
    fn open(&self, path: &Path) {
        if self.confirm_unsaved() && self.load(path) {
            self.set_editing(false);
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
        let decoded = source::decode(&bytes);
        self.reload.set_enabled(true);
        self.edit.set_enabled(decoded.is_some());
        let (text, line_ending) = decoded.unwrap_or_default();
        if self.path.replace(Some(path.to_owned())).as_deref() != Some(path) {
            self.pages.clear();
        }
        self.on_disk.replace(bytes);
        self.line_ending.set(line_ending);
        self.editor.load(&text);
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

    fn show_preview(&self) {
        if self.is_paged() {
            self.stack.set_visible_child(self.pages.widget());
            self.pages.focus();
        } else {
            self.stack.set_visible_child(self.web.widget());
            self.web.widget().grab_focus();
        }
    }

    /// Prints the preview in the background to find out what its pages are.
    fn lay_out_pages(self: &Rc<Self>) {
        if self.path.borrow().is_none() {
            return;
        }
        let layout = self.layout.get() + 1;
        self.layout.set(layout);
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
            let Some(viewer) = weak.upgrade().filter(|v| v.layout.get() == layout) else {
                return;
            };
            let pages = result
                .map_err(|error| error.to_string())
                .and_then(|()| data.map_err(|error| error.to_string()))
                .and_then(|data| pdf::pages(data).map_err(|error| error.to_string()));
            match pages {
                Ok(pages) => viewer.pages.show(pages),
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
        self.paged.set_enabled(!editing);
        if editing {
            self.stack.set_visible_child(self.editor.widget());
            self.editor.focus();
        } else {
            // An up-to-date preview keeps its scroll position.
            if self.stale.replace(false) {
                self.render();
            }
            self.show_preview();
        }
    }

    fn render(&self) {
        let text = if self.edit.is_enabled() {
            self.editor.text()
        } else {
            String::from_utf8_lossy(&self.on_disk.borrow()).into_owned()
        };
        if let Some(path) = self.path.borrow().as_ref() {
            let uri = gio::File::for_path(path).uri();
            self.web.load_html(&render::document(&text), &uri);
        }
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
        if target == "about:blank" || current.is_some_and(|c| c == target) {
            return true;
        }
        if clicked {
            match gio::File::for_uri(target).path() {
                Some(path) if is_markdown(&path) => {
                    // Opening may ask about unsaved changes, which has to wait
                    // until the web view has its answer.
                    let viewer = self.clone();
                    glib::idle_add_local_once(move || viewer.open(&path));
                }
                _ => {
                    let time = gtk::current_event_time();
                    if let Err(error) = gtk::show_uri_on_window(Some(&self.window), uri, time) {
                        self.show_error(&format!("Could not open {uri}: {error}"));
                    }
                }
            }
        }
        false
    }

    fn show_about(&self) {
        let dialog = gtk::AboutDialog::new();
        dialog.set_transient_for(Some(&self.window));
        dialog.set_modal(true);
        dialog.set_logo_icon_name(Some("text-x-generic"));
        dialog.set_program_name(APP_NAME);
        dialog.set_version(Some(env!("CARGO_PKG_VERSION")));
        dialog.set_comments(Some(&format!(
            "Commit: {}\nBuilt: {}",
            env!("MARKDOWN_VIEWER_COMMIT"),
            build_time()
        )));
        dialog.connect_response(|dialog, _| dialog.close());
        dialog.show();
    }

    fn show_error(&self, text: &str) {
        error_dialog(&self.window, text);
    }
}

/// The state of an on/off action.
fn is_on(action: &gio::SimpleAction) -> bool {
    action.state().and_then(|s| s.get()).unwrap_or(false)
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

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_lowercase().as_str()))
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

    /// Saves a picture of the window, if `SCREENSHOTS` names a folder for it.
    fn screenshot(viewer: &Viewer, name: &str) {
        let Some(folder) = std::env::var_os("SCREENSHOTS") else {
            return;
        };
        let (width, height) = viewer.window.size();
        let format = gtk::cairo::Format::Rgb24;
        let mut surface = gtk::cairo::ImageSurface::create(format, width, height).unwrap();
        viewer
            .window
            .draw(&gtk::cairo::Context::new(&surface).unwrap());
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

    #[test]
    #[ignore = "needs a display"]
    fn edits_and_saves() {
        gtk::init().unwrap();
        let app = gtk::Application::new(None, gio::ApplicationFlags::NON_UNIQUE);
        app.register(gio::Cancellable::NONE).unwrap();
        let folder = std::env::temp_dir().join(format!("markdown-viewer-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("test.md");
        std::fs::write(&path, "# One\r\n").unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();

        let viewer = Viewer::new(&app);
        // Tests run on a worker thread, but WebKit would destroy its shared
        // context on the main thread at exit, and abort. Keep it alive instead.
        let context: glib::Object = viewer.web.widget().property("web-context");
        std::mem::forget(context);
        let run = |name: &str| viewer.window.lookup_action(name).unwrap().activate(None);
        let buffer = || {
            let scroller = viewer.editor.widget().clone();
            let view = scroller.downcast::<gtk::Bin>().unwrap().child().unwrap();
            view.downcast::<gtk::TextView>().unwrap().buffer().unwrap()
        };
        let append = |text: &str| buffer().insert(&mut buffer().end_iter(), text);
        assert!(!viewer.edit.is_enabled() && !viewer.reload.is_enabled());

        viewer.open(&path);
        settle();
        assert!(!viewer.is_editing() && !viewer.save.is_enabled());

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
        screenshot(&viewer, "pages");
        run("zoom-reset");
        run("pages");
        assert_eq!(
            viewer.stack.visible_child().as_ref(),
            Some(viewer.web.widget())
        );
        run("pages");
        // Another file starts at the top.
        let other = folder.join("other.md");
        std::fs::write(&other, "# Short").unwrap();
        viewer.open(&other);
        settle();
        settle();
        assert_eq!(viewer.pages.state(), (1, Some(0), 0.0));
        std::fs::write(&path, section.repeat(4)).unwrap();
        viewer.open(&path);
        settle();
        settle();
        settle();
        let count = viewer.pages.state().0 as i32;
        viewer.pages.click(count - 2);
        settle();
        assert_eq!(viewer.pages.state().1, Some(count - 2));
        screenshot(&viewer, "long");

        // Files that cannot be saved faithfully are only shown.
        std::fs::write(&path, b"caf\xe9").unwrap();
        run("edit");
        run("reload");
        assert!(!viewer.is_editing() && !viewer.edit.is_enabled());

        run("close");
        settle();
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
