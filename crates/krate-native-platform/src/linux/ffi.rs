//! The C functions of GLib, libsoup, GTK 3 and WebKitGTK 4.1 the shell calls.
//!
//! The libraries are opened at run time, so building needs none of them and a
//! machine without WebKitGTK gets a message instead of a loader error.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};

use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_NOW};

pub type Ptr = *mut c_void;
pub type Str = *const c_char;
pub type SourceFn = unsafe extern "C" fn(Ptr) -> c_int;
pub type Notify = unsafe extern "C" fn(Ptr);
pub type Callback = unsafe extern "C" fn();
pub type HeaderFn = unsafe extern "C" fn(Str, Str, Ptr);
pub type SchemeFn = unsafe extern "C" fn(Ptr, Ptr);

pub const NULL: Ptr = std::ptr::null_mut();

/// A library or function that is not there.
#[derive(Debug, Clone)]
pub struct Missing {
    pub library: &'static str,
    pub package: &'static str,
    /// Empty when the whole library is missing.
    pub symbols: Vec<&'static str>,
    pub reason: String,
}

pub fn open(library: &'static str, package: &'static str) -> Result<Library, Missing> {
    // SAFETY: these are system libraries whose initializers have no
    // requirements on the caller.
    unsafe { Library::open(Some(library), RTLD_NOW | RTLD_GLOBAL) }.map_err(|e| Missing {
        library,
        package,
        symbols: Vec::new(),
        reason: e.to_string(),
    })
}

/// Declares the functions taken from one library. Those after `optional` may
/// be absent in an older version.
macro_rules! library {
    ($name:ident, $library:literal, $package:literal {
        $(fn $f:ident($($a:ty),*) $(-> $r:ty)?;)*
        $(variadic fn $vf:ident($va:ty) -> $vr:ty;)*
    } optional {
        $(fn $of:ident($($oa:ty),*) $(-> $or:ty)?;)*
    }) => {
        pub struct $name {
            $(pub $f: unsafe extern "C" fn($($a),*) $(-> $r)?,)*
            $(pub $vf: unsafe extern "C" fn($va, ...) -> $vr,)*
            $(pub $of: Option<unsafe extern "C" fn($($oa),*) $(-> $or)?>,)*
        }

        impl $name {
            fn load() -> Result<Self, Missing> {
                let library = open($library, $package)?;
                let mut symbols = Vec::new();
                // SAFETY: the signatures are those of the library's headers.
                let found = unsafe {
                    $(let $f = library.get(concat!(stringify!($f), "\0").as_bytes()).map(|s| *s);
                      if $f.is_err() { symbols.push(stringify!($f)); })*
                    $(let $vf = library.get(concat!(stringify!($vf), "\0").as_bytes()).map(|s| *s);
                      if $vf.is_err() { symbols.push(stringify!($vf)); })*
                    match ($($f,)* $($vf,)*) {
                        ($(Ok($f),)* $(Ok($vf),)*) => Some(Self {
                            $($f,)*
                            $($vf,)*
                            $($of: library.get(concat!(stringify!($of), "\0").as_bytes()).map(|s| *s).ok(),)*
                        }),
                        #[allow(unreachable_patterns)]
                        _ => None,
                    }
                };
                // The function pointers live as long as the process.
                std::mem::forget(library);
                found.ok_or(Missing {
                    library: $library,
                    package: $package,
                    symbols,
                    reason: "too old or incomplete".into(),
                })
            }
        }
    };
}

library!(GLib, "libglib-2.0.so.0", "libglib2.0-0" {
    fn g_idle_add_full(c_int, SourceFn, Ptr, Option<Notify>) -> c_uint;
    fn g_quark_from_string(Str) -> u32;
    fn g_error_new_literal(u32, c_int, Str) -> Ptr;
    fn g_error_free(Ptr);
    fn g_set_prgname(Str);
    fn g_set_application_name(Str);
    fn g_bytes_new_with_free_func(*const c_void, usize, Notify, Ptr) -> Ptr;
    fn g_bytes_unref(Ptr);
} optional {});

library!(GObject, "libgobject-2.0.so.0", "libglib2.0-0" {
    fn g_signal_connect_data(Ptr, Str, Callback, Ptr, Ptr, c_int) -> u64;
    fn g_object_ref(Ptr) -> Ptr;
    fn g_object_unref(Ptr);
} optional {});

library!(Gio, "libgio-2.0.so.0", "libglib2.0-0" {
    fn g_input_stream_read(Ptr, *mut u8, usize, Ptr, *mut Ptr) -> isize;
    fn g_input_stream_close(Ptr, Ptr, *mut Ptr) -> c_int;
    fn g_unix_input_stream_new(c_int, c_int) -> Ptr;
    fn g_memory_input_stream_new_from_bytes(Ptr) -> Ptr;
} optional {});

library!(Soup, "libsoup-3.0.so.0", "libsoup-3.0-0" {
    fn soup_message_headers_new(c_int) -> Ptr;
    fn soup_message_headers_append(Ptr, Str, Str);
    fn soup_message_headers_foreach(Ptr, HeaderFn, Ptr);
} optional {});

library!(Gtk, "libgtk-3.so.0", "libgtk-3-0" {
    fn gtk_init_check(*mut c_int, Ptr) -> c_int;
    fn gtk_main();
    fn gtk_main_quit();
    fn gtk_window_new(c_int) -> Ptr;
    fn gtk_window_set_title(Ptr, Str);
    fn gtk_window_set_default_size(Ptr, c_int, c_int);
    fn gtk_window_resize(Ptr, c_int, c_int);
    fn gtk_window_set_resizable(Ptr, c_int);
    fn gtk_box_new(c_int, c_int) -> Ptr;
    fn gtk_box_pack_start(Ptr, Ptr, c_int, c_int, c_uint);
    fn gtk_container_add(Ptr, Ptr);
    fn gtk_widget_show_all(Ptr);
    fn gtk_widget_destroy(Ptr);
    fn gtk_widget_set_size_request(Ptr, c_int, c_int);
} optional {});

library!(WebKit, "libwebkit2gtk-4.1.so.0", "libwebkit2gtk-4.1-0" {
    fn webkit_get_major_version() -> c_uint;
    fn webkit_get_minor_version() -> c_uint;
    fn webkit_get_micro_version() -> c_uint;
    fn webkit_web_context_new_with_website_data_manager(Ptr) -> Ptr;
    fn webkit_web_context_register_uri_scheme(Ptr, Str, SchemeFn, Ptr, Option<Notify>);
    fn webkit_web_context_get_security_manager(Ptr) -> Ptr;
    fn webkit_security_manager_register_uri_scheme_as_secure(Ptr, Str);
    fn webkit_security_manager_register_uri_scheme_as_cors_enabled(Ptr, Str);
    fn webkit_uri_scheme_request_get_uri(Ptr) -> Str;
    fn webkit_uri_scheme_request_get_http_method(Ptr) -> Str;
    fn webkit_uri_scheme_request_get_http_headers(Ptr) -> Ptr;
    fn webkit_uri_scheme_request_get_http_body(Ptr) -> Ptr;
    fn webkit_uri_scheme_request_get_web_view(Ptr) -> Ptr;
    fn webkit_uri_scheme_request_finish_with_response(Ptr, Ptr);
    fn webkit_uri_scheme_request_finish_error(Ptr, Ptr);
    fn webkit_uri_scheme_response_new(Ptr, i64) -> Ptr;
    fn webkit_uri_scheme_response_set_status(Ptr, c_uint, Str);
    fn webkit_uri_scheme_response_set_content_type(Ptr, Str);
    fn webkit_uri_scheme_response_set_http_headers(Ptr, Ptr);
    fn webkit_web_view_new_with_context(Ptr) -> Ptr;
    fn webkit_web_view_new_with_related_view(Ptr) -> Ptr;
    fn webkit_web_view_load_uri(Ptr, Str);
    fn webkit_web_view_get_uri(Ptr) -> Str;
    fn webkit_web_view_get_settings(Ptr) -> Ptr;
    fn webkit_web_view_evaluate_javascript(Ptr, Str, isize, Str, Str, Ptr, Ptr, Ptr);
    fn webkit_settings_set_enable_developer_extras(Ptr, c_int);
    fn webkit_navigation_policy_decision_get_navigation_action(Ptr) -> Ptr;
    fn webkit_navigation_action_get_request(Ptr) -> Ptr;
    fn webkit_uri_request_get_uri(Ptr) -> Str;
    fn webkit_policy_decision_ignore(Ptr);
    variadic fn webkit_website_data_manager_new(Str) -> Ptr;
} optional {
    fn webkit_memory_pressure_settings_new() -> Ptr;
    fn webkit_memory_pressure_settings_free(Ptr);
    fn webkit_memory_pressure_settings_set_memory_limit(Ptr, c_uint);
    fn webkit_memory_pressure_settings_set_conservative_threshold(Ptr, f64);
    fn webkit_memory_pressure_settings_set_strict_threshold(Ptr, f64);
    fn webkit_memory_pressure_settings_set_kill_threshold(Ptr, f64);
    fn webkit_memory_pressure_settings_set_poll_interval(Ptr, f64);
    fn webkit_website_data_manager_set_memory_pressure_settings(Ptr);
    fn webkit_website_data_manager_set_favicons_enabled(Ptr, c_int);
    fn webkit_website_data_manager_set_itp_enabled(Ptr, c_int);
    fn webkit_web_context_set_cache_model(Ptr, c_int);
    fn webkit_web_context_set_spell_checking_enabled(Ptr, c_int);
    fn webkit_settings_set_enable_media(Ptr, c_int);
    fn webkit_settings_set_enable_mediasource(Ptr, c_int);
    fn webkit_settings_set_enable_media_stream(Ptr, c_int);
    fn webkit_settings_set_enable_webaudio(Ptr, c_int);
    fn webkit_settings_set_enable_webgl(Ptr, c_int);
    fn webkit_settings_set_enable_webrtc(Ptr, c_int);
    fn webkit_settings_set_enable_encrypted_media(Ptr, c_int);
    fn webkit_settings_set_enable_dns_prefetching(Ptr, c_int);
    fn webkit_settings_set_enable_offline_web_application_cache(Ptr, c_int);
    fn webkit_settings_set_enable_page_cache(Ptr, c_int);
});

/// Every function table.
pub struct Api {
    pub glib: GLib,
    pub gobject: GObject,
    pub gio: Gio,
    pub soup: Soup,
    pub gtk: Gtk,
    pub webkit: WebKit,
}

impl Api {
    pub fn load() -> Result<Self, Missing> {
        Ok(Self {
            glib: GLib::load()?,
            gobject: GObject::load()?,
            gio: Gio::load()?,
            soup: Soup::load()?,
            gtk: Gtk::load()?,
            webkit: WebKit::load()?,
        })
    }

    pub fn webkit_version(&self) -> (u32, u32, u32) {
        let w = &self.webkit;
        // SAFETY: these take nothing and only read constants.
        unsafe {
            (
                (w.webkit_get_major_version)(),
                (w.webkit_get_minor_version)(),
                (w.webkit_get_micro_version)(),
            )
        }
    }
}

/// A C string from text that may hold NUL bytes, which C would cut at.
pub fn cstr(s: &str) -> CString {
    CString::new(s).unwrap_or_else(|_| {
        let clean: Vec<u8> = s.bytes().filter(|b| *b != 0).collect();
        CString::new(clean).unwrap_or_default()
    })
}

/// Copies a C string.
///
/// # Safety
/// `p` is null or points to a NUL-terminated string.
pub unsafe fn text(p: Str) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: the caller guarantees it.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}
