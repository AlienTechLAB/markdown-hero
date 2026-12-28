//! The few WebKitGTK functions the viewer needs.
//!
//! These are declared by hand and linked against the runtime library, so
//! building does not require the libwebkit2gtk-4.1-dev package.

use crate::diagram;
use crate::find::{Found, MAX_MATCHES, Query, Step};
use crate::find_files::Hit;
use gtk::gio;
use gtk::glib::{self, translate::*};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::Path;
use std::rc::Rc;

#[link(
    name = "libwebkit2gtk-4.1.so.0",
    kind = "dylib",
    modifiers = "+verbatim"
)]
unsafe extern "C" {
    fn webkit_web_view_evaluate_javascript(
        view: *mut c_void,
        script: *const c_char,
        length: isize,
        world: *const c_char,
        source_uri: *const c_char,
        cancellable: *mut gio::ffi::GCancellable,
        callback: gio::ffi::GAsyncReadyCallback,
        data: *mut c_void,
    );
    fn webkit_web_view_evaluate_javascript_finish(
        view: *mut c_void,
        result: *mut gio::ffi::GAsyncResult,
        error: *mut *mut glib::ffi::GError,
    ) -> *mut glib::gobject_ffi::GObject;
    fn webkit_web_view_execute_editing_command(view: *mut c_void, command: *const c_char);
    fn webkit_web_view_new() -> *mut gtk::ffi::GtkWidget;
    fn webkit_web_view_get_context(view: *mut c_void) -> *mut c_void;
    fn webkit_web_context_set_cache_model(context: *mut c_void, model: c_int);
    fn webkit_web_context_register_uri_scheme(
        context: *mut c_void,
        scheme: *const c_char,
        callback: unsafe extern "C" fn(*mut c_void, *mut c_void),
        data: *mut c_void,
        destroy: glib::ffi::GDestroyNotify,
    );
    fn webkit_uri_scheme_request_get_uri(request: *mut c_void) -> *const c_char;
    fn webkit_uri_scheme_request_finish(
        request: *mut c_void,
        stream: *mut gio::ffi::GInputStream,
        length: i64,
        content_type: *const c_char,
    );
    fn webkit_uri_scheme_request_finish_error(request: *mut c_void, error: *mut glib::ffi::GError);
    fn webkit_web_view_get_settings(view: *mut c_void) -> *mut glib::gobject_ffi::GObject;
    fn webkit_web_view_load_html(view: *mut c_void, html: *const c_char, base: *const c_char);
    fn webkit_navigation_policy_decision_get_navigation_action(
        decision: *mut c_void,
    ) -> *mut c_void;
    fn webkit_navigation_action_get_navigation_type(action: *mut c_void) -> c_int;
    fn webkit_navigation_action_get_request(action: *mut c_void) -> *mut c_void;
    fn webkit_uri_request_get_uri(request: *mut c_void) -> *const c_char;
    fn webkit_policy_decision_use(decision: *mut c_void);
    fn webkit_policy_decision_ignore(decision: *mut c_void);
    fn webkit_print_operation_new(view: *mut c_void) -> *mut glib::gobject_ffi::GObject;
    fn webkit_print_operation_set_print_settings(
        operation: *mut c_void,
        settings: *mut gtk::ffi::GtkPrintSettings,
    );
    fn webkit_print_operation_set_page_setup(
        operation: *mut c_void,
        page_setup: *mut gtk::ffi::GtkPageSetup,
    );
    fn webkit_print_operation_print(operation: *mut c_void);
    fn webkit_print_operation_run_dialog(
        operation: *mut c_void,
        parent: *mut gtk::ffi::GtkWindow,
    ) -> c_int;
}

#[link(
    name = "libjavascriptcoregtk-4.1.so.0",
    kind = "dylib",
    modifiers = "+verbatim"
)]
unsafe extern "C" {
    fn jsc_value_to_double(value: *mut c_void) -> f64;
    fn jsc_value_to_string(value: *mut c_void) -> *mut c_char;
    fn jsc_value_is_string(value: *mut c_void) -> glib::ffi::gboolean;
}

// WebKitPolicyDecisionType and WebKitNavigationType values.
const POLICY_NAVIGATION: c_int = 0;
const POLICY_NEW_WINDOW: c_int = 1;
const NAVIGATION_LINK_CLICKED: c_int = 0;
// A WebKitLoadEvent value.
const LOAD_FINISHED: c_int = 3;
// A WebKitCacheModel value.
const CACHE_NOTHING: c_int = 0;

/// Page margins suggested in the print dialog.
const MARGIN_MM: f64 = 18.0;

/// A web view that ignores the JavaScript in documents.
pub struct WebView {
    widget: gtk::Widget,
    /// The number of the last page to be loaded.
    load: Cell<u32>,
    /// Where that page should be. This also answers for the page while it is
    /// not ready to do so itself.
    target: RefCell<Position>,
    /// The position before the last click or key press.
    before_input: RefCell<Position>,
    is_printing: Cell<bool>,
    /// Whether to scroll to the target when printing is done.
    is_scroll_due: Cell<bool>,
}

/// How far down a page is scrolled, as a fraction of its height. This is filled
/// in a little later.
pub type Position = Rc<Cell<Option<f64>>>;

impl WebView {
    pub fn new() -> Rc<Self> {
        assert!(gtk::is_initialized_main_thread());
        // SAFETY: GTK is initialised, and the new widget's floating reference
        // is sunk by from_glib_none. The settings object is owned by the view.
        let (widget, settings) = unsafe {
            let widget: gtk::Widget = from_glib_none(webkit_web_view_new());
            let settings: glib::Object =
                from_glib_none(webkit_web_view_get_settings(widget.as_ptr().cast()));
            (widget, settings)
        };
        // Otherwise, pictures would stay the same after they have changed.
        // SAFETY: the view is live, and its context belongs to it.
        unsafe {
            let context = webkit_web_view_get_context(widget.as_ptr().cast());
            webkit_web_context_set_cache_model(context, CACHE_NOTHING);
            serve_diagrams(context);
        }
        // This removes all scripts from documents. Only the viewer's own ones
        // can run.
        settings.set_property("enable-javascript-markup", false);
        // The default menu offers browser items such as Back and Reload.
        widget.connect_local("context-menu", false, |_| Some(true.to_value()));
        let view = Rc::new(Self {
            widget,
            load: Cell::default(),
            target: RefCell::default(),
            before_input: RefCell::default(),
            is_printing: Cell::default(),
            is_scroll_due: Cell::default(),
        });
        let weak = Rc::downgrade(&view);
        view.connect_loaded(move || {
            if let Some(view) = weak.upgrade() {
                view.scroll_to_target();
            }
        });
        // These run before the web view handles the event.
        for event in ["button-release-event", "key-press-event"] {
            let weak = Rc::downgrade(&view);
            view.widget.connect_local(event, false, move |_| {
                if let Some(view) = weak.upgrade() {
                    view.before_input.replace(view.position());
                }
                Some(false.to_value())
            });
        }
        view
    }

    pub fn widget(&self) -> &gtk::Widget {
        &self.widget
    }

    fn ptr(&self) -> *mut c_void {
        self.widget.as_ptr().cast()
    }

    /// Shows a page, scrolled to a position that `position` returned before.
    pub fn load_html(&self, html: &str, base_uri: &str, position: Option<Position>) {
        // It is only read after loading, so that it has time to arrive.
        self.target.replace(position.unwrap_or_default());
        let load = self.load.get() + 1;
        self.load.set(load);
        // Lets scripts recognise the page, as events of an earlier one can
        // still arrive. Their own variables do not last between calls.
        let html = diagram::link(html, base_uri) + &format!("<!--{load} loading-->");
        // SAFETY: both strings are NUL-terminated copies that outlive the call.
        unsafe {
            webkit_web_view_load_html(self.ptr(), html.to_glib_none().0, base_uri.to_glib_none().0)
        }
    }

    #[cfg(test)]
    pub fn title(&self) -> Option<String> {
        self.widget.property("title")
    }

    #[cfg(test)]
    pub fn click(&self, x: f64, y: f64) {
        use gtk::gdk;
        let seat = self.widget.display().default_seat().unwrap();
        for kind in [gdk::EventType::ButtonPress, gdk::EventType::ButtonRelease] {
            let mut event = gdk::Event::new(kind);
            event.set_device(seat.pointer().as_ref());
            // SAFETY: this type of event is a GdkEventButton, and it takes
            // over the reference to the window.
            unsafe {
                let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none_mut().0;
                let raw: *mut gdk::ffi::GdkEventButton = raw.cast();
                (*raw).window = self.widget.window().unwrap().to_glib_full();
                (*raw).x = x;
                (*raw).y = y;
                (*raw).button = gdk::BUTTON_PRIMARY;
            }
            self.widget.event(&event);
        }
    }

    pub fn copy(&self) {
        self.execute(c"Copy");
    }

    pub fn select_all(&self) {
        self.execute(c"SelectAll");
    }

    pub fn execute(&self, command: &CStr) {
        // SAFETY: the view is live, and the command is copied.
        unsafe { webkit_web_view_execute_editing_command(self.ptr(), command.as_ptr()) };
    }

    /// Highlights what was found, and scrolls to the match that `step` leads
    /// to. Calls `done` a little later.
    pub fn find(&self, query: &Query, step: Step, done: impl FnOnce(Found) + 'static) {
        self.run_find(query, step, "null", move |found| {
            done(found.unwrap_or_default());
        });
    }

    /// Goes to a match that was found in the file. Gives `None` if it is not in
    /// the page.
    pub fn find_hit(&self, query: &Query, hit: &Hit, done: impl FnOnce(Option<Found>) + 'static) {
        let hit = format!(
            "{{ before: {}, after: {}, position: {}, score: {} }}",
            quote(&hit.context.0),
            quote(&hit.context.1),
            hit.position,
            hit.required_score()
        );
        self.run_find(query, Step::Here, &hit, done);
    }

    fn run_find(
        &self,
        query: &Query,
        step: Step,
        hit: &str,
        done: impl FnOnce(Option<Found>) + 'static,
    ) {
        let (pattern, flags) = query.script();
        // What the user typed is quoted, so it cannot contain these names.
        let script = FIND
            .replace("STEP", &format!("{step:?}"))
            .replace("LIMIT", &MAX_MATCHES.to_string())
            .replace("FLAGS", &quote(flags))
            .replace("PATTERN", &quote(&pattern))
            .replace("HIT", hit);
        evaluate(&self.widget, &script, move |result| {
            let result = result.filter(|result| *result >= 0.0);
            done(result.map(|result| {
                let result = result as usize;
                Found {
                    count: result >> 20,
                    current: (result & 0xf_ffff).checked_sub(1),
                }
            }));
        });
    }

    pub fn clear_found(&self) {
        let script = "delete document.documentElement.dataset.found; CSS.highlights.clear();";
        evaluate(&self.widget, script, |_| ());
    }

    /// Runs a script that returns a text, if it can.
    pub fn read(&self, script: &str, done: impl FnOnce(Option<String>) + 'static) {
        evaluate_text(&self.widget, script, done);
    }

    /// The same, but the script shares its variables with earlier ones, and with
    /// the page.
    pub fn read_shared(&self, script: &str, done: impl FnOnce(Option<String>) + 'static) {
        evaluate_any(&self.widget, None, script, |value| {
            done(value.and_then(text))
        });
    }

    /// Runs a script for what it does.
    pub fn run(&self, script: &str) {
        evaluate(&self.widget, script, |_| ());
    }

    /// The current position. It arrives even if another page is loaded
    /// meanwhile.
    pub fn position(&self) -> Position {
        if self.is_printing.get() {
            return self.target.borrow().clone();
        }
        let position = Position::default();
        let (result, target) = (position.clone(), self.target.borrow().clone());
        let script = format!(
            "document.lastChild?.data === '{} ready'
                ? scrollY / document.documentElement.scrollHeight : NaN",
            self.load.get()
        );
        evaluate(&self.widget, &script, move |value| {
            result.set(value.or_else(|| target.get()));
        });
        position
    }

    pub fn scroll_to(self: &Rc<Self>, position: Position) {
        self.target.replace(position);
        self.scroll_to_target();
    }

    /// Scrolls to the target, if the page is there already.
    fn scroll_to_target(self: &Rc<Self>) {
        if self.is_printing.get() {
            // The page is laid out for paper, and does not scroll.
            self.is_scroll_due.set(true);
        } else if self.target.borrow().get().is_some() {
            self.scroll_now();
        } else {
            // Scripts run in order, so a target that is still on its way will
            // have arrived after this one.
            let view = self.clone();
            evaluate(&self.widget, "0", move |_| view.scroll_now());
        }
    }

    fn scroll_now(&self) {
        let position = self.target.borrow().get();
        let scroll = position.map_or(String::new(), |position| {
            format!("scrollTo(0, {position} * document.documentElement.scrollHeight);")
        });
        let load = self.load.get();
        let script = format!(
            "if (document.lastChild?.data.startsWith('{load} ')) {{
                {scroll}
                document.lastChild.data = '{load} ready';
            }}"
        );
        evaluate(&self.widget, &script, |_| ());
    }

    /// The position before the last click or key press. The web view reports a
    /// link to another section only after going there.
    pub fn position_before_input(&self) -> Position {
        self.before_input.borrow().clone()
    }

    pub fn zoom(&self) -> f64 {
        self.widget.property("zoom-level")
    }

    pub fn set_zoom(&self, level: f64) {
        self.widget.set_property("zoom-level", level);
    }

    /// Calls `decide(uri, link_clicked)` before each navigation, which goes
    /// ahead only if it returns true.
    pub fn connect_navigation(&self, decide: impl Fn(&str, bool) -> bool + 'static) {
        self.widget
            .connect_local("decide-policy", false, move |args| {
                let decision: glib::Object = args[1].get().expect("decision is an object");
                let decision_ptr: *mut c_void = decision.as_ptr().cast();
                // SAFETY: argument 2 is an enum by the signal's definition, and
                // these two decision types are WebKitNavigationPolicyDecisions.
                unsafe {
                    let kind = glib::gobject_ffi::g_value_get_enum(args[2].to_glib_none().0);
                    if kind != POLICY_NAVIGATION && kind != POLICY_NEW_WINDOW {
                        return Some(false.to_value());
                    }
                    let action =
                        webkit_navigation_policy_decision_get_navigation_action(decision_ptr);
                    let uri =
                        webkit_uri_request_get_uri(webkit_navigation_action_get_request(action));
                    let uri = if uri.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(uri).to_string_lossy().into_owned()
                    };
                    let clicked = webkit_navigation_action_get_navigation_type(action)
                        == NAVIGATION_LINK_CLICKED;
                    if decide(&uri, clicked) && kind == POLICY_NAVIGATION {
                        webkit_policy_decision_use(decision_ptr);
                    } else {
                        webkit_policy_decision_ignore(decision_ptr);
                    }
                }
                Some(true.to_value())
            });
    }

    /// Calls `run` whenever a page and its images have finished loading.
    pub fn connect_loaded(&self, run: impl Fn() + 'static) {
        self.widget
            .connect_local("load-changed", false, move |args| {
                // SAFETY: argument 1 is an enum by the signal's definition.
                let event =
                    unsafe { glib::gobject_ffi::g_value_get_enum(args[1].to_glib_none().0) };
                if event == LOAD_FINISHED {
                    run();
                }
                None
            });
    }

    /// Prints to a PDF file without asking anything, then calls `done`.
    pub fn print_to_pdf(
        self: &Rc<Self>,
        path: &Path,
        done: impl FnOnce(Result<(), glib::Error>) + 'static,
    ) {
        // Answers for the page until it has been printed.
        let position = self.position();
        self.target.replace(position);
        self.is_printing.set(true);
        let weak = Rc::downgrade(self);
        let done = move |result| {
            if let Some(view) = weak.upgrade() {
                view.is_printing.set(false);
                if view.is_scroll_due.take() {
                    view.scroll_to_target();
                }
            }
            done(result);
        };
        let settings = gtk::PrintSettings::new();
        // GTK's virtual printer goes by its translated name.
        settings.set_printer(&glib::dgettext(Some("gtk30"), "Print to File"));
        settings.set("output-file-format", Some("pdf"));
        settings.set("output-uri", Some(&gio::File::for_path(path).uri()));
        // SAFETY: as in `print` below.
        let operation: glib::Object =
            unsafe { from_glib_full(webkit_print_operation_new(self.ptr())) };
        let operation_ptr: *mut c_void = operation.as_ptr().cast();

        let failure = Rc::new(RefCell::new(None));
        let error = failure.clone();
        operation.connect_local("failed", false, move |args| {
            error.replace(args[1].get::<glib::Error>().ok());
            None
        });
        // The operation has to live until it has finished, which it also
        // reports after a failure.
        let finish = Cell::new(Some((operation.clone(), done)));
        operation.connect_local("finished", false, move |_| {
            if let Some((_operation, done)) = finish.take() {
                done(failure.take().map_or(Ok(()), Err));
            }
            None
        });
        unsafe {
            webkit_print_operation_set_print_settings(operation_ptr, settings.to_glib_none().0);
            webkit_print_operation_set_page_setup(operation_ptr, page_setup().to_glib_none().0);
            webkit_print_operation_print(operation_ptr);
        }
    }

    /// Shows the system print dialog. `name` is the suggested file name when
    /// printing to a file.
    pub fn print(
        &self,
        parent: &gtk::Window,
        name: &str,
        on_error: impl Fn(&glib::Error) + 'static,
    ) {
        let settings = gtk::PrintSettings::new();
        settings.set("output-basename", Some(name));
        let page_setup = page_setup();
        // SAFETY: all pointers are live for the duration of the calls, and
        // from_glib_full takes over the reference returned by the constructor.
        unsafe {
            let operation: glib::Object = from_glib_full(webkit_print_operation_new(self.ptr()));
            operation.connect_local("failed", false, move |args| {
                if let Ok(error) = args[1].get::<glib::Error>() {
                    on_error(&error);
                }
                None
            });
            let operation_ptr: *mut c_void = operation.as_ptr().cast();
            webkit_print_operation_set_print_settings(operation_ptr, settings.to_glib_none().0);
            webkit_print_operation_set_page_setup(operation_ptr, page_setup.to_glib_none().0);
            webkit_print_operation_run_dialog(operation_ptr, parent.to_glib_none().0);
        }
    }
}

/// Runs a script of the viewer's own, and calls `done` with the number it
/// returns, if any.
fn evaluate(widget: &gtk::Widget, script: &str, done: impl FnOnce(Option<f64>) + 'static) {
    evaluate_any(widget, Some(WORLD), script, |value| {
        // SAFETY: the value is a live JSCValue.
        let number = value.map(|value| unsafe { jsc_value_to_double(value.as_ptr().cast()) });
        done(number.filter(|number| number.is_finite()));
    });
}

/// The same for a text.
fn evaluate_text(widget: &gtk::Widget, script: &str, done: impl FnOnce(Option<String>) + 'static) {
    evaluate_any(widget, Some(WORLD), script, |value| {
        done(value.and_then(text))
    });
}

/// The text in a JSCValue, if it is one.
fn text(value: glib::Object) -> Option<String> {
    let value: *mut c_void = value.as_ptr().cast();
    // SAFETY: the value is a live JSCValue, and the text is a copy.
    unsafe {
        if jsc_value_is_string(value) == glib::ffi::GFALSE {
            return None;
        }
        from_glib_full(jsc_value_to_string(value))
    }
}

/// Lets all web views show diagrams, see diagram.rs.
///
/// # Safety
///
/// `context` must be the live default context.
unsafe fn serve_diagrams(context: *mut c_void) {
    unsafe extern "C" fn answer(request: *mut c_void, _: *mut c_void) {
        // SAFETY: the request is live, and the reference keeps it that way until
        // it has been answered, which happens once.
        unsafe {
            let address: String = from_glib_none(webkit_uri_scheme_request_get_uri(request));
            let request: glib::Object =
                from_glib_none(request.cast::<glib::gobject_ffi::GObject>());
            diagram::load(&address, move |svg| {
                let request = request.as_ptr().cast();
                let Some(svg) = svg else {
                    let error = glib::Error::new(gio::IOErrorEnum::NotFound, "No such file");
                    webkit_uri_scheme_request_finish_error(request, error.to_glib_none().0);
                    return;
                };
                let data = glib::Bytes::from_owned(svg.into_bytes());
                let stream: gio::InputStream = gio::MemoryInputStream::from_bytes(&data).upcast();
                webkit_uri_scheme_request_finish(
                    request,
                    stream.to_glib_none().0,
                    data.len() as i64,
                    c"image/svg+xml".as_ptr(),
                );
            });
        }
    }

    thread_local!(static IS_DONE: Cell<bool> = const { Cell::new(false) });
    if !IS_DONE.replace(true) {
        let scheme = diagram::SCHEME.to_glib_none();
        // SAFETY: the name is copied, and there is no data to free.
        unsafe {
            webkit_web_context_register_uri_scheme(
                context,
                scheme.0,
                answer,
                std::ptr::null_mut(),
                None,
            );
        }
    }
}

/// Keeps scripts clear of anything the document defines.
const WORLD: &CStr = c"markdown-hero";

fn evaluate_any(
    widget: &gtk::Widget,
    world: Option<&CStr>,
    script: &str,
    done: impl FnOnce(Option<glib::Object>) + 'static,
) {
    type Done = Box<dyn FnOnce(Option<glib::Object>)>;

    unsafe extern "C" fn finish(
        view: *mut glib::gobject_ffi::GObject,
        result: *mut gio::ffi::GAsyncResult,
        data: *mut c_void,
    ) {
        // SAFETY: `data` is the box from below, and this is called only once.
        // The result is a JSCValue that belongs to the caller, or null.
        unsafe {
            let done = Box::from_raw(data.cast::<Done>());
            let value = webkit_web_view_evaluate_javascript_finish(
                view.cast(),
                result,
                std::ptr::null_mut(),
            );
            done(from_glib_full(value));
        }
    }

    let done: Done = Box::new(done);
    // SAFETY: the strings are copied, and `finish` takes over the box.
    unsafe {
        webkit_web_view_evaluate_javascript(
            widget.as_ptr().cast(),
            script.to_glib_none().0,
            -1,
            world.map_or(std::ptr::null(), CStr::as_ptr),
            std::ptr::null(),
            std::ptr::null_mut(),
            Some(finish),
            Box::into_raw(Box::new(done)).cast(),
        );
    }
}

/// Marks everything that a query finds, and scrolls to one match. This
/// follows `find::pick`. The current match is kept in the page itself, as
/// variables do not last. Returns the number of matches and, in the lower bits,
/// the current one counted from 1.
const FIND: &str = r#"
(() => {
  const root = document.documentElement, blocks = new Map();
  const block = element => {
    if (!blocks.has(element)) {
      const isInline = element !== document.body
        && getComputedStyle(element).display.startsWith("inline");
      blocks.set(element, isInline ? block(element.parentElement) : element);
    }
    return blocks.get(element);
  };
  const nodes = [], starts = [];
  let text = "", last = null, node;
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while ((node = walker.nextNode())) {
    if (!node.parentElement.checkVisibility()) continue;
    const parent = block(node.parentElement);
    if (last && parent !== last) text += "\n";
    last = parent;
    starts.push(text.length);
    nodes.push(node);
    text += node.data;
  }

  let regex;
  try { regex = new RegExp(PATTERN, FLAGS + "u"); }
  catch { regex = new RegExp(PATTERN, FLAGS); }
  const matches = [];
  for (const match of text.matchAll(regex)) {
    if (!match[0]) continue;
    matches.push([match.index, match.index + match[0].length]);
    if (matches.length === LIMIT) break;
  }
  let index = 0;
  const range = ([start, end]) => {
    const range = new Range();
    while (index + 1 < nodes.length && starts[index + 1] <= start) index++;
    range.setStart(nodes[index], Math.min(start - starts[index], nodes[index].length));
    while (index + 1 < nodes.length && starts[index + 1] < end) index++;
    range.setEnd(nodes[index], Math.min(end - starts[index], nodes[index].length));
    return range;
  };
  const ranges = matches.map(range);

  let at;
  if (root.dataset.found) {
    at = root.dataset.found.split(" ").map(Number);
  } else {
    const first = nodes.findIndex(node => {
      const range = new Range();
      range.selectNodeContents(node);
      return range.getBoundingClientRect().bottom > 0;
    });
    at = first < 0 ? [0, 0] : [starts[first], starts[first]];
  }
  // This follows `find_files::nearest`.
  const hit = HIT;
  if (hit) {
    const letters = text => text.replace(/[^\p{L}\p{N}]+/gu, "").toLowerCase();
    const same = (a, b) => {
      let count = 0;
      while (count < a.length && count < b.length && a[count] === b[count]) count++;
      return count;
    };
    const reverse = text => [...text].reverse();
    const scores = matches.map(([start, end]) =>
      same(reverse(letters(text.slice(Math.max(start - 200, 0), start))), reverse(hit.before))
      + same([...letters(text.slice(end, end + 200))], [...hit.after]));
    const best = scores.reduce((a, b) => Math.max(a, b), -1);
    if (best < hit.score) return -1;
    const distance = index => Math.abs(index - hit.position * matches.length);
    let nearest = scores.indexOf(best);
    scores.forEach((score, index) => {
      if (score === best && distance(index) < distance(nearest)) nearest = index;
    });
    at = matches[nearest];
  }
  let current = {
    Stay: () => matches.findIndex(m => m[0] === at[0] && m[1] === at[1]),
    Here: () => Math.max(matches.findIndex(m => m[0] >= at[0]), 0),
    Next: () => Math.max(matches.findIndex(m => m[0] >= at[1]), 0),
    Previous: () => {
      const before = matches.findLastIndex(m => m[1] <= at[0]);
      return before < 0 ? matches.length - 1 : before;
    },
  }.STEP();
  if (!matches.length) current = -1;

  CSS.highlights.set("found", new Highlight(...ranges));
  const highlight = new Highlight(...ranges.slice(current, current + 1).filter(() => current >= 0));
  highlight.priority = 1;
  CSS.highlights.set("found-current", highlight);
  if (current >= 0 && "STEP" !== "Stay") {
    root.dataset.found = matches[current].join(" ");
    const area = ranges[current].getBoundingClientRect();
    if (area.top < 0 || area.bottom > innerHeight) scrollBy(0, area.top - innerHeight / 3);
    // Long lines of code scroll by themselves.
    const code = ranges[current].startContainer.parentElement.closest("pre");
    if (code) {
      const shown = code.getBoundingClientRect();
      if (area.left < shown.left || area.right > shown.right)
        code.scrollLeft += area.left - shown.left - shown.width / 3;
    }
  }
  return matches.length * 1048576 + current + 1;
})()
"#;

/// Quotes a text for JavaScript.
pub fn quote(text: &str) -> String {
    let mut quoted = String::from("\"");
    for unit in text.encode_utf16() {
        quoted += &format!("\\u{unit:04x}");
    }
    quoted + "\""
}

/// The default paper with wider margins, as GTK's are only about 6 mm. WebKit
/// ignores CSS @page.
fn page_setup() -> gtk::PageSetup {
    let page_setup = gtk::PageSetup::new();
    page_setup.set_top_margin(MARGIN_MM, gtk::Unit::Mm);
    page_setup.set_bottom_margin(MARGIN_MM, gtk::Unit::Mm);
    page_setup.set_left_margin(MARGIN_MM, gtk::Unit::Mm);
    page_setup.set_right_margin(MARGIN_MM, gtk::Unit::Mm);
    page_setup
}
