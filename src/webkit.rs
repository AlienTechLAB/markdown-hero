//! The few WebKitGTK functions the viewer needs.
//!
//! These are declared by hand and linked against the runtime library, so
//! building does not require the libwebkit2gtk-4.1-dev package.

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
    fn webkit_web_view_new() -> *mut gtk::ffi::GtkWidget;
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

// WebKitPolicyDecisionType and WebKitNavigationType values.
const POLICY_NAVIGATION: c_int = 0;
const POLICY_NEW_WINDOW: c_int = 1;
const NAVIGATION_LINK_CLICKED: c_int = 0;
// A WebKitLoadEvent value.
const LOAD_FINISHED: c_int = 3;

/// Page margins suggested in the print dialog.
const MARGIN_MM: f64 = 18.0;

/// A web view with JavaScript turned off.
#[derive(Clone)]
pub struct WebView(gtk::Widget);

impl WebView {
    pub fn new() -> Self {
        assert!(gtk::is_initialized_main_thread());
        // SAFETY: GTK is initialised, and the new widget's floating reference
        // is sunk by from_glib_none. The settings object is owned by the view.
        let (widget, settings) = unsafe {
            let widget: gtk::Widget = from_glib_none(webkit_web_view_new());
            let settings: glib::Object =
                from_glib_none(webkit_web_view_get_settings(widget.as_ptr().cast()));
            (widget, settings)
        };
        settings.set_property("enable-javascript", false);
        // The default menu offers browser items such as Back and Reload.
        widget.connect_local("context-menu", false, |_| Some(true.to_value()));
        Self(widget)
    }

    pub fn widget(&self) -> &gtk::Widget {
        &self.0
    }

    fn ptr(&self) -> *mut c_void {
        self.0.as_ptr().cast()
    }

    pub fn load_html(&self, html: &str, base_uri: &str) {
        // SAFETY: both strings are NUL-terminated copies that outlive the call.
        unsafe {
            webkit_web_view_load_html(self.ptr(), html.to_glib_none().0, base_uri.to_glib_none().0)
        }
    }

    pub fn zoom(&self) -> f64 {
        self.0.property("zoom-level")
    }

    pub fn set_zoom(&self, level: f64) {
        self.0.set_property("zoom-level", level);
    }

    /// Calls `decide(uri, link_clicked)` before each navigation, which goes
    /// ahead only if it returns true.
    pub fn connect_navigation(&self, decide: impl Fn(&str, bool) -> bool + 'static) {
        self.0.connect_local("decide-policy", false, move |args| {
            let decision: glib::Object = args[1].get().expect("decision is an object");
            let decision_ptr: *mut c_void = decision.as_ptr().cast();
            // SAFETY: argument 2 is an enum by the signal's definition, and
            // these two decision types are WebKitNavigationPolicyDecisions.
            unsafe {
                let kind = glib::gobject_ffi::g_value_get_enum(args[2].to_glib_none().0);
                if kind != POLICY_NAVIGATION && kind != POLICY_NEW_WINDOW {
                    return Some(false.to_value());
                }
                let action = webkit_navigation_policy_decision_get_navigation_action(decision_ptr);
                let uri = webkit_uri_request_get_uri(webkit_navigation_action_get_request(action));
                let uri = if uri.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(uri).to_string_lossy().into_owned()
                };
                let clicked =
                    webkit_navigation_action_get_navigation_type(action) == NAVIGATION_LINK_CLICKED;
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
        self.0.connect_local("load-changed", false, move |args| {
            // SAFETY: argument 1 is an enum by the signal's definition.
            let event = unsafe { glib::gobject_ffi::g_value_get_enum(args[1].to_glib_none().0) };
            if event == LOAD_FINISHED {
                run();
            }
            None
        });
    }

    /// Prints to a PDF file without asking anything, then calls `done`.
    pub fn print_to_pdf(&self, path: &Path, done: impl FnOnce(Result<(), glib::Error>) + 'static) {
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
