//! A last word when the process dies in a way no Rust code sees: a bad memory
//! access in a library, or an abort.

use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};

static DONE: AtomicBool = AtomicBool::new(false);

/// Writes a line such as `fatal error: SIGSEGV` to the file when that
/// happens; then the process dies as it would have. Only the first call in a
/// process counts.
pub fn note_in(file: File) {
    if !DONE.swap(true, Ordering::SeqCst) {
        os::note_in(file);
    }
}

#[cfg(unix)]
mod os {
    use std::ffi::c_int;
    use std::fs::File;
    use std::mem::MaybeUninit;
    use std::os::fd::IntoRawFd;
    use std::ptr;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicI32, Ordering};

    const SIGNALS: [(c_int, &str); 5] = [
        (
            libc::SIGSEGV,
            "fatal error: SIGSEGV (invalid memory access)\n",
        ),
        (
            libc::SIGBUS,
            "fatal error: SIGBUS (invalid memory access)\n",
        ),
        (libc::SIGILL, "fatal error: SIGILL (invalid instruction)\n"),
        (libc::SIGFPE, "fatal error: SIGFPE (invalid arithmetic)\n"),
        (libc::SIGABRT, "fatal error: SIGABRT (aborted)\n"),
    ];

    static FILE: AtomicI32 = AtomicI32::new(-1);
    /// What each signal did before.
    static BEFORE: OnceLock<[libc::sigaction; SIGNALS.len()]> = OnceLock::new();

    /// Everything here is allowed in a signal handler: a write, and giving
    /// the signal back. The signal then comes again, from the instruction
    /// that caused it or from `abort`.
    extern "C" fn on_signal(signal: c_int) {
        let Some(n) = SIGNALS.iter().position(|(s, _)| *s == signal) else {
            return;
        };
        let text = SIGNALS[n].1;
        let file = FILE.swap(-1, Ordering::SeqCst);
        // SAFETY: the text has the length given, and the old action is one
        // that the system returned.
        unsafe {
            if file >= 0 {
                libc::write(file, text.as_ptr().cast(), text.len());
            }
            match BEFORE.get() {
                Some(before) => libc::sigaction(signal, &raw const before[n], ptr::null_mut()),
                None => libc::signal(signal, libc::SIG_DFL) as c_int,
            };
        }
    }

    pub fn note_in(file: File) {
        FILE.store(file.into_raw_fd(), Ordering::SeqCst);
        BEFORE.get_or_init(|| {
            SIGNALS.map(|(signal, _)| {
                let mut before = MaybeUninit::<libc::sigaction>::zeroed();
                // SAFETY: the structures are complete. A stack that ran over
                // needs the other one, which the standard library sets up.
                unsafe {
                    let mut action: libc::sigaction = MaybeUninit::zeroed().assume_init();
                    action.sa_sigaction = on_signal as extern "C" fn(c_int) as usize;
                    action.sa_flags = libc::SA_ONSTACK;
                    libc::sigemptyset(&raw mut action.sa_mask);
                    libc::sigaction(signal, &raw const action, before.as_mut_ptr());
                    before.assume_init()
                }
            })
        });
    }
}

#[cfg(windows)]
mod os {
    use std::fs::File;
    use std::io::Write;
    use std::sync::OnceLock;

    use windows::Win32::System::Diagnostics::Debug::{
        EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
    };

    /// `EXCEPTION_CONTINUE_SEARCH`: Windows goes on as it would have.
    const GO_ON: i32 = 0;

    static FILE: OnceLock<File> = OnceLock::new();

    unsafe extern "system" fn on_exception(e: *const EXCEPTION_POINTERS) -> i32 {
        // SAFETY: Windows passes the exception, which has a record.
        let code = unsafe { (*(*e).ExceptionRecord).ExceptionCode.0 };
        if let Some(mut file) = FILE.get() {
            let _ = writeln!(file, "fatal error: exception 0x{code:08x}");
        }
        GO_ON
    }

    pub fn note_in(file: File) {
        FILE.get_or_init(|| file);
        // SAFETY: the function has the type Windows wants and lives as long
        // as the process.
        unsafe { SetUnhandledExceptionFilter(Some(on_exception)) };
    }
}

#[cfg(not(any(unix, windows)))]
mod os {
    pub fn note_in(_: std::fs::File) {}
}
