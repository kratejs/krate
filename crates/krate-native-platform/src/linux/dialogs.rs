//! `GtkFileChooserNative`, which is the desktop portal's dialog where there
//! is one, and `GtkMessageDialog`.

use std::ffi::{OsString, c_int, c_void};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::null_mut;

use super::ffi::{List, NULL, Ptr, Str, cstr};
use super::{Gtk, api, callback, connect_boxed};
use crate::dialog::{Answer, Chosen, FileDialog, FileMode, MessageDialog, MessageKind, Pressed};
use crate::{Error, Result, WindowRef};

const RESPONSE_ACCEPT: c_int = -3;

/// Matches without regard to case, which GTK's globs do not: `*.png` becomes
/// `*.[pP][nN][gG]`. A pattern with a set of its own stays as it is.
fn any_case(pattern: &str) -> String {
    if pattern.contains('[') {
        return pattern.into();
    }
    let mut out = String::with_capacity(pattern.len() * 2);
    for c in pattern.chars() {
        if c.is_ascii_alphabetic() {
            out.extend(['[', c.to_ascii_lowercase(), c.to_ascii_uppercase(), ']']);
        } else {
            out.push(c);
        }
    }
    out
}

/// The names a file chooser has selected.
///
/// # Safety
/// `chooser` is a live `GtkFileChooser`.
unsafe fn selected(chooser: Ptr) -> Chosen {
    let mut out = Vec::new();
    // SAFETY: the list and its strings are ours to free.
    unsafe {
        let list = (api().gtk.gtk_file_chooser_get_filenames)(chooser).cast::<List>();
        let mut at = list;
        while !at.is_null() {
            let name = (*at).data;
            if !name.is_null() {
                let bytes = std::ffi::CStr::from_ptr(name.cast()).to_bytes().to_vec();
                out.push(PathBuf::from(OsString::from_vec(bytes)));
                (api().glib.g_free)(name);
            }
            at = (*at).next;
        }
        (api().glib.g_slist_free)(list.cast());
    }
    out
}

type Waiting<T> = Option<Answer<T>>;

unsafe extern "C" fn on_files(dialog: Ptr, response: c_int, answer: Ptr) {
    // SAFETY: the signal owns the box; see connect_boxed.
    let answer = unsafe { (*answer.cast::<Waiting<Chosen>>()).take() };
    // SAFETY: the dialog is alive in its signal, which holds a reference; ours
    // goes here.
    let chosen = unsafe {
        let chosen = if response == RESPONSE_ACCEPT {
            selected(dialog)
        } else {
            Vec::new()
        };
        (api().gtk.gtk_native_dialog_destroy)(dialog);
        (api().gobject.g_object_unref)(dialog);
        chosen
    };
    if let Some(answer) = answer {
        callback((), |_| answer(chosen));
    }
}

unsafe extern "C" fn on_button(dialog: Ptr, response: c_int, answer: Ptr) {
    // SAFETY: the signal owns the box; see connect_boxed.
    let answer = unsafe { (*answer.cast::<Waiting<Pressed>>()).take() };
    // SAFETY: the dialog is alive in its signal.
    unsafe { (api().gtk.gtk_widget_destroy)(dialog) };
    if let Some(answer) = answer {
        // The responses of the buttons are their indexes; those of GTK are
        // negative.
        callback((), |_| answer(usize::try_from(response).ok()));
    }
}

impl Gtk {
    fn parent(&self, parent: Option<WindowRef>) -> Ptr {
        parent
            .and_then(|w| self.window(w).ok())
            .map_or(NULL, |w| w.widget)
    }

    pub fn show_file_dialog(
        &self,
        parent: Option<WindowRef>,
        o: &FileDialog,
        answer: Answer<Chosen>,
    ) -> Result<()> {
        let gtk = &api().gtk;
        let parent = self.parent(parent);
        let (action, accept) = match o.mode {
            FileMode::Open => (0, c"_Open"),
            FileMode::Save => (1, c"_Save"),
            FileMode::Folder => (2, c"_Open"),
        };
        let title = cstr(&o.title);
        let title: Str = if o.title.is_empty() {
            null_mut()
        } else {
            title.as_ptr()
        };
        // SAFETY: GTK is initialized and copies every string; the parent is
        // null or an open window.
        unsafe {
            let dialog = (gtk.gtk_file_chooser_native_new)(
                title,
                parent,
                action,
                accept.as_ptr(),
                c"_Cancel".as_ptr(),
            );
            if dialog.is_null() {
                return Err(Error::failed("the file dialog could not be created"));
            }
            (gtk.gtk_native_dialog_set_modal)(dialog, c_int::from(!parent.is_null()));
            if o.multiple && o.mode != FileMode::Save {
                (gtk.gtk_file_chooser_set_select_multiple)(dialog, 1);
            }
            if !o.dir.is_empty() {
                (gtk.gtk_file_chooser_set_current_folder)(dialog, cstr(&o.dir).as_ptr());
            }
            if o.mode == FileMode::Save {
                if !o.name.is_empty() {
                    (gtk.gtk_file_chooser_set_current_name)(dialog, cstr(&o.name).as_ptr());
                }
                (gtk.gtk_file_chooser_set_do_overwrite_confirmation)(
                    dialog,
                    c_int::from(o.confirm_overwrite),
                );
            }
            (gtk.gtk_file_chooser_set_show_hidden)(dialog, c_int::from(o.show_hidden));
            for f in &o.filters {
                let filter = (gtk.gtk_file_filter_new)();
                (gtk.gtk_file_filter_set_name)(filter, cstr(&f.name).as_ptr());
                for p in &f.patterns {
                    (gtk.gtk_file_filter_add_pattern)(filter, cstr(&any_case(p)).as_ptr());
                }
                // The chooser owns the filter now.
                (gtk.gtk_file_chooser_add_filter)(dialog, filter);
            }
            let waiting: Waiting<Chosen> = Some(answer);
            connect_boxed(dialog, c"response", on_files as *const c_void, waiting);
            (gtk.gtk_native_dialog_show)(dialog);
        }
        Ok(())
    }

    pub fn show_message(
        &self,
        parent: Option<WindowRef>,
        o: &MessageDialog,
        answer: Answer<Pressed>,
    ) {
        let gtk = &api().gtk;
        let parent = self.parent(parent);
        let kind = match o.kind {
            MessageKind::Info => 0,
            MessageKind::Warning => 1,
            MessageKind::Question => 2,
            MessageKind::Error => 3,
        };
        let ok = ["OK".to_owned()];
        let buttons = if o.buttons.is_empty() {
            &ok[..]
        } else {
            &o.buttons[..]
        };
        // SAFETY: as above. The texts are arguments of a fixed format.
        unsafe {
            let message = cstr(&o.message);
            let dialog =
                (gtk.gtk_message_dialog_new)(parent, 0, kind, 0, c"%s".as_ptr(), message.as_ptr());
            if !o.title.is_empty() {
                (gtk.gtk_window_set_title)(dialog, cstr(&o.title).as_ptr());
            }
            if !o.detail.is_empty() {
                let detail = cstr(&o.detail);
                (gtk.gtk_message_dialog_format_secondary_text)(
                    dialog,
                    c"%s".as_ptr(),
                    detail.as_ptr(),
                );
            }
            for (i, label) in (0..).zip(buttons) {
                (gtk.gtk_dialog_add_button)(dialog, cstr(label).as_ptr(), i);
            }
            if let Ok(default) = c_int::try_from(o.default)
                && o.default < buttons.len()
            {
                (gtk.gtk_dialog_set_default_response)(dialog, default);
            }
            (gtk.gtk_window_set_modal)(dialog, c_int::from(!parent.is_null()));
            let waiting: Waiting<Pressed> = Some(answer);
            connect_boxed(dialog, c"response", on_button as *const c_void, waiting);
            (gtk.gtk_widget_show_all)(dialog);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::any_case;

    #[test]
    fn patterns_match_any_case() {
        assert_eq!(any_case("*.Png"), "*.[pP][nN][gG]");
        assert_eq!(any_case("*.7z"), "*.7[zZ]");
        assert_eq!(any_case("[ab]*"), "[ab]*");
    }
}
