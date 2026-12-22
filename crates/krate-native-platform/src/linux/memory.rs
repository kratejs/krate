//! The website data manager, and what the memory profiles switch off.

use std::cell::Cell;
use std::ffi::c_int;
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::time::Duration;

use krate_native_proto::manifest::MemoryProfile;

use super::ffi::{Ptr, cstr};
use super::{api, app_dir};
use crate::{Error, Options, Result};

/// Keeps no resources between loads. Pages come from the app itself.
const DOCUMENT_VIEWER: c_int = 0;

/// Limits of WebKit's memory pressure handler, for each of its processes.
struct Pressure {
    limit_mb: u32,
    conservative: f64,
    strict: f64,
    poll_seconds: f64,
}

fn pressure(profile: MemoryProfile) -> Option<Pressure> {
    let p = |limit_mb, conservative, strict, poll_seconds| Pressure {
        limit_mb,
        conservative,
        strict,
        poll_seconds,
    };
    match profile {
        MemoryProfile::Performance => None,
        MemoryProfile::Balanced => Some(p(200, 0.5, 0.75, 5.0)),
        MemoryProfile::Minimal => Some(p(150, 0.4, 0.6, 3.0)),
    }
}

/// WebKit reads these when it starts a child process, so they are set before
/// the context exists.
fn apply_pressure(profile: MemoryProfile) {
    let w = &api().webkit;
    let (Some(p), Some(new), Some(free), Some(limit), Some(install)) = (
        pressure(profile),
        w.webkit_memory_pressure_settings_new,
        w.webkit_memory_pressure_settings_free,
        w.webkit_memory_pressure_settings_set_memory_limit,
        w.webkit_website_data_manager_set_memory_pressure_settings,
    ) else {
        return;
    };
    // SAFETY: the settings are created, used and freed here; installing them
    // copies them.
    unsafe {
        let s = new();
        limit(s, p.limit_mb);
        // WebKit wants conservative < strict after every single call.
        if let Some(f) = w.webkit_memory_pressure_settings_set_strict_threshold {
            f(s, p.strict);
        }
        if let Some(f) = w.webkit_memory_pressure_settings_set_conservative_threshold {
            f(s, p.conservative);
        }
        if let Some(f) = w.webkit_memory_pressure_settings_set_kill_threshold {
            f(s, 0.0);
        }
        if let Some(f) = w.webkit_memory_pressure_settings_set_poll_interval {
            f(s, p.poll_seconds);
        }
        install(s);
        free(s);
    }
}

thread_local! {
    static DISK_CACHE: Cell<Option<PathBuf>> = const { Cell::new(None) };
}

thread_local! {
    static TRIMMING: Cell<bool> = const { Cell::new(false) };
}

/// Gives free memory back to the system in a moment, when the handlers of
/// the pages and WebKit's own cleaning up have run.
pub fn trim_soon() {
    if TRIMMING.replace(true) {
        return;
    }
    super::after(Duration::from_millis(400), || {
        TRIMMING.set(false);
        trim();
    });
}

/// GTK, WebKit's libraries, QuickJS and this program share the heap of the C
/// library. Only glibc's keeps freed memory until it is asked.
fn trim() {
    // SAFETY: malloc_trim takes a number and may be called at any time.
    unsafe {
        let program = libloading::os::unix::Library::this();
        if let Ok(f) = program.get::<unsafe extern "C" fn(usize) -> c_int>(b"malloc_trim\0") {
            f(0);
        }
    }
}

/// Removes the throwaway disk cache.
pub fn clean_up() {
    if let Some(dir) = DISK_CACHE.take() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Creates the web context of the app's own pages. Their storage lives in the
/// app's data directory.
pub fn new_context(options: &Options) -> Result<Ptr> {
    use std::os::unix::fs::DirBuilderExt;
    let private = |dir: &Path| {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| Error::failed(format!("creating {}: {e}", dir.display())))
    };
    let data = app_dir("XDG_DATA_HOME", ".local/share", &options.app_id);
    let cache = app_dir("XDG_CACHE_HOME", ".cache", &options.app_id);
    private(&data)?;
    private(&cache)?;
    let trimmed = options.memory != MemoryProfile::Performance;
    // Nothing the app serves is ever read from the disk cache again, so
    // outside the performance profile it goes to a throwaway directory.
    let disk = if trimmed {
        let dir = cache.join(format!("web-{}", std::process::id()));
        private(&dir)?;
        dir
    } else {
        cache.clone()
    };
    if trimmed {
        DISK_CACHE.set(Some(disk.clone()));
    }
    if options.memory == MemoryProfile::Minimal && std::env::var_os("JSC_useJIT").is_none() {
        // SAFETY: this runs on the main thread before WebKit starts anything.
        unsafe { std::env::set_var("JSC_useJIT", "false") };
    }
    apply_pressure(options.memory);

    let w = &api().webkit;
    let path = |p: &Path| cstr(&p.to_string_lossy());
    // SAFETY: the arguments are name and value pairs that end with a null,
    // and WebKit copies them. The context keeps the manager alive.
    unsafe {
        let manager = (w.webkit_website_data_manager_new)(
            c"base-data-directory".as_ptr(),
            path(&data).as_ptr(),
            c"base-cache-directory".as_ptr(),
            path(&cache).as_ptr(),
            c"disk-cache-directory".as_ptr(),
            path(&disk).as_ptr(),
            null::<u8>(),
        );
        let context = (w.webkit_web_context_new_with_website_data_manager)(manager);
        if context.is_null() {
            return Err(Error::failed("WebKit could not create a web context"));
        }
        if trimmed {
            if let Some(f) = w.webkit_web_context_set_cache_model {
                f(context, DOCUMENT_VIEWER);
            }
            if let Some(f) = w.webkit_website_data_manager_set_favicons_enabled {
                f(manager, 0);
            }
            if let Some(f) = w.webkit_website_data_manager_set_itp_enabled {
                f(manager, 0);
            }
            if let Some(f) = w.webkit_web_context_set_spell_checking_enabled {
                f(context, c_int::from(options.features.spellcheck));
            }
        }
        Ok(context)
    }
}

/// Lets pages capture when they do. A test has made-up devices.
fn allow_capture(options: &Options, settings: Ptr) {
    let w = &api().webkit;
    let mock = std::env::var_os("KRATE_NATIVE_MOCK_CAPTURE").is_some_and(|v| !v.is_empty());
    if !mock && !options.features.webrtc {
        return;
    }
    let mock = w
        .webkit_settings_set_enable_mock_capture_devices
        .filter(|_| mock);
    for set in [
        w.webkit_settings_set_enable_media,
        w.webkit_settings_set_enable_media_stream,
        w.webkit_settings_set_enable_webrtc,
        mock,
    ]
    .into_iter()
    .flatten()
    {
        // SAFETY: the settings of a live view.
        unsafe { set(settings, 1) };
    }
}

/// Sets up the engine features of one webview.
pub fn apply_settings(options: &Options, view: Ptr) {
    let w = &api().webkit;
    // SAFETY: the view is alive and owns its settings.
    let settings = unsafe { (w.webkit_web_view_get_settings)(view) };
    if settings.is_null() {
        return;
    }
    // SAFETY: as above.
    unsafe {
        (w.webkit_settings_set_enable_developer_extras)(settings, c_int::from(options.debug));
    }
    if options.memory == MemoryProfile::Performance {
        allow_capture(options, settings);
        return;
    }
    let f = &options.features;
    for (set, on) in [
        (w.webkit_settings_set_enable_media, f.media || f.webrtc),
        (w.webkit_settings_set_enable_mediasource, f.media),
        (w.webkit_settings_set_enable_media_stream, f.webrtc),
        (w.webkit_settings_set_enable_webaudio, f.webaudio),
        (w.webkit_settings_set_enable_webgl, f.webgl),
        (w.webkit_settings_set_enable_webrtc, f.webrtc),
        (w.webkit_settings_set_enable_encrypted_media, f.media),
        // Of no use to an app with one origin.
        (w.webkit_settings_set_enable_dns_prefetching, false),
        (
            w.webkit_settings_set_enable_offline_web_application_cache,
            false,
        ),
        // Keeps whole previous pages alive for the back button.
        (w.webkit_settings_set_enable_page_cache, false),
    ] {
        if let Some(set) = set {
            // SAFETY: as above.
            unsafe { set(settings, c_int::from(on)) };
        }
    }
    allow_capture(options, settings);
}
