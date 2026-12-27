//! Notices when the pictures in a document change.

use crate::links;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

/// When a file was written, and its size. `None` if it is not there.
type Version = Option<(SystemTime, u64)>;

struct Picture {
    path: PathBuf,
    /// What the document shows, or what the user does not want to load.
    version: Version,
    /// Reports changes for as long as it exists.
    _monitor: Option<gio::FileMonitor>,
}

pub struct Pictures {
    pictures: RefCell<Vec<Picture>>,
    changed: Rc<dyn Fn()>,
}

impl Pictures {
    /// Calls `changed` when there may be a change.
    pub fn new(changed: impl Fn() + 'static) -> Self {
        Self {
            pictures: RefCell::default(),
            changed: Rc::new(changed),
        }
    }

    /// Watches the pictures of a page that is about to be loaded.
    pub fn watch(&self, html: &str, base_uri: &str) {
        let paths: BTreeSet<PathBuf> = links::pictures(html)
            .iter()
            .filter_map(|address| local_path(address, base_uri))
            .collect();
        let pictures = paths.into_iter().map(|path| {
            let monitor = gio::File::for_path(&path)
                .monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
                .ok();
            if let Some(monitor) = &monitor {
                let changed = self.changed.clone();
                monitor.connect_changed(move |_, _, _, _| changed());
            }
            Picture {
                version: version(&path),
                path,
                _monitor: monitor,
            }
        });
        self.pictures.replace(pictures.collect());
    }

    pub fn clear(&self) {
        self.pictures.take();
    }

    /// The pictures that are different now. Missing ones may be about to be
    /// replaced, and do not count.
    pub fn changed(&self) -> Vec<PathBuf> {
        let pictures = self.pictures.borrow();
        let changed = pictures.iter().filter(|picture| {
            let now = version(&picture.path);
            now.is_some() && now != picture.version
        });
        changed.map(|picture| picture.path.clone()).collect()
    }

    /// Does not report the current changes any more.
    pub fn ignore(&self) {
        for picture in self.pictures.borrow_mut().iter_mut() {
            picture.version = version(&picture.path);
        }
    }
}

fn version(path: &Path) -> Version {
    let data = std::fs::metadata(path).ok()?;
    Some((data.modified().ok()?, data.len()))
}

fn local_path(address: &str, base_uri: &str) -> Option<PathBuf> {
    let flags = glib::UriFlags::PARSE_RELAXED;
    let uri = glib::Uri::resolve_relative(Some(base_uri), address, flags).ok()?;
    let uri = uri.split(['?', '#']).next()?;
    uri.starts_with("file:")
        .then(|| gio::File::for_uri(uri).path())?
}
