//! The dialogs of the system. Each runs a message loop until the user is
//! done.

use std::ffi::c_void;

use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, S_OK};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_ERROR_ICON, TD_INFORMATION_ICON,
    TD_WARNING_ICON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_POSITION_RELATIVE_TO_WINDOW,
    TDF_SIZE_TO_CONTENT,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_FORCESHOWHIDDEN,
    FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
    FileSaveDialog, IFileDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IDCANCEL, IDNO, IDYES, MB_DEFBUTTON2, MB_DEFBUTTON3, MB_ICONERROR, MB_ICONINFORMATION,
    MB_ICONWARNING, MB_OK, MB_YESNO, MB_YESNOCANCEL, MESSAGEBOX_STYLE, MessageBoxW,
};
use windows::core::{BOOL, HRESULT, HSTRING, Interface, PCWSTR, s, w};

use super::wide;
use super::window::{Hwnd, owner};
use crate::dialog::{Chosen, FileDialog, FileMode, MessageDialog, MessageKind, Pressed};

/// The number of the first button; the common ones are below.
const FIRST_BUTTON: i32 = 100;

fn path_of(item: &IShellItem) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    // SAFETY: the name is copied and then freed as COM asks for.
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = std::ffi::OsString::from_wide(name.as_wide());
        CoTaskMemFree(Some(name.0.cast::<c_void>()));
        Some(path.into())
    }
}

/// The extension a name without one gets: the first of the first filter.
fn default_extension(dialog: &FileDialog) -> Option<&str> {
    let pattern = dialog.filters.first()?.patterns.first()?;
    let extension = pattern.strip_prefix("*.")?;
    (!extension.is_empty() && !extension.contains(['*', '?'])).then_some(extension)
}

fn choose(parent: Option<Hwnd>, o: &FileDialog) -> windows::core::Result<Chosen> {
    let save = o.mode == FileMode::Save;
    // SAFETY: COM is initialized on this thread, and every string outlives
    // the call it is passed to.
    unsafe {
        let dialog: IFileDialog = if save {
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?
        } else {
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?
        };
        let mut options = FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_PATHMUSTEXIST;
        for (on, option) in [
            (o.mode == FileMode::Folder, FOS_PICKFOLDERS),
            (o.mode == FileMode::Open, FOS_FILEMUSTEXIST),
            (o.multiple && !save, FOS_ALLOWMULTISELECT),
            (o.show_hidden, FOS_FORCESHOWHIDDEN),
            (save && o.confirm_overwrite, FOS_OVERWRITEPROMPT),
        ] {
            if on {
                options |= option;
            }
        }
        dialog.SetOptions(options)?;
        if !o.title.is_empty() {
            dialog.SetTitle(&wide(&o.title))?;
        }
        if !o.name.is_empty() {
            dialog.SetFileName(&wide(&o.name))?;
        }
        if !o.dir.is_empty() {
            // A directory that is gone leaves the choice to the dialog.
            let dir = wide(&o.dir.replace('/', "\\"));
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&dir, None) {
                dialog.SetFolder(&item)?;
            }
        }
        let filters: Vec<(HSTRING, HSTRING)> = o
            .filters
            .iter()
            .map(|f| (wide(&f.name), wide(&f.patterns.join(";"))))
            .collect();
        let specs: Vec<COMDLG_FILTERSPEC> = filters
            .iter()
            .map(|(name, patterns)| COMDLG_FILTERSPEC {
                pszName: PCWSTR(name.as_ptr()),
                pszSpec: PCWSTR(patterns.as_ptr()),
            })
            .collect();
        if !specs.is_empty() && o.mode != FileMode::Folder {
            dialog.SetFileTypes(&specs)?;
            if let Some(extension) = default_extension(o).filter(|_| save) {
                dialog.SetDefaultExtension(&wide(extension))?;
            }
        }
        dialog.Show(Some(owner(parent)))?;
        if save {
            return Ok(path_of(&dialog.GetResult()?).into_iter().collect());
        }
        let items = dialog.cast::<IFileOpenDialog>()?.GetResults()?;
        let count = items.GetCount()?;
        Ok((0..count)
            .filter_map(|i| path_of(&items.GetItemAt(i).ok()?))
            .collect())
    }
}

pub fn files(parent: Option<Hwnd>, dialog: &FileDialog) -> Chosen {
    choose(parent, dialog).unwrap_or_else(|e| {
        if e.code() != ERROR_CANCELLED.to_hresult() {
            eprintln!("krate: a file dialog failed: {e}");
        }
        Vec::new()
    })
}

type TaskDialogFn =
    unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> HRESULT;

/// The dialog with buttons of any name. Only version 6 of the controls has
/// it, which a program gets by naming it in its manifest, so it is looked up.
fn task_dialog() -> Option<TaskDialogFn> {
    // SAFETY: the function has this type in every version that has it.
    unsafe {
        let library = LoadLibraryW(w!("comctl32.dll")).ok()?;
        let f = GetProcAddress(library, s!("TaskDialogIndirect"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            TaskDialogFn,
        >(f))
    }
}

pub fn message(parent: Option<Hwnd>, app: &str, o: &MessageDialog) -> Pressed {
    let title = wide(if o.title.is_empty() { app } else { &o.title });
    match task_dialog() {
        Some(show) => with_task_dialog(show, owner(parent), &title, o),
        None => with_message_box(owner(parent), &title, o),
    }
}

fn with_task_dialog(
    show: TaskDialogFn,
    owner: HWND,
    title: &HSTRING,
    o: &MessageDialog,
) -> Pressed {
    let labels: Vec<HSTRING> = if o.buttons.is_empty() {
        vec![wide("OK")]
    } else {
        o.buttons.iter().map(|b| wide(b)).collect()
    };
    let buttons: Vec<TASKDIALOG_BUTTON> = (FIRST_BUTTON..)
        .zip(&labels)
        .map(|(id, label)| TASKDIALOG_BUTTON {
            nButtonID: id,
            pszButtonText: PCWSTR(label.as_ptr()),
        })
        .collect();
    let (message, detail) = (wide(&o.message), wide(&o.detail));
    let mut flags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_SIZE_TO_CONTENT;
    if !owner.is_invalid() {
        flags |= TDF_POSITION_RELATIVE_TO_WINDOW;
    }
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner,
        dwFlags: flags,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: match o.kind {
                MessageKind::Info | MessageKind::Question => TD_INFORMATION_ICON,
                MessageKind::Warning => TD_WARNING_ICON,
                MessageKind::Error => TD_ERROR_ICON,
            },
        },
        pszMainInstruction: PCWSTR(message.as_ptr()),
        pszContent: PCWSTR(detail.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: FIRST_BUTTON + i32::try_from(o.default).unwrap_or(0),
        ..TASKDIALOGCONFIG::default()
    };
    let mut pressed = 0;
    // SAFETY: the structure and what it points to outlive the call.
    let result = unsafe {
        show(
            &raw const config,
            &raw mut pressed,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if result != S_OK {
        eprintln!("krate: a message dialog failed: 0x{:08x}", result.0);
    }
    // Escape and the close button press the common "Cancel".
    let index = usize::try_from(pressed.checked_sub(FIRST_BUTTON)?).ok()?;
    (index < buttons.len()).then_some(index)
}

/// Without version 6 the buttons have the names of the system, so the text
/// says which stands for which.
fn with_message_box(owner: HWND, title: &HSTRING, o: &MessageDialog) -> Pressed {
    let mut text = o.message.clone();
    if !o.detail.is_empty() {
        text.push_str("\n\n");
        text.push_str(&o.detail);
    }
    let names: &[&str] = match o.buttons.len() {
        0 | 1 => &[],
        2 => &["Yes", "No"],
        _ => &["Yes", "No", "Cancel"],
    };
    if !names.is_empty() {
        text.push('\n');
    }
    for (name, button) in names.iter().zip(&o.buttons) {
        text.push_str(&format!("\n{name}: {button}"));
    }
    let buttons = [MB_OK, MB_YESNO, MB_YESNOCANCEL][names.len().saturating_sub(1)];
    let icon = match o.kind {
        MessageKind::Info | MessageKind::Question => MB_ICONINFORMATION,
        MessageKind::Warning => MB_ICONWARNING,
        MessageKind::Error => MB_ICONERROR,
    };
    let default = match o.default {
        1 => MB_DEFBUTTON2,
        2 => MB_DEFBUTTON3,
        _ => MESSAGEBOX_STYLE(0),
    };
    // SAFETY: the strings outlive the call.
    let pressed =
        unsafe { MessageBoxW(Some(owner), &wide(&text), title, buttons | icon | default) };
    match pressed {
        IDYES => Some(0),
        IDNO => Some(1),
        // Closing a box without a "Cancel" also says so.
        IDCANCEL => (names.len() == 3).then_some(2),
        _ => Some(0),
    }
}
