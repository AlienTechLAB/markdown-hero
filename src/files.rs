//! A tree of the files in a folder. Folders are read when they are expanded,
//! and then watched for changes.

use crate::editor::is_dark;
use gtk::glib::translate::*;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

pub const MARKDOWN: [&str; 4] = ["md", "markdown", "mdown", "mkd"];
pub const IMAGES: [(&str, &str); 6] = [
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("svg", "image/svg+xml"),
    ("drawio", DIAGRAM),
    ("dio", DIAGRAM),
];

/// The media type of draw.io files.
const DIAGRAM: &str = "application/vnd.jgraph.mxfile";

/// How long to wait for more changes before reading a folder again.
const CHANGE_DELAY: Duration = Duration::from_millis(200);

// Columns of the tree.
const ICON: u32 = 0;
const NAME: u32 = 1;
const ENABLED: u32 = 2;
/// An `Option<Entry>`, which is `None` for a remark instead of a file.
const ENTRY: u32 = 3;

pub fn is_markdown(path: &Path) -> bool {
    extension(path).is_some_and(|e| MARKDOWN.contains(&e.as_str()))
}

/// The media type, if this is an image that can be shown.
pub fn image_type(path: &Path) -> Option<&'static str> {
    let extension = extension(path)?;
    let image = IMAGES.iter().find(|(e, _)| *e == extension)?;
    Some(image.1)
}

/// Whether this is a draw.io file.
pub fn is_diagram(path: &Path) -> bool {
    image_type(path) == Some(DIAGRAM)
}

pub fn is_supported(path: &Path) -> bool {
    is_markdown(path) || image_type(path).is_some() || is_text(path)
}

/// Whether a file starts with something that looks like text.
fn is_text(path: &Path) -> bool {
    // Other kinds, such as pipes, could block forever.
    if !path.is_file() {
        return false;
    }
    let mut start = Vec::new();
    let read = File::open(path).and_then(|file| file.take(4096).read_to_end(&mut start));
    if read.is_err() || start.contains(&0) {
        return false;
    }
    match std::str::from_utf8(&start) {
        Ok(_) => true,
        // A character may have been cut in half at the end.
        Err(error) => error.error_len().is_none(),
    }
}

fn extension(path: &Path) -> Option<String> {
    Some(path.extension()?.to_str()?.to_lowercase())
}

/// Gives a file or folder another name in the same folder, and returns its new
/// path, or else what is wrong.
pub fn rename(old: &Path, name: &str) -> Result<PathBuf, String> {
    if name.trim().is_empty() {
        return Err("the name is empty".into());
    }
    if name.contains('/') {
        return Err("a name cannot contain a slash".into());
    }
    if name == "." || name == ".." {
        return Err(format!("{name} has a special meaning"));
    }
    let new = old.with_file_name(name);
    // Renaming would replace an existing file without asking.
    if new.symlink_metadata().is_ok() && !is_same(old, &new) {
        return Err(format!("{name} already exists"));
    }
    match std::fs::rename(old, &new) {
        Ok(()) => Ok(new),
        Err(error) => Err(error.to_string()),
    }
}

/// Whether two names that only differ in case are the same file, as on USB
/// sticks. Such a name can be changed.
fn is_same(old: &Path, new: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let lowercase = |path: &Path| path.to_string_lossy().to_lowercase();
    let (Ok(a), Ok(b)) = (old.symlink_metadata(), new.symlink_metadata()) else {
        return false;
    };
    // Files with several names in a folder are different files to the user.
    let has_one_name = a.is_dir() || a.nlink() == 1;
    has_one_name && (a.dev(), a.ino()) == (b.dev(), b.ino()) && lowercase(old) == lowercase(new)
}

/// The new path of something that was renamed itself, or that is in a folder
/// that was.
pub fn renamed(path: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(old).ok()?;
    // Joining an empty path would add a slash.
    Some(if rest.as_os_str().is_empty() {
        new.to_owned()
    } else {
        new.join(rest)
    })
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    path: PathBuf,
    is_folder: bool,
    /// Whether it can be opened.
    is_enabled: bool,
}

impl Entry {
    fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str());
        name.to_string_lossy().into_owned()
    }

    fn icon(&self) -> &'static str {
        if self.is_folder {
            "folder-symbolic"
        } else if image_type(&self.path).is_some() {
            "image-x-generic-symbolic"
        } else {
            "text-x-generic-symbolic"
        }
    }
}

/// Lists a folder without its hidden files, with subfolders first.
fn list(folder: &Path) -> std::io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for file in std::fs::read_dir(folder)? {
        let file = file?;
        if !file.file_name().as_encoded_bytes().starts_with(b".") {
            let path = file.path();
            let is_folder = path.is_dir();
            entries.push(Entry {
                is_folder,
                is_enabled: is_folder || is_supported(&path),
                path,
            });
        }
    }
    entries.sort_by_cached_key(|e| (Reverse(e.is_folder), e.name().to_lowercase(), e.name()));
    Ok(entries)
}

/// A folder whose contents are in the tree.
struct Folder {
    /// Its row, or `None` for the root.
    row: Option<gtk::TreeRowReference>,
    /// Reports changes for as long as it exists.
    _monitor: Option<gio::FileMonitor>,
    /// Whether a change is waiting to be handled.
    changed: bool,
}

/// Takes the file or folder that the pointer is on, if any.
type Hover = dyn Fn(Option<&Path>);

pub struct Files {
    panel: gtk::Box,
    /// The name of the folder, above its files.
    title: gtk::Label,
    view: gtk::TreeView,
    column: gtk::TreeViewColumn,
    name: gtk::CellRendererText,
    store: gtk::TreeStore,
    root: RefCell<Option<PathBuf>>,
    folders: RefCell<HashMap<PathBuf, Folder>>,
    /// Files with unsaved changes.
    changed: Rc<RefCell<HashSet<PathBuf>>>,
    menu: gtk::Menu,
    /// What the menu was opened for.
    menu_path: RefCell<Option<PathBuf>>,
    /// The last two rows that were pressed, and whether they were expanded then.
    pressed: RefCell<[Option<(PathBuf, bool)>; 2]>,
    /// What was clicked twice, until its name can be edited.
    rename_due: RefCell<Option<PathBuf>>,
    /// What has its name edited.
    renaming: Rc<RefCell<Option<PathBuf>>>,
    /// Where the pointer is in the view.
    pointer: Cell<Option<(i32, i32)>>,
    /// The file or folder there.
    hovered: RefCell<Option<PathBuf>>,
    /// Called when that changes.
    hover: Box<Hover>,
}

impl Files {
    /// Calls `open` with each file the user picks, `reveal` with each file or
    /// folder to show in the file manager, `rename` with each one that is given
    /// another name, and `hover` with the one that the pointer is on whenever
    /// that changes.
    pub fn new(
        open: impl Fn(&Path) + 'static,
        reveal: impl Fn(&Path) + 'static,
        rename: impl Fn(&Path, &str) + 'static,
        hover: impl Fn(Option<&Path>) + 'static,
    ) -> Rc<Self> {
        let store = gtk::TreeStore::new(&[
            glib::Type::STRING,
            glib::Type::STRING,
            glib::Type::BOOL,
            glib::BoxedAnyObject::static_type(),
        ]);
        let view = gtk::TreeView::with_model(&store);
        view.set_headers_visible(false);
        view.set_activate_on_single_click(true);
        view.set_enable_search(true);
        view.set_search_column(NAME as i32);

        let column = gtk::TreeViewColumn::new();
        let icon = gtk::CellRendererPixbuf::new();
        icon.set_padding(4, 4);
        TreeViewColumnExt::pack_start(&column, &icon, false);
        TreeViewColumnExt::add_attribute(&column, &icon, "icon-name", ICON as i32);
        TreeViewColumnExt::add_attribute(&column, &icon, "sensitive", ENABLED as i32);
        let name = gtk::CellRendererText::new();
        name.set_ellipsize(pango::EllipsizeMode::Middle);
        TreeViewColumnExt::pack_start(&column, &name, true);
        TreeViewColumnExt::add_attribute(&column, &name, "text", NAME as i32);
        // Files with unsaved changes are red, and so are the folders they are in.
        let changed: Rc<RefCell<HashSet<PathBuf>>> = Rc::default();
        let (paths, tree) = (changed.clone(), view.downgrade());
        let renaming: Rc<RefCell<Option<PathBuf>>> = Rc::default();
        let edited = renaming.clone();
        let color = move |_: &gtk::TreeViewColumn,
                          name: &gtk::CellRenderer,
                          model: &gtk::TreeModel,
                          iter: &gtk::TreeIter| {
            let entry = entry(model, iter);
            // Names of files that cannot be opened can still be edited.
            let is_sensitive = entry.as_ref().is_some_and(|entry| {
                entry.is_enabled || edited.borrow().as_ref() == Some(&entry.path)
            });
            name.set_property("sensitive", is_sensitive);
            let is_changed = entry
                .is_some_and(|entry| paths.borrow().iter().any(|p| p.starts_with(&entry.path)));
            // Unlike the property for the colour, this also works when selected.
            let attributes = pango::AttrList::new();
            if is_changed {
                let is_dark = tree.upgrade().is_some_and(|tree| is_dark(&tree));
                let (red, other) = if is_dark {
                    (0xffff, 0x6b6b)
                } else {
                    (0xd0d0, 0x0a0a)
                };
                attributes.insert(pango::AttrColor::new_foreground(red, other, other));
            }
            name.set_property("attributes", attributes);
        };
        TreeViewColumnExt::set_cell_data_func(&column, &name, Some(Box::new(color)));
        view.append_column(&column);
        // The usual selection colour would make red names hard to read.
        view.style_context().add_class("files");
        // Names are shortened to fit, so show them in full on hover.
        view.set_has_tooltip(true);
        view.connect_query_tooltip(|view, x, y, _, tooltip| {
            let (x, y) = view.convert_widget_to_bin_window_coords(x, y);
            let entry = view
                .path_at_pos(x, y)
                .and_then(|(path, ..)| path)
                .and_then(|path| entry_at(&view.model()?, &path));
            tooltip.set_text(entry.as_ref().map(Entry::name).as_deref());
            entry.is_some()
        });
        view.selection()
            .set_select_function(Some(Box::new(|_, model, path, _| {
                entry_at(model, path).is_some_and(|e| e.is_enabled)
            })));

        let scroller = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.add(&view);

        let title = gtk::Label::new(None);
        title.set_xalign(0.0);
        title.set_ellipsize(pango::EllipsizeMode::Middle);
        let attributes = pango::AttrList::new();
        attributes.insert(pango::AttrInt::new_weight(pango::Weight::Bold));
        title.set_attributes(Some(&attributes));
        title.set_margin_start(8);
        title.set_margin_end(8);
        title.set_margin_top(6);
        title.set_margin_bottom(6);
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        panel.add(&title);
        panel.pack_start(&scroller, true, true, 0);

        let open_folder = gtk::MenuItem::with_label("Open Containing Folder");
        let copy_path = gtk::MenuItem::with_label("Copy Path");
        let copy_relative = gtk::MenuItem::with_label("Copy Relative Path");
        let menu = gtk::Menu::new();
        menu.append(&open_folder);
        menu.append(&gtk::SeparatorMenuItem::new());
        menu.append(&copy_path);
        menu.append(&copy_relative);
        menu.show_all();
        menu.set_property("attach-widget", &view);

        let files = Rc::new(Self {
            panel,
            title,
            view,
            column,
            name,
            store,
            root: RefCell::default(),
            folders: RefCell::default(),
            changed,
            menu,
            menu_path: RefCell::default(),
            pressed: RefCell::default(),
            rename_due: RefCell::default(),
            renaming,
            pointer: Cell::default(),
            hovered: RefCell::default(),
            hover: Box::new(hover),
        });
        let weak = Rc::downgrade(&files);
        open_folder.connect_activate(move |_| {
            let path = weak.upgrade().and_then(|files| files.menu_path.take());
            if let Some(path) = path {
                reveal(&path);
            }
        });
        let weak = Rc::downgrade(&files);
        copy_path.connect_activate(move |_| {
            let path = weak.upgrade().and_then(|files| files.menu_path.take());
            if let Some(path) = path {
                copy(&path);
            }
        });
        let weak = Rc::downgrade(&files);
        copy_relative.connect_activate(move |_| {
            if let Some(files) = weak.upgrade()
                && let Some(path) = files.menu_path.take()
            {
                copy(files.relative(&path));
            }
        });
        files.connect_pointer();
        files.connect_double_click();
        let weak = Rc::downgrade(&files);
        files.name.connect_editing_canceled(move |_| {
            if let Some(files) = weak.upgrade() {
                files.renaming.take();
            }
        });
        let (weak, rename) = (Rc::downgrade(&files), Rc::new(rename));
        files.name.connect_edited(move |_, _, name| {
            let path = weak.upgrade().and_then(|files| files.renaming.take());
            if let Some(path) = path {
                // The view is still busy with the end of editing.
                let (rename, name) = (rename.clone(), name.to_owned());
                glib::idle_add_local_once(move || rename(&path, &name));
            }
        });
        let weak = Rc::downgrade(&files);
        files.view.connect_test_expand_row(move |_, iter, _| {
            if let Some(files) = weak.upgrade()
                && let Some(entry) = files.entry(iter)
            {
                files.load(&entry.path, Some(iter));
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&files);
        files.view.connect_row_activated(move |view, path, _| {
            // The second click is not for opening.
            if weak
                .upgrade()
                .is_none_or(|files| files.rename_due.borrow().is_some())
            {
                return;
            }
            match view.model().and_then(|model| entry_at(&model, path)) {
                Some(entry) if entry.is_folder => {
                    if !view.collapse_row(path) {
                        view.expand_row(path, false);
                    }
                }
                Some(entry) if entry.is_enabled => open(&entry.path),
                _ => {}
            }
        });
        files
    }

    /// Follows the pointer, and opens the menu.
    fn connect_pointer(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.view.connect_motion_notify_event(move |view, event| {
            if let Some(files) = weak.upgrade()
                && event.window() == view.bin_window()
            {
                let (x, y) = event.position();
                let place = view.convert_bin_window_to_widget_coords(x as i32, y as i32);
                files.pointer.set(Some(place));
                files.update_hovered();
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(self);
        self.view.connect_leave_notify_event(move |_, event| {
            // Opening the menu counts as leaving, but its path stays of interest.
            if let Some(files) = weak.upgrade()
                && event.mode() == gdk::CrossingMode::Normal
            {
                files.pointer.set(None);
                files.update_hovered();
            }
            glib::Propagation::Proceed
        });
        // Afterwards, the pointer may be anywhere. It is found when it moves.
        let weak = Rc::downgrade(self);
        self.menu.connect_deactivate(move |_| {
            if let Some(files) = weak.upgrade() {
                files.pointer.set(None);
                files.update_hovered();
            }
        });
        // Scrolling moves the rows, but not the pointer.
        if let Some(adjustment) = self.view.vadjustment() {
            let weak = Rc::downgrade(self);
            adjustment.connect_value_changed(move |_| {
                if let Some(files) = weak.upgrade() {
                    files.update_hovered();
                }
            });
        }

        let weak = Rc::downgrade(self);
        self.view.connect_button_press_event(move |view, event| {
            if let Some(files) = weak.upgrade()
                && event.triggers_context_menu()
                && event.window() == view.bin_window()
            {
                let (x, y) = event.position();
                let row = view.path_at_pos(x as i32, y as i32);
                let entry = row
                    .and_then(|(path, ..)| path)
                    .and_then(|path| entry_at(files.store.upcast_ref(), &path));
                if let Some(entry) = entry {
                    files.menu_path.replace(Some(entry.path));
                    files.menu.popup_at_pointer(Some(event));
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        // The keyboard has a key for the menu, too.
        let weak = Rc::downgrade(self);
        self.view.connect_popup_menu(move |view| {
            let Some(files) = weak.upgrade() else {
                return false;
            };
            let (Some(path), _) = view.cursor() else {
                return false;
            };
            let (Some(entry), Some(window)) =
                (entry_at(files.store.upcast_ref(), &path), view.bin_window())
            else {
                return false;
            };
            files.menu_path.replace(Some(entry.path));
            let area = view.cell_area(Some(&path), view.column(0).as_ref());
            let (below, above) = (gdk::Gravity::SouthWest, gdk::Gravity::NorthWest);
            files.menu.popup_at_rect(&window, &area, below, above, None);
            true
        });
    }

    /// Edits a name when it is clicked twice.
    fn connect_double_click(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.view.connect_button_press_event(move |view, event| {
            let Some(files) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if event.button() != gdk::BUTTON_PRIMARY || event.window() != view.bin_window() {
                return glib::Propagation::Proceed;
            }
            let (x, y) = event.position();
            let row = view
                .path_at_pos(x as i32, y as i32)
                .and_then(|(path, ..)| path);
            // Not on the arrow before it, which expands folders.
            let row =
                row.filter(|row| x as i32 >= view.cell_area(Some(row), Some(&files.column)).x());
            let pressed = row.and_then(|row| {
                let entry = entry_at(files.store.upcast_ref(), &row)?;
                Some((entry.path, view.row_expanded(&row)))
            });
            match event.event_type() {
                gdk::EventType::ButtonPress => {
                    let mut last = files.pressed.borrow_mut();
                    last.rotate_left(1);
                    last[1] = pressed;
                }
                gdk::EventType::DoubleButtonPress => {
                    if let Some((path, _)) = pressed {
                        files.rename_due.replace(Some(path));
                    }
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(self);
        self.view.connect_button_release_event(move |_, _| {
            if let Some(files) = weak.upgrade()
                && files.rename_due.borrow().is_some()
            {
                // The view has to handle the click first.
                glib::idle_add_local_once(move || {
                    if let Some(path) = files.rename_due.take() {
                        files.restore_pressed(&path);
                        files.start_renaming(&path);
                    }
                });
            }
            glib::Propagation::Proceed
        });
    }

    /// Undoes what the first of two clicks did to a folder.
    fn restore_pressed(self: &Rc<Self>, path: &Path) {
        let [first, _] = self.pressed.take();
        if let Some((_, was_expanded)) = first.filter(|(pressed, _)| pressed == path)
            && let Some(row) = self.find(path).and_then(|iter| self.store.path(&iter))
        {
            if was_expanded {
                self.view.expand_row(&row, false);
            } else {
                self.view.collapse_row(&row);
            }
        }
    }

    /// Lets the user edit a name in its row.
    fn start_renaming(self: &Rc<Self>, path: &Path) {
        let Some(iter) = self.find(path) else {
            return;
        };
        let (Some(row), Some(entry)) = (self.store.path(&iter), self.entry(&iter)) else {
            return;
        };
        self.renaming.replace(Some(entry.path.clone()));
        // Otherwise, a single click would edit the name, too.
        self.name.set_editable(true);
        TreeViewExt::set_cursor_on_cell(
            &self.view,
            &row,
            Some(&self.column),
            Some(&self.name),
            true,
        );
        self.name.set_editable(false);
        // Most often, the extension stays.
        if let Some(editor) = self.name_editor()
            && !entry.is_folder
            && let Some(stem) = entry.path.file_stem()
        {
            let length = stem.to_string_lossy().chars().count();
            editor.select_region(0, length as i32);
        }
    }

    /// The field in which a name is being edited.
    fn name_editor(&self) -> Option<gtk::Entry> {
        let area = CellLayoutExt::area(&self.column)?;
        area.edit_widget()?.downcast().ok()
    }

    pub fn is_renaming(&self) -> bool {
        self.name_editor().is_some()
    }

    /// Types another name for a file, and presses Enter.
    #[cfg(test)]
    pub fn type_name(self: &Rc<Self>, file: &Path, name: &str) {
        self.start_renaming(file);
        let editor = self.name_editor().unwrap();
        editor.set_text(name);
        editor.emit_activate();
    }

    /// Follows a file or folder that has another name now. Folders in it stay
    /// expanded.
    pub fn follow(self: &Rc<Self>, old: &Path, new: &Path) {
        let folders = self.folders.borrow();
        let mut expanded: Vec<_> = folders
            .iter()
            .filter(|(path, _)| path.starts_with(old))
            .filter(|(_, folder)| {
                let row = folder.row.as_ref().and_then(|row| row.path());
                row.is_some_and(|row| self.view.row_expanded(&row))
            })
            .filter_map(|(path, _)| renamed(path, old, new))
            .collect();
        drop(folders);
        // Outer folders come first.
        expanded.sort();
        if let Some(folder) = new.parent() {
            self.update(folder);
        }
        for path in expanded {
            if let Some(row) = self.find(&path).and_then(|iter| self.store.path(&iter)) {
                self.view.expand_row(&row, false);
            }
        }
        self.update_hovered();
    }

    /// The path from the folder that is shown.
    fn relative<'a>(&self, path: &'a Path) -> &'a Path {
        let root = self.root.borrow();
        root.as_ref()
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path)
    }

    /// Finds out what the pointer is on, as either may have moved.
    fn update_hovered(&self) {
        let entry = self.pointer.get().and_then(|(x, y)| {
            let (x, y) = self.view.convert_widget_to_bin_window_coords(x, y);
            let (path, ..) = self.view.path_at_pos(x, y)?;
            entry_at(self.store.upcast_ref(), &path?)
        });
        let path = entry.map(|entry| entry.path);
        if *self.hovered.borrow() != path {
            (self.hover)(path.as_deref());
            self.hovered.replace(path);
        }
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.panel.upcast_ref()
    }

    pub fn set_changed(&self, changed: HashSet<PathBuf>) {
        if *self.changed.borrow() != changed {
            self.changed.replace(changed);
            self.view.queue_draw();
        }
    }

    #[cfg(test)]
    pub fn title(&self) -> String {
        self.title.text().into()
    }

    #[cfg(test)]
    pub fn changed(&self) -> Vec<PathBuf> {
        let mut changed: Vec<_> = self.changed.borrow().iter().cloned().collect();
        changed.sort();
        changed
    }

    pub fn focus(&self) {
        self.view.grab_focus();
    }

    pub fn set_root(self: &Rc<Self>, folder: &Path) {
        self.folders.take();
        self.store.clear();
        let name = folder.file_name().unwrap_or(folder.as_os_str());
        self.title.set_text(&name.to_string_lossy());
        self.title.set_tooltip_text(folder.to_str());
        self.root.replace(Some(folder.to_owned()));
        self.load(folder, None);
    }

    /// Selects a file, expanding the folders that lead to it. If it is not in
    /// the current folder, its own folder becomes the current one.
    pub fn show(self: &Rc<Self>, file: &Path) {
        let is_inside = |root: &PathBuf| file.starts_with(root);
        if !self.root.borrow().as_ref().is_some_and(is_inside) {
            self.set_root(file.parent().unwrap_or(Path::new("/")));
        }
        match self.find(file) {
            Some(iter) => {
                let path = self.store.path(&iter);
                let column = gtk::TreeViewColumn::NONE;
                self.view
                    .scroll_to_cell(path.as_ref(), column, false, 0.0, 0.0);
                // The cursor also selects the row, and starts keyboard use there.
                if let Some(path) = path {
                    self.view.set_cursor(&path, column, false);
                }
            }
            None => self.view.selection().unselect_all(),
        }
    }

    pub fn unselect(&self) {
        self.view.selection().unselect_all();
    }

    /// Finds a file's row, expanding the folders that lead to it.
    fn find(self: &Rc<Self>, file: &Path) -> Option<gtk::TreeIter> {
        let root = self.root.borrow().clone()?;
        let mut path = root.clone();
        let mut found = None;
        for name in file.strip_prefix(&root).ok()? {
            if let Some(folder) = &found {
                self.view.expand_row(&self.store.path(folder)?, false);
            }
            path.push(name);
            found = self
                .children(found.as_ref())
                .find(|iter| self.entry(iter).is_some_and(|e| e.path == path));
            found.as_ref()?;
        }
        found
    }

    fn entry(&self, iter: &gtk::TreeIter) -> Option<Entry> {
        entry(self.store.upcast_ref(), iter)
    }

    fn children(
        &self,
        parent: Option<&gtk::TreeIter>,
    ) -> impl Iterator<Item = gtk::TreeIter> + use<> {
        let store = self.store.clone();
        std::iter::successors(store.iter_children(parent), move |iter| {
            let mut next = *iter;
            // The binding's iter_next changes `next` through a shared
            // reference, which optimised builds assume cannot happen.
            // SAFETY: `next` is a valid row of this store, and mutable.
            let found = unsafe {
                gtk::ffi::gtk_tree_model_iter_next(
                    store.upcast_ref::<gtk::TreeModel>().to_glib_none().0,
                    next.to_glib_none_mut().0,
                )
            };
            (found != glib::ffi::GFALSE).then_some(next)
        })
    }

    /// Reads a folder into the tree, unless that has been done already.
    fn load(self: &Rc<Self>, folder: &Path, row: Option<&gtk::TreeIter>) {
        if self.folders.borrow().contains_key(folder) {
            return;
        }
        let monitor = gio::File::for_path(folder)
            .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            .ok();
        if let Some(monitor) = &monitor {
            let weak = Rc::downgrade(self);
            let folder = folder.to_owned();
            monitor.connect_changed(move |_, _, _, event| {
                // Files that are being written to, like logs, change a lot.
                if event != gio::FileMonitorEvent::Changed
                    && event != gio::FileMonitorEvent::AttributeChanged
                    && let Some(files) = weak.upgrade()
                {
                    files.update_soon(&folder);
                }
            });
        }
        let row = row
            .and_then(|iter| self.store.path(iter))
            .and_then(|path| gtk::TreeRowReference::new(&self.store, &path));
        let state = Folder {
            row,
            _monitor: monitor,
            changed: false,
        };
        self.folders.borrow_mut().insert(folder.to_owned(), state);
        self.update(folder);
    }

    /// Updates a folder after a moment, as changes often come in groups.
    fn update_soon(self: &Rc<Self>, folder: &Path) {
        match self.folders.borrow_mut().get_mut(folder) {
            Some(state) if !state.changed => state.changed = true,
            _ => return,
        }
        let weak = Rc::downgrade(self);
        let folder = folder.to_owned();
        glib::timeout_add_local_once(CHANGE_DELAY, move || {
            if let Some(files) = weak.upgrade() {
                if let Some(state) = files.folders.borrow_mut().get_mut(&folder) {
                    state.changed = false;
                }
                files.update(&folder);
            }
        });
    }

    /// Makes the rows of a folder match its contents. Rows that are still
    /// right are left alone, so they stay expanded and selected.
    fn update(&self, folder: &Path) {
        let row = match self.folders.borrow().get(folder) {
            Some(state) => state.row.clone(),
            None => return,
        };
        let parent = match row {
            Some(row) => match row.path().and_then(|path| self.store.iter(&path)) {
                Some(iter) => Some(iter),
                None => return,
            },
            None => None,
        };
        let parent = parent.as_ref();
        let (entries, remark) = match list(folder) {
            Ok(entries) => (entries, "Empty folder".to_owned()),
            Err(error) => (Vec::new(), error.to_string()),
        };

        let mut old = Vec::new();
        let mut outdated = Vec::new();
        for iter in self.children(parent) {
            match self.entry(&iter) {
                Some(entry) if entries.contains(&entry) => old.push((entry, iter)),
                entry => outdated.push((entry, iter)),
            }
        }
        // Both lists have the same order, so this only fills in the gaps.
        let mut old = old.into_iter().peekable();
        for entry in &entries {
            if old.next_if(|(o, _)| o == entry).is_none() {
                let iter = self
                    .store
                    .insert_before(parent, old.peek().map(|(_, iter)| iter));
                self.fill(&iter, entry);
            }
        }
        if entries.is_empty() {
            self.add_remark(parent, &remark);
        }
        // Last, because a folder without rows would collapse.
        for (entry, iter) in outdated {
            if let Some(entry) = entry {
                self.folders
                    .borrow_mut()
                    .retain(|path, _| !path.starts_with(&entry.path));
            }
            self.store.remove(&iter);
        }
    }

    fn fill(&self, iter: &gtk::TreeIter, entry: &Entry) {
        self.store.set(
            iter,
            &[
                (ICON, &entry.icon()),
                (NAME, &entry.name()),
                (ENABLED, &entry.is_enabled),
                (ENTRY, &glib::BoxedAnyObject::new(Some(entry.clone()))),
            ],
        );
        if entry.is_folder {
            // Rows need a child to be expandable.
            self.add_remark(Some(iter), "Loading…");
        }
    }

    fn add_remark(&self, parent: Option<&gtk::TreeIter>, text: &str) {
        let none = glib::BoxedAnyObject::new(None::<Entry>);
        self.store.insert_with_values(
            parent,
            None,
            &[(NAME, &text), (ENABLED, &false), (ENTRY, &none)],
        );
    }

    /// The visible rows, indented by depth, with unavailable ones in brackets.
    #[cfg(test)]
    pub fn rows(&self) -> Vec<String> {
        let mut rows = Vec::new();
        self.store.foreach(|_, path, iter| {
            let mut parent = path.clone();
            let is_visible =
                parent.depth() == 1 || (parent.up() && self.view.row_expanded(&parent));
            if is_visible {
                let get = |column| self.store.value(iter, column as i32);
                let name = get(NAME).get::<String>().unwrap();
                let indent = "  ".repeat(path.depth() as usize - 1);
                rows.push(if get(ENABLED).get().unwrap() {
                    format!("{indent}{name}")
                } else {
                    format!("{indent}[{name}]")
                });
            }
            false
        });
        rows
    }

    #[cfg(test)]
    pub fn click(self: &Rc<Self>, file: &Path) {
        let path = self.store.path(&self.find(file).unwrap()).unwrap();
        let column = self.view.column(0).unwrap();
        self.view.row_activated(&path, &column);
    }

    /// Sends the pointer to the row of a file, or out of the view.
    #[cfg(test)]
    pub fn point_at(self: &Rc<Self>, file: Option<&Path>) {
        let Some(file) = file else {
            self.send(gdk::EventType::LeaveNotify, 0, (0, 0));
            return;
        };
        let place = self.place(file);
        self.send(gdk::EventType::MotionNotify, 0, place);
    }

    /// The middle of a file's row.
    #[cfg(test)]
    fn place(self: &Rc<Self>, file: &Path) -> (i32, i32) {
        let path = self.store.path(&self.find(file).unwrap()).unwrap();
        let area = self
            .view
            .cell_area(Some(&path), self.view.column(0).as_ref());
        (area.x() + area.width() / 2, area.y() + area.height() / 2)
    }

    /// Sends a pointer event.
    #[cfg(test)]
    fn send(&self, kind: gdk::EventType, button: u32, (x, y): (i32, i32)) {
        let window = self.view.bin_window().unwrap();
        let (x, y) = (f64::from(x), f64::from(y));
        let mut event = gdk::Event::new(kind);
        // SAFETY: the types of event belong to these structures, and the event
        // takes over the reference to the window.
        unsafe {
            let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none_mut().0;
            match kind {
                gdk::EventType::MotionNotify => {
                    let raw: *mut gdk::ffi::GdkEventMotion = raw.cast();
                    (*raw).window = window.to_glib_full();
                    ((*raw).x, (*raw).y) = (x, y);
                }
                gdk::EventType::LeaveNotify => {
                    let raw: *mut gdk::ffi::GdkEventCrossing = raw.cast();
                    (*raw).window = window.to_glib_full();
                    (*raw).mode = gdk::ffi::GDK_CROSSING_NORMAL;
                }
                _ => {
                    let raw: *mut gdk::ffi::GdkEventButton = raw.cast();
                    (*raw).window = window.to_glib_full();
                    ((*raw).x, (*raw).y) = (x, y);
                    (*raw).button = button;
                }
            }
        }
        self.view.event(&event);
    }

    pub fn root(&self) -> Option<PathBuf> {
        self.root.borrow().clone()
    }

    #[cfg(test)]
    pub fn selected(&self) -> Option<PathBuf> {
        let (_, iter) = self.view.selection().selected()?;
        self.entry(&iter).map(|entry| entry.path)
    }
}

fn copy(path: &Path) {
    gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_text(&path.to_string_lossy());
}

fn entry(model: &gtk::TreeModel, iter: &gtk::TreeIter) -> Option<Entry> {
    let object: glib::BoxedAnyObject = model.value(iter, ENTRY as i32).get().ok()?;
    let entry = object.borrow::<Option<Entry>>();
    entry.clone()
}

fn entry_at(model: &gtk::TreeModel, path: &gtk::TreePath) -> Option<Entry> {
    entry(model, &model.iter(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_never_replaces_files() {
        let root =
            std::env::temp_dir().join(format!("markdown-hero-rename-{}", std::process::id()));
        std::fs::create_dir_all(root.join("folder")).unwrap();
        let (a, b) = (root.join("a.md"), root.join("b.md"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        std::os::unix::fs::symlink("nowhere", root.join("broken")).unwrap();
        // This is another name for the same file, and they only differ in case.
        std::fs::hard_link(&a, root.join("A.md")).unwrap();
        for name in [
            "", " ", ".", "..", "x/y", "b.md", "folder", "broken", "A.md",
        ] {
            assert!(rename(&a, name).is_err(), "{name:?}");
        }
        assert!(rename(&root.join("none"), "c.md").is_err());
        assert_eq!(std::fs::read(&a).unwrap(), b"a");
        assert_eq!(std::fs::read(&b).unwrap(), b"b");
        assert_eq!(rename(&a, "ż c.md"), Ok(root.join("ż c.md")));
        assert_eq!(std::fs::read(root.join("ż c.md")).unwrap(), b"a");
        assert_eq!(rename(&root.join("folder"), "d"), Ok(root.join("d")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn paths_follow_renamed_folders() {
        let [old, new] = ["/x/old", "/x/new"].map(Path::new);
        let follow = |path: &str| renamed(Path::new(path), old, new);
        assert_eq!(follow("/x/old").unwrap().as_os_str(), "/x/new");
        assert_eq!(follow("/x/old/a/b.md"), Some("/x/new/a/b.md".into()));
        assert_eq!(follow("/x/older/b.md"), None);
    }

    fn settle() {
        let until = std::time::Instant::now() + Duration::from_millis(500);
        while std::time::Instant::now() < until {
            while gtk::events_pending() {
                gtk::main_iteration();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "needs a display"]
    fn menu_acts_on_what_was_clicked() {
        gtk::init().unwrap();
        let root = std::env::temp_dir().join(format!("markdown-hero-menu-{}", std::process::id()));
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::create_dir_all(root.join("sub żółw")).unwrap();
        std::fs::write(root.join("sub żółw/b c.md"), "# B").unwrap();
        std::fs::write(root.join("a.md"), "# A").unwrap();
        std::fs::write(root.join("data.bin"), b"a\0b").unwrap();
        let (opened, revealed) = (Rc::new(Cell::new(0)), Rc::new(RefCell::new(Vec::new())));
        let (count, paths) = (opened.clone(), revealed.clone());
        let files = Files::new(
            move |_| count.set(count.get() + 1),
            move |path| paths.borrow_mut().push(path.to_owned()),
            |_, _| {},
            |_| {},
        );
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_default_size(300, 300);
        window.add(files.widget());
        window.show_all();
        files.set_root(&root);
        settle();

        let items: Vec<_> = files
            .menu
            .children()
            .into_iter()
            .filter(|item| !item.is::<gtk::SeparatorMenuItem>())
            .map(|item| item.downcast::<gtk::MenuItem>().unwrap())
            .collect();
        let labels: Vec<_> = items.iter().map(|i| i.label().unwrap()).collect();
        assert_eq!(
            labels,
            ["Open Containing Folder", "Copy Path", "Copy Relative Path"]
        );
        // Also for files that cannot be opened here, and for folders.
        let all = ["a.md", "data.bin", "empty"].map(|name| root.join(name));
        for path in &all {
            files.point_at(Some(path));
            files.send(
                gdk::EventType::ButtonPress,
                gdk::BUTTON_SECONDARY,
                files.place(path),
            );
            assert_eq!(files.menu_path.borrow().as_ref(), Some(path));
            files.menu.popdown();
            items[0].activate();
        }
        assert_eq!(*revealed.borrow(), all);
        // Paths can be copied, in full or from the folder that is shown.
        let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
        for name in ["a.md", "data.bin", "empty", "sub żółw/b c.md"] {
            let path = root.join(name);
            // Expanding a folder moves the rows a moment later.
            files.find(&path);
            settle();
            for (item, expected) in [(1, path.to_str().unwrap()), (2, name)] {
                files.send(
                    gdk::EventType::ButtonPress,
                    gdk::BUTTON_SECONDARY,
                    files.place(&path),
                );
                files.menu.popdown();
                items[item].activate();
                assert_eq!(clipboard.wait_for_text().unwrap(), expected);
            }
        }
        assert_eq!(revealed.borrow().len(), all.len());
        // There is nothing to show for a remark, or below the rows.
        files.click(&root.join("empty"));
        settle();
        let (x, y) = files.place(&root.join("empty"));
        let height = files.place(&root.join("sub żółw")).1 - y;
        files.send(
            gdk::EventType::ButtonPress,
            gdk::BUTTON_SECONDARY,
            (x, y + height / 2),
        );
        files.send(gdk::EventType::ButtonPress, gdk::BUTTON_SECONDARY, (x, 280));
        assert_eq!(*files.menu_path.borrow(), None);
        // The keyboard opens the menu for the row with the cursor.
        files.show(&root.join("a.md"));
        assert!(files.view.emit_popup_menu());
        assert_eq!(*files.menu_path.borrow(), Some(root.join("a.md")));
        assert_eq!(opened.get(), 0);
        files.menu.popdown();
        // Two clicks edit the name without its extension, but one does not.
        let primary = gdk::BUTTON_PRIMARY;
        let place = files.place(&root.join("a.md"));
        files.send(gdk::EventType::ButtonPress, primary, place);
        files.send(gdk::EventType::ButtonRelease, primary, place);
        settle();
        assert!(!files.is_renaming());
        files.send(gdk::EventType::ButtonPress, primary, place);
        files.send(gdk::EventType::DoubleButtonPress, primary, place);
        files.send(gdk::EventType::ButtonRelease, primary, place);
        settle();
        let editor = files.name_editor().unwrap();
        assert_eq!(editor.text(), "a.md");
        assert_eq!(editor.selection_bounds(), Some((0, 1)));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
