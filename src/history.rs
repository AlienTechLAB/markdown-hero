//! Remembers where the user has been, to go back and forward.

use crate::files::renamed;
use crate::pages::Place;
use crate::webkit::Position;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

/// A place in a document, in both kinds of preview.
#[derive(Clone)]
pub struct Entry {
    pub path: PathBuf,
    /// Whether the document was shown as pages.
    pub paged: bool,
    pub place: Option<Place>,
    /// The element that the pages had yet to scroll to.
    pub fragment: Option<String>,
    /// The position in the web view, which arrives a little later.
    pub scroll: Position,
}

#[derive(Clone, Copy)]
pub enum Direction {
    Back,
    Forward,
}

#[derive(Default)]
pub struct History {
    back: RefCell<Vec<Entry>>,
    forward: RefCell<Vec<Entry>>,
}

impl History {
    fn stack(&self, direction: Direction) -> &RefCell<Vec<Entry>> {
        match direction {
            Direction::Back => &self.back,
            Direction::Forward => &self.forward,
        }
    }

    /// Remembers a place that the user left for a new one.
    pub fn leave(&self, from: Entry) {
        self.back.borrow_mut().push(from);
        self.forward.take();
    }

    pub fn next(&self, direction: Direction) -> Option<Entry> {
        self.stack(direction).borrow().last().cloned()
    }

    /// Forgets the next place, which cannot be shown.
    pub fn skip(&self, direction: Direction) {
        self.stack(direction).borrow_mut().pop();
    }

    /// Follows a file or folder that has another name now.
    pub fn rename(&self, old: &Path, new: &Path) {
        for stack in [&self.back, &self.forward] {
            for entry in stack.borrow_mut().iter_mut() {
                if let Some(path) = renamed(&entry.path, old, new) {
                    entry.path = path;
                }
            }
        }
    }

    /// Moves on to the next place, and remembers the current one.
    pub fn go(&self, direction: Direction, from: Option<Entry>) {
        self.skip(direction);
        let opposite = match direction {
            Direction::Back => Direction::Forward,
            Direction::Forward => Direction::Back,
        };
        self.stack(opposite).borrow_mut().extend(from);
    }
}
