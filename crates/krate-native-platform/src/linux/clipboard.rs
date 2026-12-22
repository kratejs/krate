//! The clipboard. Reading asks the program that owns it, which answers when
//! it likes; nothing here waits for that.

use std::ffi::{CString, c_int, c_uint};
use std::ptr::{null, null_mut, slice_from_raw_parts};

use bytes::Bytes;

use super::ffi::{NULL, Ptr, Str, TargetEntry, cstr, text};
use super::{Owned, api, callback};
use crate::clipboard::{Entry, FILES, PNG, RTF, TEXT};
use crate::dialog::Answer;
use crate::{Error, Result};

const BITS: c_int = 8;

fn atom(name: &str) -> Ptr {
    // SAFETY: GDK copies the name.
    unsafe { (api().gdk.gdk_atom_intern)(cstr(name).as_ptr(), 0) }
}

fn clipboard() -> Ptr {
    // SAFETY: GTK is initialized; it owns the clipboard.
    unsafe { (api().gtk.gtk_clipboard_get)(atom("CLIPBOARD")) }
}

/// The image formats GTK can turn a PNG into on this system, PNG first.
fn image_targets() -> Vec<String> {
    let gtk = &api().gtk;
    let mut out = vec![PNG.to_owned()];
    // SAFETY: the list and the table are ours; the names are copied.
    unsafe {
        let list = (gtk.gtk_target_list_new)(null(), 0);
        (gtk.gtk_target_list_add_image_targets)(list, 0, 1);
        let mut count = 0;
        let table = (gtk.gtk_target_table_new_from_list)(list, &raw mut count);
        for i in 0..usize::try_from(count).unwrap_or(0) {
            let name = text((*table.add(i)).target);
            if name.starts_with("image/") && !out.contains(&name) {
                out.push(name);
            }
        }
        if !table.is_null() {
            (gtk.gtk_target_table_free)(table, count);
        }
        (gtk.gtk_target_list_unref)(list);
    }
    out
}

/// The names under which GTK programs look for a format.
fn targets(format: &str) -> Vec<String> {
    let names = match format {
        PNG => return image_targets(),
        TEXT => vec![
            "UTF8_STRING",
            "text/plain;charset=utf-8",
            TEXT,
            "STRING",
            "TEXT",
        ],
        RTF => vec![RTF, "application/rtf"],
        other => vec![other],
    };
    names.into_iter().map(str::to_owned).collect()
}

/// The format a target stands for; `None` for what is not data.
fn format_of(target: &str) -> Option<&str> {
    Some(match target {
        "TARGETS" | "TIMESTAMP" | "MULTIPLE" | "SAVE_TARGETS" | "DELETE" => return None,
        "UTF8_STRING" | "STRING" | "TEXT" | "COMPOUND_TEXT" | "text/plain;charset=utf-8" => TEXT,
        "application/rtf" => RTF,
        other => other,
    })
}

/// Loads an image file into a `GdkPixbuf`.
pub fn pixbuf(image: &[u8]) -> Result<Owned> {
    let mut error = NULL;
    // SAFETY: the stream only lives here, and so does the image it reads.
    let pixbuf = unsafe {
        let bytes = (api().glib.g_bytes_new)(image.as_ptr().cast(), image.len());
        let stream = Owned::new((api().gio.g_memory_input_stream_new_from_bytes)(bytes));
        (api().glib.g_bytes_unref)(bytes);
        let stream = stream.ok_or_else(|| Error::failed("no memory for the image"))?;
        (api().pixbuf.gdk_pixbuf_new_from_stream)(stream.0, NULL, &raw mut error)
    };
    let reason = take_error(error);
    Owned::new(pixbuf).ok_or_else(|| Error::failed(format!("not a valid image: {reason}")))
}

/// The message of a `GError`, which is freed.
fn take_error(error: Ptr) -> String {
    /// `GError`.
    #[repr(C)]
    struct GError {
        domain: u32,
        code: c_int,
        message: Str,
    }
    if error.is_null() {
        return String::new();
    }
    // SAFETY: the caller got the error from GLib and gives it away.
    unsafe {
        let message = text((*error.cast::<GError>()).message);
        (api().glib.g_error_free)(error);
        message
    }
}

fn png_of(pixbuf: Ptr) -> Option<Bytes> {
    let (mut data, mut len) = (null_mut::<u8>(), 0usize);
    let mut error = NULL;
    // SAFETY: the pixbuf is alive; the buffer is ours to free.
    unsafe {
        let ok = (api().pixbuf.gdk_pixbuf_save_to_bufferv)(
            pixbuf,
            &raw mut data,
            &raw mut len,
            c"png".as_ptr(),
            null_mut(),
            null_mut(),
            &raw mut error,
        );
        take_error(error);
        if ok == 0 || data.is_null() {
            return None;
        }
        let png = Bytes::copy_from_slice(&*slice_from_raw_parts(data, len));
        (api().glib.g_free)(data.cast());
        Some(png)
    }
}

/// What this app serves while it owns the clipboard.
type Served = Vec<Entry>;

unsafe extern "C" fn on_get(_: Ptr, selection: Ptr, info: c_uint, served: Ptr) {
    callback((), |_| {
        // SAFETY: GTK keeps the box until on_clear.
        let served = unsafe { &*served.cast::<Served>() };
        let Some(e) = served.get(info as usize) else {
            return;
        };
        let gtk = &api().gtk;
        let len = c_int::try_from(e.data.len()).unwrap_or(c_int::MAX);
        // SAFETY: GTK copies the data.
        unsafe {
            let target = (gtk.gtk_selection_data_get_target)(selection);
            if e.format == TEXT {
                // Converts to the encoding that was asked for.
                (gtk.gtk_selection_data_set_text)(selection, e.data.as_ptr().cast(), len);
            } else if e.format == PNG && target != atom(PNG) {
                if let Ok(image) = pixbuf(&e.data) {
                    (gtk.gtk_selection_data_set_pixbuf)(selection, image.0);
                }
            } else {
                (gtk.gtk_selection_data_set)(selection, target, BITS, e.data.as_ptr(), len);
            }
        }
    });
}

unsafe extern "C" fn on_clear(_: Ptr, served: Ptr) {
    // SAFETY: GTK calls this once, when another owner takes over.
    drop(unsafe { Box::from_raw(served.cast::<Served>()) });
}

/// Replaces the clipboard. Without entries it becomes empty.
pub fn write(mut entries: Served) -> Result<()> {
    entries.retain(|e| !e.data.is_empty());
    if entries.is_empty() {
        // SAFETY: GTK is initialized.
        unsafe { (api().gtk.gtk_clipboard_clear)(clipboard()) };
        return Ok(());
    }
    if let Some(files) = entries.iter().find(|e| e.format == FILES) {
        // What the file managers of GNOME and KDE paste as a copy.
        let list = String::from_utf8_lossy(&files.data);
        let list: Vec<&str> = list.lines().collect();
        let copy = format!("copy\n{}", list.join("\n"));
        entries.push(Entry::new("x-special/gnome-copied-files", copy));
    }
    let names: Vec<(CString, usize)> = entries
        .iter()
        .enumerate()
        .flat_map(|(i, e)| targets(&e.format).into_iter().map(move |t| (cstr(&t), i)))
        .collect();
    let table: Vec<TargetEntry> = names
        .iter()
        .map(|(name, i)| TargetEntry {
            target: name.as_ptr(),
            flags: 0,
            info: c_uint::try_from(*i).unwrap_or(c_uint::MAX),
        })
        .collect();
    let count = c_uint::try_from(table.len()).map_err(|_| Error::failed("too many formats"))?;
    let served = Box::into_raw(Box::new(entries));
    // SAFETY: GTK copies the table. It owns the box from here on when it
    // returns true.
    let owned = unsafe {
        (api().gtk.gtk_clipboard_set_with_data)(
            clipboard(),
            table.as_ptr(),
            count,
            on_get,
            on_clear,
            served.cast(),
        )
    };
    if owned == 0 {
        // SAFETY: GTK did not take it.
        drop(unsafe { Box::from_raw(served) });
        return Err(Error::failed("another program holds the clipboard"));
    }
    Ok(())
}

pub type Read = Answer<Option<Bytes>>;

/// A read that tries one target after the other.
struct Asking {
    answer: Read,
    left: Vec<String>,
    format: String,
}

unsafe extern "C" fn on_contents(_: Ptr, selection: Ptr, asking: Ptr) {
    // SAFETY: `ask_next` made it for this one call.
    let asking = unsafe { Box::from_raw(asking.cast::<Asking>()) };
    let gtk = &api().gtk;
    // SAFETY: GTK owns the data, which is copied.
    let data = unsafe {
        let data = (gtk.gtk_selection_data_get_data)(selection);
        let len = usize::try_from((gtk.gtk_selection_data_get_length)(selection)).unwrap_or(0);
        (!data.is_null() && len > 0)
            .then(|| Bytes::copy_from_slice(&*slice_from_raw_parts(data, len)))
    };
    callback((), |_| match data {
        Some(data) => (asking.answer)(Some(data)),
        None => ask_next(asking),
    });
}

unsafe extern "C" fn on_text(_: Ptr, s: Str, answer: Ptr) {
    // SAFETY: `read` made it for this one call; GTK owns the text.
    let (answer, s) = unsafe { (Box::from_raw(answer.cast::<Read>()), text(s)) };
    callback((), |_| answer((!s.is_empty()).then(|| s.into())));
}

unsafe extern "C" fn on_image(_: Ptr, image: Ptr, answer: Ptr) {
    // SAFETY: `ask_next` made it for this one call.
    let answer = unsafe { Box::from_raw(answer.cast::<Read>()) };
    let png = if image.is_null() { None } else { png_of(image) };
    callback((), |_| answer(png));
}

fn ask_next(mut asking: Box<Asking>) {
    let gtk = &api().gtk;
    // SAFETY: every request gets a box that its callback frees; GTK calls it
    // once, also when nobody answers.
    unsafe {
        if asking.left.is_empty() {
            if asking.format == PNG {
                // An image in another format.
                let answer = Box::into_raw(Box::new(asking.answer));
                (gtk.gtk_clipboard_request_image)(clipboard(), on_image, answer.cast());
            } else {
                (asking.answer)(None);
            }
            return;
        }
        let target = atom(&asking.left.remove(0));
        let asking = Box::into_raw(asking);
        (gtk.gtk_clipboard_request_contents)(clipboard(), target, on_contents, asking.cast());
    }
}

/// Reads one format; the answer is `None` when the clipboard has none.
pub fn read(format: &str, answer: Read) {
    if format == TEXT {
        let answer = Box::into_raw(Box::new(answer));
        // SAFETY: as in ask_next.
        unsafe { (api().gtk.gtk_clipboard_request_text)(clipboard(), on_text, answer.cast()) };
        return;
    }
    let left = match format {
        PNG => vec![PNG.to_owned()],
        other => targets(other),
    };
    ask_next(Box::new(Asking {
        answer,
        left,
        format: format.into(),
    }));
}

unsafe extern "C" fn on_targets(_: Ptr, atoms: *mut Ptr, count: c_int, answer: Ptr) {
    // SAFETY: `formats` made it for this one call; GTK owns the atoms, and
    // the names are ours to free.
    let (answer, formats) = unsafe {
        let answer = Box::from_raw(answer.cast::<Answer<Vec<String>>>());
        let mut formats: Vec<String> = Vec::new();
        for i in 0..usize::try_from(count).unwrap_or(0) {
            if atoms.is_null() {
                break;
            }
            let name = (api().gdk.gdk_atom_name)(*atoms.add(i));
            let target = text(name.cast());
            (api().glib.g_free)(name);
            if let Some(format) = format_of(&target)
                && !formats.iter().any(|f| f == format)
            {
                formats.push(format.into());
            }
        }
        (answer, formats)
    };
    callback((), |_| answer(formats));
}

/// Lists what the clipboard holds.
pub fn formats(answer: Answer<Vec<String>>) {
    let answer = Box::into_raw(Box::new(answer));
    // SAFETY: as in ask_next.
    unsafe { (api().gtk.gtk_clipboard_request_targets)(clipboard(), on_targets, answer.cast()) };
}
