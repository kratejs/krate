//! The C functions of GLib, libsoup, GTK 3 and WebKitGTK 4.1 the shell calls.
//!
//! The libraries are opened at run time, so building needs none of them and a
//! machine without WebKitGTK gets a message instead of a loader error.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_ulong, c_void};

use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_NOW};

pub type Ptr = *mut c_void;
pub type Str = *const c_char;
pub type SourceFn = unsafe extern "C" fn(Ptr) -> c_int;
pub type Notify = unsafe extern "C" fn(Ptr);
pub type Callback = unsafe extern "C" fn();
pub type HeaderFn = unsafe extern "C" fn(Str, Str, Ptr);
/// `GAsyncReadyCallback`.
pub type ReadyFn = unsafe extern "C" fn(Ptr, Ptr, Ptr);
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

/// `GSList`, and the start of `GList`.
#[repr(C)]
pub struct List {
    pub data: Ptr,
    pub next: *mut List,
}

/// `GtkTargetEntry`.
#[repr(C)]
pub struct TargetEntry {
    pub target: Str,
    pub flags: c_uint,
    pub info: c_uint,
}

pub type ClipGetFn = unsafe extern "C" fn(Ptr, Ptr, c_uint, Ptr);
pub type ClipClearFn = unsafe extern "C" fn(Ptr, Ptr);
pub type ClipTextFn = unsafe extern "C" fn(Ptr, Str, Ptr);
pub type ClipTargetsFn = unsafe extern "C" fn(Ptr, *mut Ptr, c_int, Ptr);

/// Declares the functions taken from one library. Those after `optional` may
/// be absent in an older version.
macro_rules! library {
    ($name:ident, $library:literal, $package:literal {
        $(fn $f:ident($($a:ty),*) $(-> $r:ty)?;)*
        $(variadic fn $vf:ident($($va:ty),*) -> $vr:ty;)*
    } optional {
        $(fn $of:ident($($oa:ty),*) $(-> $or:ty)?;)*
    }) => {
        // The functions have the names of C.
        #[allow(non_snake_case)]
        pub struct $name {
            $(pub $f: unsafe extern "C" fn($($a),*) $(-> $r)?,)*
            $(pub $vf: unsafe extern "C" fn($($va,)* ...) -> $vr,)*
            $(pub $of: Option<unsafe extern "C" fn($($oa),*) $(-> $or)?>,)*
        }

        #[allow(non_snake_case)]
        impl $name {
            pub fn load() -> Result<Self, Missing> {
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
    fn g_list_free(Ptr);
    fn g_date_time_new_from_unix_utc(i64) -> Ptr;
    fn g_date_time_to_unix(Ptr) -> i64;
    fn g_date_time_unref(Ptr);
    fn g_set_prgname(Str);
    fn g_set_application_name(Str);
    fn g_bytes_new_with_free_func(*const c_void, usize, Notify, Ptr) -> Ptr;
    fn g_bytes_unref(Ptr);
    fn g_timeout_add_full(c_int, c_uint, SourceFn, Ptr, Option<Notify>) -> c_uint;
    fn g_free(Ptr);
    fn g_strfreev(*mut Str);
    fn g_slist_free(Ptr);
    fn g_bytes_new(*const c_void, usize) -> Ptr;
    fn g_variant_new_boolean(c_int) -> Ptr;
} optional {});

library!(GObject, "libgobject-2.0.so.0", "libglib2.0-0" {
    fn g_signal_connect_data(Ptr, Str, Callback, Ptr, Ptr, c_int) -> u64;
    fn g_object_ref(Ptr) -> Ptr;
    fn g_object_unref(Ptr);
    fn g_type_check_instance_is_a(Ptr, usize) -> c_int;
    variadic fn g_object_set(Ptr, Str) -> ();
} optional {});

library!(Gio, "libgio-2.0.so.0", "libglib2.0-0" {
    fn g_bus_get_sync(c_int, Ptr, *mut Ptr) -> Ptr;
    fn g_network_monitor_get_default() -> Ptr;
    fn g_proxy_resolver_get_default() -> Ptr;
    fn g_input_stream_read(Ptr, *mut u8, usize, Ptr, *mut Ptr) -> isize;
    fn g_input_stream_close(Ptr, Ptr, *mut Ptr) -> c_int;
    fn g_unix_input_stream_new(c_int, c_int) -> Ptr;
    fn g_memory_input_stream_new_from_bytes(Ptr) -> Ptr;
    fn g_simple_action_new(Str, Ptr) -> Ptr;
    fn g_simple_action_new_stateful(Str, Ptr, Ptr) -> Ptr;
    fn g_tls_certificate_new_from_files(Str, Str, *mut Ptr) -> Ptr;
    fn g_simple_action_set_enabled(Ptr, c_int);
    fn g_action_activate(Ptr, Ptr);
} optional {});

library!(Soup, "libsoup-3.0.so.0", "libsoup-3.0-0" {
    fn soup_cookie_new(Str, Str, Str, Str, c_int) -> Ptr;
    fn soup_cookie_free(Ptr);
    fn soup_cookie_get_name(Ptr) -> Str;
    fn soup_cookie_get_value(Ptr) -> Str;
    fn soup_cookie_get_domain(Ptr) -> Str;
    fn soup_cookie_get_path(Ptr) -> Str;
    fn soup_cookie_get_expires(Ptr) -> Ptr;
    fn soup_cookie_get_secure(Ptr) -> c_int;
    fn soup_cookie_get_http_only(Ptr) -> c_int;
    fn soup_cookie_get_same_site_policy(Ptr) -> c_int;
    fn soup_cookie_set_secure(Ptr, c_int);
    fn soup_cookie_set_http_only(Ptr, c_int);
    fn soup_cookie_set_same_site_policy(Ptr, c_int);
    fn soup_cookie_set_expires(Ptr, Ptr);
    fn soup_message_headers_new(c_int) -> Ptr;
    fn soup_message_headers_append(Ptr, Str, Str);
    fn soup_message_headers_foreach(Ptr, HeaderFn, Ptr);
    fn soup_message_headers_get_one(Ptr, Str) -> Str;
    fn soup_message_headers_replace(Ptr, Str, Str);
} optional {});

library!(Gtk, "libgtk-3.so.0", "libgtk-3-0" {
    fn gtk_settings_get_default() -> Ptr;
    fn gtk_init_check(*mut c_int, Ptr) -> c_int;
    fn gtk_main();
    fn gtk_main_quit();
    fn gtk_offscreen_window_new() -> Ptr;
    fn gtk_window_new(c_int) -> Ptr;
    fn gtk_window_set_title(Ptr, Str);
    fn gtk_window_set_default_icon(Ptr);
    fn gtk_window_set_default_size(Ptr, c_int, c_int);
    fn gtk_window_resize(Ptr, c_int, c_int);
    fn gtk_print_settings_new() -> Ptr;
    fn gtk_print_settings_set(Ptr, Str, Str);
    fn gtk_page_setup_new() -> Ptr;
    fn gtk_page_setup_set_orientation(Ptr, c_int);
    fn gtk_page_setup_set_paper_size(Ptr, Ptr);
    fn gtk_page_setup_set_top_margin(Ptr, f64, c_int);
    fn gtk_page_setup_set_right_margin(Ptr, f64, c_int);
    fn gtk_page_setup_set_bottom_margin(Ptr, f64, c_int);
    fn gtk_page_setup_set_left_margin(Ptr, f64, c_int);
    fn gtk_paper_size_new_custom(Str, Str, f64, f64, c_int) -> Ptr;
    fn gtk_paper_size_free(Ptr);
    fn gtk_window_set_resizable(Ptr, c_int);
    fn gtk_box_new(c_int, c_int) -> Ptr;
    fn gtk_box_pack_start(Ptr, Ptr, c_int, c_int, c_uint);
    fn gtk_container_add(Ptr, Ptr);
    fn gtk_widget_show_all(Ptr);
    fn gtk_widget_destroy(Ptr);
    fn gtk_widget_set_size_request(Ptr, c_int, c_int);
    fn gtk_widget_show(Ptr);
    fn gtk_widget_hide(Ptr);
    fn gtk_widget_get_visible(Ptr) -> c_int;
    fn gtk_widget_get_window(Ptr) -> Ptr;
    fn gtk_widget_get_parent(Ptr) -> Ptr;
    fn gtk_widget_get_allocated_width(Ptr) -> c_int;
    fn gtk_widget_get_allocated_height(Ptr) -> c_int;
    fn gtk_widget_get_preferred_width(Ptr, *mut c_int, *mut c_int);
    fn gtk_widget_get_preferred_height(Ptr, *mut c_int, *mut c_int);
    fn gtk_widget_grab_focus(Ptr);
    fn gtk_container_remove(Ptr, Ptr);
    fn gtk_container_check_resize(Ptr);
    fn gtk_paned_new(c_int) -> Ptr;
    fn gtk_paned_pack1(Ptr, Ptr, c_int, c_int);
    fn gtk_paned_pack2(Ptr, Ptr, c_int, c_int);
    fn gtk_paned_set_position(Ptr, c_int);
    fn gtk_scrolled_window_new(Ptr, Ptr) -> Ptr;
    fn gtk_scrolled_window_set_policy(Ptr, c_int, c_int);
    fn gtk_window_move(Ptr, c_int, c_int);
    fn gtk_window_set_keep_above(Ptr, c_int);
    fn gtk_window_fullscreen(Ptr);
    fn gtk_window_unfullscreen(Ptr);
    fn gtk_window_set_decorated(Ptr, c_int);
    fn gtk_window_begin_move_drag(Ptr, c_int, c_int, c_int, u32);
    fn gtk_window_begin_resize_drag(Ptr, c_int, c_int, c_int, c_int, u32);
    fn gtk_widget_get_screen(Ptr) -> Ptr;
    fn gtk_widget_set_visual(Ptr, Ptr);
    fn gtk_widget_set_app_paintable(Ptr, c_int);
    fn gtk_widget_get_style_context(Ptr) -> Ptr;
    fn gtk_style_context_add_provider(Ptr, Ptr, c_uint);
    fn gtk_css_provider_new() -> Ptr;
    fn gtk_css_provider_load_from_data(Ptr, Str, isize, *mut Ptr) -> c_int;
    fn gtk_window_iconify(Ptr);
    fn gtk_window_deiconify(Ptr);
    fn gtk_window_maximize(Ptr);
    fn gtk_window_unmaximize(Ptr);
    fn gtk_window_present(Ptr);
    fn gtk_window_is_active(Ptr) -> c_int;
    fn gtk_window_get_title(Ptr) -> Str;
    fn gtk_window_get_position(Ptr, *mut c_int, *mut c_int);
    fn gtk_window_get_size(Ptr, *mut c_int, *mut c_int);
    fn gtk_selection_data_get_uris(Ptr) -> *mut Str;
    fn gtk_drag_get_data(Ptr, Ptr, Ptr, c_uint);
    fn gtk_widget_set_sensitive(Ptr, c_int);
    fn gtk_widget_translate_coordinates(Ptr, Ptr, c_int, c_int, *mut c_int, *mut c_int) -> c_int;
    fn gtk_widget_add_accelerator(Ptr, Str, Ptr, c_uint, c_uint, c_int);
    fn gtk_box_reorder_child(Ptr, Ptr, c_int);
    fn gtk_window_set_modal(Ptr, c_int);
    fn gtk_window_add_accel_group(Ptr, Ptr);
    fn gtk_window_remove_accel_group(Ptr, Ptr);
    fn gtk_accel_group_new() -> Ptr;
    fn gtk_accelerator_parse(Str, *mut c_uint, *mut c_uint);
    fn gtk_menu_new() -> Ptr;
    fn gtk_menu_bar_new() -> Ptr;
    fn gtk_menu_shell_append(Ptr, Ptr);
    fn gtk_menu_attach_to_widget(Ptr, Ptr, Option<Notify>);
    fn gtk_menu_popup_at_rect(Ptr, Ptr, *const c_void, c_int, c_int, Ptr);
    fn gtk_separator_menu_item_new() -> Ptr;
    fn gtk_menu_item_new_with_mnemonic(Str) -> Ptr;
    fn gtk_menu_item_set_submenu(Ptr, Ptr);
    fn gtk_check_menu_item_new_with_mnemonic(Str) -> Ptr;
    fn gtk_check_menu_item_set_active(Ptr, c_int);
    fn gtk_check_menu_item_get_active(Ptr) -> c_int;
    fn gtk_radio_menu_item_new_with_mnemonic(Ptr, Str) -> Ptr;
    fn gtk_radio_menu_item_get_group(Ptr) -> Ptr;
    fn gtk_file_chooser_native_new(Str, Ptr, c_int, Str, Str) -> Ptr;
    fn gtk_native_dialog_set_modal(Ptr, c_int);
    fn gtk_native_dialog_show(Ptr);
    fn gtk_native_dialog_destroy(Ptr);
    fn gtk_file_chooser_set_select_multiple(Ptr, c_int);
    fn gtk_file_chooser_set_current_folder(Ptr, Str) -> c_int;
    fn gtk_file_chooser_set_current_name(Ptr, Str);
    fn gtk_file_chooser_set_do_overwrite_confirmation(Ptr, c_int);
    fn gtk_file_chooser_set_show_hidden(Ptr, c_int);
    fn gtk_file_chooser_add_filter(Ptr, Ptr);
    fn gtk_file_chooser_get_filenames(Ptr) -> Ptr;
    fn gtk_file_filter_new() -> Ptr;
    fn gtk_file_filter_set_name(Ptr, Str);
    fn gtk_file_filter_add_pattern(Ptr, Str);
    fn gtk_dialog_add_button(Ptr, Str, c_int) -> Ptr;
    fn gtk_dialog_set_default_response(Ptr, c_int);
    fn gtk_clipboard_get(Ptr) -> Ptr;
    fn gtk_clipboard_clear(Ptr);
    fn gtk_clipboard_set_with_data(Ptr, *const TargetEntry, c_uint, ClipGetFn, ClipClearFn, Ptr) -> c_int;
    fn gtk_clipboard_request_contents(Ptr, Ptr, ReadyFn, Ptr);
    fn gtk_clipboard_request_text(Ptr, ClipTextFn, Ptr);
    fn gtk_clipboard_request_image(Ptr, ReadyFn, Ptr);
    fn gtk_clipboard_request_targets(Ptr, ClipTargetsFn, Ptr);
    fn gtk_selection_data_get_target(Ptr) -> Ptr;
    fn gtk_target_list_new(*const TargetEntry, c_uint) -> Ptr;
    fn gtk_target_list_unref(Ptr);
    fn gtk_target_list_add_image_targets(Ptr, c_uint, c_int);
    fn gtk_target_table_new_from_list(Ptr, *mut c_int) -> *mut TargetEntry;
    fn gtk_target_table_free(*mut TargetEntry, c_int);
    fn gtk_selection_data_get_data(Ptr) -> *const u8;
    fn gtk_selection_data_get_length(Ptr) -> c_int;
    fn gtk_selection_data_set(Ptr, Ptr, c_int, *const u8, c_int);
    fn gtk_selection_data_set_text(Ptr, Str, c_int) -> c_int;
    fn gtk_selection_data_set_pixbuf(Ptr, Ptr) -> c_int;
    variadic fn gtk_message_dialog_new(Ptr, c_int, c_int, c_int, Str) -> Ptr;
    variadic fn gtk_message_dialog_format_secondary_text(Ptr, Str) -> ();
} optional {
    fn gtk_action_get_label(Ptr) -> Str;
});

library!(Gdk, "libgdk-3.so.0", "libgtk-3-0" {
    fn gdk_window_get_state(Ptr) -> c_int;
    fn gdk_atom_intern(Str, c_int) -> Ptr;
    fn gdk_atom_name(Ptr) -> Ptr;
    fn gdk_display_get_default() -> Ptr;
    fn gdk_display_get_default_seat(Ptr) -> Ptr;
    fn gdk_seat_get_pointer(Ptr) -> Ptr;
    fn gdk_screen_get_rgba_visual(Ptr) -> Ptr;
    fn gdk_display_get_default_screen(Ptr) -> Ptr;
    fn gdk_display_get_n_monitors(Ptr) -> c_int;
    fn gdk_display_get_monitor(Ptr, c_int) -> Ptr;
    fn gdk_monitor_get_geometry(Ptr, Ptr);
    fn gdk_monitor_get_workarea(Ptr, Ptr);
    fn gdk_monitor_get_manufacturer(Ptr) -> Str;
    fn gdk_monitor_get_model(Ptr) -> Str;
    fn gdk_monitor_get_scale_factor(Ptr) -> c_int;
    fn gdk_monitor_get_refresh_rate(Ptr) -> c_int;
    fn gdk_monitor_is_primary(Ptr) -> c_int;
    fn gdk_event_get_state(Ptr, *mut c_uint) -> c_int;
    fn gdk_event_get_keyval(Ptr, *mut c_uint) -> c_int;
    fn gdk_window_get_device_position(Ptr, Ptr, *mut c_int, *mut c_int, *mut c_int) -> Ptr;
} optional {});

library!(Cairo, "libcairo.so.2", "libcairo2" {
    fn cairo_surface_map_to_image(Ptr, Ptr) -> Ptr;
    fn cairo_surface_unmap_image(Ptr, Ptr);
    fn cairo_surface_flush(Ptr);
    fn cairo_surface_destroy(Ptr);
    fn cairo_image_surface_get_width(Ptr) -> c_int;
    fn cairo_image_surface_get_height(Ptr) -> c_int;
    fn cairo_image_surface_get_stride(Ptr) -> c_int;
    fn cairo_image_surface_get_format(Ptr) -> c_int;
    fn cairo_image_surface_get_data(Ptr) -> *const u8;
} optional {});

library!(Pixbuf, "libgdk_pixbuf-2.0.so.0", "libgdk-pixbuf-2.0-0" {
    fn gdk_pixbuf_new_from_stream(Ptr, Ptr, *mut Ptr) -> Ptr;
    fn gdk_pixbuf_save_to_bufferv(Ptr, *mut *mut u8, *mut usize, Str, *mut Str, *mut Str, *mut Ptr) -> c_int;
} optional {});

library!(Jsc, "libjavascriptcoregtk-4.1.so.0", "libjavascriptcoregtk-4.1-0" {
    fn jsc_value_to_string(Ptr) -> Ptr;
} optional {});

library!(WebKit, "libwebkit2gtk-4.1.so.0", "libwebkit2gtk-4.1-0" {
    fn webkit_get_major_version() -> c_uint;
    fn webkit_get_minor_version() -> c_uint;
    fn webkit_get_micro_version() -> c_uint;
    fn webkit_web_context_new_with_website_data_manager(Ptr) -> Ptr;
    fn webkit_web_context_register_uri_scheme(Ptr, Str, SchemeFn, Ptr, Option<Notify>);
    fn webkit_web_context_get_security_manager(Ptr) -> Ptr;
    fn webkit_web_context_get_website_data_manager(Ptr) -> Ptr;
    fn webkit_website_data_manager_get_cookie_manager(Ptr) -> Ptr;
    fn webkit_website_data_manager_clear(Ptr, c_uint, i64, Ptr, Option<ReadyFn>, Ptr);
    fn webkit_website_data_manager_clear_finish(Ptr, Ptr, *mut Ptr) -> c_int;
    fn webkit_cookie_manager_set_accept_policy(Ptr, c_int);
    fn webkit_cookie_manager_set_persistent_storage(Ptr, Str, c_int);
    fn webkit_cookie_manager_get_cookies(Ptr, Str, Ptr, Option<ReadyFn>, Ptr);
    fn webkit_cookie_manager_get_cookies_finish(Ptr, Ptr, *mut Ptr) -> Ptr;
    fn webkit_cookie_manager_add_cookie(Ptr, Ptr, Ptr, Option<ReadyFn>, Ptr);
    fn webkit_cookie_manager_add_cookie_finish(Ptr, Ptr, *mut Ptr) -> c_int;
    fn webkit_cookie_manager_delete_cookie(Ptr, Ptr, Ptr, Option<ReadyFn>, Ptr);
    fn webkit_cookie_manager_delete_cookie_finish(Ptr, Ptr, *mut Ptr) -> c_int;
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
    fn webkit_web_view_get_zoom_level(Ptr) -> f64;
    fn webkit_web_view_set_zoom_level(Ptr, f64);
    fn webkit_web_view_get_snapshot(Ptr, c_int, c_int, Ptr, Option<ReadyFn>, Ptr);
    fn webkit_web_view_get_snapshot_finish(Ptr, Ptr, *mut Ptr) -> Ptr;
    fn webkit_web_view_get_find_controller(Ptr) -> Ptr;
    fn webkit_find_controller_search(Ptr, Str, u32, c_uint);
    fn webkit_find_controller_search_next(Ptr);
    fn webkit_find_controller_search_previous(Ptr);
    fn webkit_find_controller_search_finish(Ptr);
    fn webkit_print_operation_new(Ptr) -> Ptr;
    fn webkit_print_operation_set_print_settings(Ptr, Ptr);
    fn webkit_print_operation_set_page_setup(Ptr, Ptr);
    fn webkit_print_operation_print(Ptr);
    fn webkit_print_operation_run_dialog(Ptr, Ptr) -> c_int;
    fn webkit_settings_get_print_backgrounds(Ptr) -> c_int;
    fn webkit_settings_set_print_backgrounds(Ptr, c_int);
    fn webkit_web_view_set_background_color(Ptr, *const c_void);
    fn webkit_web_view_evaluate_javascript(Ptr, Str, isize, Str, Str, Ptr, Option<ReadyFn>, Ptr);
    fn webkit_web_view_evaluate_javascript_finish(Ptr, Ptr, *mut Ptr) -> Ptr;
    fn webkit_settings_set_enable_developer_extras(Ptr, c_int);
    fn webkit_navigation_policy_decision_get_navigation_action(Ptr) -> Ptr;
    fn webkit_navigation_action_get_request(Ptr) -> Ptr;
    fn webkit_uri_request_get_uri(Ptr) -> Str;
    fn webkit_uri_request_new(Str) -> Ptr;
    fn webkit_uri_request_get_http_method(Ptr) -> Str;
    fn webkit_uri_request_get_http_headers(Ptr) -> Ptr;
    fn webkit_web_view_load_request(Ptr, Ptr);
    fn webkit_web_view_get_user_content_manager(Ptr) -> Ptr;
    fn webkit_user_content_manager_register_script_message_handler(Ptr, Str) -> c_int;
    fn webkit_user_content_manager_add_script(Ptr, Ptr);
    fn webkit_user_content_manager_add_filter(Ptr, Ptr);
    fn webkit_user_content_manager_remove_all_filters(Ptr);
    fn webkit_user_script_new(Str, c_int, c_int, *const Str, *const Str) -> Ptr;
    fn webkit_user_script_unref(Ptr);
    fn webkit_user_content_filter_store_new(Str) -> Ptr;
    fn webkit_user_content_filter_store_save(Ptr, Str, Ptr, Ptr, Option<ReadyFn>, Ptr);
    fn webkit_user_content_filter_store_save_finish(Ptr, Ptr, *mut Ptr) -> Ptr;
    fn webkit_user_content_filter_unref(Ptr);
    fn webkit_javascript_result_get_js_value(Ptr) -> Ptr;
    fn webkit_web_resource_get_uri(Ptr) -> Str;
    fn webkit_settings_set_user_agent(Ptr, Str);
    fn webkit_settings_set_javascript_can_open_windows_automatically(Ptr, c_int);
    fn webkit_web_context_allow_tls_certificate_for_host(Ptr, Ptr, Str);
    fn webkit_network_proxy_settings_new(Str, *const Str) -> Ptr;
    fn webkit_network_proxy_settings_free(Ptr);
    fn webkit_website_data_manager_set_network_proxy_settings(Ptr, c_int, Ptr);
    fn webkit_authentication_request_get_host(Ptr) -> Str;
    fn webkit_authentication_request_get_port(Ptr) -> c_uint;
    fn webkit_authentication_request_get_realm(Ptr) -> Str;
    fn webkit_authentication_request_get_scheme(Ptr) -> c_int;
    fn webkit_authentication_request_is_for_proxy(Ptr) -> c_int;
    fn webkit_authentication_request_is_retry(Ptr) -> c_int;
    fn webkit_authentication_request_authenticate(Ptr, Ptr);
    fn webkit_authentication_request_cancel(Ptr);
    fn webkit_credential_new(Str, Str, c_int) -> Ptr;
    fn webkit_credential_new_for_certificate(Ptr, c_int) -> Ptr;
    fn webkit_credential_free(Ptr);
    fn webkit_policy_decision_ignore(Ptr);
    fn webkit_response_policy_decision_get_request(Ptr) -> Ptr;
    fn webkit_response_policy_decision_get_response(Ptr) -> Ptr;
    fn webkit_response_policy_decision_is_mime_type_supported(Ptr) -> c_int;
    fn webkit_uri_response_get_content_length(Ptr) -> u64;
    fn webkit_uri_response_get_suggested_filename(Ptr) -> Str;
    fn webkit_download_get_request(Ptr) -> Ptr;
    fn webkit_download_get_response(Ptr) -> Ptr;
    fn webkit_download_get_web_view(Ptr) -> Ptr;
    fn webkit_download_get_received_data_length(Ptr) -> u64;
    fn webkit_download_set_allow_overwrite(Ptr, c_int);
    fn webkit_download_set_destination(Ptr, Str);
    fn webkit_download_cancel(Ptr);
    fn webkit_context_menu_new() -> Ptr;
    fn webkit_context_menu_append(Ptr, Ptr);
    fn webkit_context_menu_get_items(Ptr) -> Ptr;
    fn webkit_context_menu_item_get_stock_action(Ptr) -> c_int;
    fn webkit_context_menu_item_get_gaction(Ptr) -> Ptr;
    fn webkit_context_menu_item_new_separator() -> Ptr;
    fn webkit_context_menu_item_new_from_gaction(Ptr, Str, Ptr) -> Ptr;
    fn webkit_context_menu_item_new_with_submenu(Str, Ptr) -> Ptr;
    fn webkit_hit_test_result_get_context(Ptr) -> c_uint;
    fn webkit_hit_test_result_get_link_uri(Ptr) -> Str;
    fn webkit_hit_test_result_get_image_uri(Ptr) -> Str;
    fn webkit_hit_test_result_get_media_uri(Ptr) -> Str;
    fn webkit_web_view_execute_editing_command(Ptr, Str);
    fn webkit_web_view_execute_editing_command_with_argument(Ptr, Str, Str);
    fn webkit_web_view_get_inspector(Ptr) -> Ptr;
    fn webkit_web_inspector_show(Ptr);
    fn webkit_permission_request_allow(Ptr);
    fn webkit_permission_request_deny(Ptr);
    fn webkit_user_media_permission_request_get_type() -> usize;
    fn webkit_geolocation_permission_request_get_type() -> usize;
    fn webkit_notification_permission_request_get_type() -> usize;
    fn webkit_device_info_permission_request_get_type() -> usize;
    fn webkit_user_media_permission_is_for_audio_device(Ptr) -> c_int;
    fn webkit_user_media_permission_is_for_video_device(Ptr) -> c_int;
    fn webkit_user_media_permission_is_for_display_device(Ptr) -> c_int;
    variadic fn webkit_website_data_manager_new(Str) -> Ptr;
} optional {
    fn webkit_context_menu_item_get_title(Ptr) -> Str;
    fn webkit_context_menu_item_get_action(Ptr) -> Ptr;
    fn webkit_clipboard_permission_request_get_type() -> usize;
    fn webkit_settings_set_enable_mock_capture_devices(Ptr, c_int);
    fn webkit_cookie_manager_get_all_cookies(Ptr, Ptr, Option<ReadyFn>, Ptr);
    fn webkit_cookie_manager_get_all_cookies_finish(Ptr, Ptr, *mut Ptr) -> Ptr;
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

// Only the tray of older desktops and shortcuts need these, so nothing else
// fails without them.
library!(StatusIcons, "libgtk-3.so.0", "libgtk-3-0" {
    fn gtk_status_icon_new_from_pixbuf(Ptr) -> Ptr;
    fn gtk_status_icon_new_from_icon_name(Str) -> Ptr;
    fn gtk_status_icon_set_from_pixbuf(Ptr, Ptr);
    fn gtk_status_icon_set_tooltip_text(Ptr, Str);
    fn gtk_status_icon_set_title(Ptr, Str);
    fn gtk_status_icon_set_visible(Ptr, c_int);
    fn gtk_status_icon_position_menu(Ptr, *mut c_int, *mut c_int, *mut c_int, Ptr);
    fn gtk_menu_popup(Ptr, Ptr, Ptr, *const c_void, Ptr, c_uint, c_uint);
} optional {});

library!(X11, "libX11.so.6", "libx11-6" {
    fn XOpenDisplay(Str) -> Ptr;
    fn XCloseDisplay(Ptr) -> c_int;
    fn XDefaultScreen(Ptr) -> c_int;
    fn XInternAtom(Ptr, Str, c_int) -> c_ulong;
    fn XGetSelectionOwner(Ptr, c_ulong) -> c_ulong;
    fn XDefaultRootWindow(Ptr) -> c_ulong;
    fn XStringToKeysym(Str) -> c_ulong;
    fn XKeysymToKeycode(Ptr, c_ulong) -> u8;
    fn XGrabKey(Ptr, c_int, c_uint, c_ulong, c_int, c_int, c_int) -> c_int;
    fn XUngrabKey(Ptr, c_int, c_uint, c_ulong) -> c_int;
    fn XSync(Ptr, c_int) -> c_int;
    fn XSetErrorHandler(Ptr) -> Ptr;
    fn XPending(Ptr) -> c_int;
    fn XNextEvent(Ptr, Ptr) -> c_int;
    fn XConnectionNumber(Ptr) -> c_int;
} optional {});

/// Every function table.
pub struct Api {
    pub glib: GLib,
    pub gobject: GObject,
    pub gio: Gio,
    pub soup: Soup,
    pub gdk: Gdk,
    pub gtk: Gtk,
    pub cairo: Cairo,
    pub pixbuf: Pixbuf,
    pub jsc: Jsc,
    pub webkit: WebKit,
}

impl Api {
    pub fn load() -> Result<Self, Missing> {
        Ok(Self {
            glib: GLib::load()?,
            gobject: GObject::load()?,
            gio: Gio::load()?,
            soup: Soup::load()?,
            gdk: Gdk::load()?,
            gtk: Gtk::load()?,
            cairo: Cairo::load()?,
            pixbuf: Pixbuf::load()?,
            jsc: Jsc::load()?,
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
