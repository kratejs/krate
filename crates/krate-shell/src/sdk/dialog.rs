//! File and message dialogs. A file the user picks may be read and written by
//! the app from then on.

use std::path::Path;
use std::sync::Arc;

use krate_native_platform::WindowRef;
use krate_native_platform::dialog::{
    Chosen, FileDialog, FileFilter, FileMode, MessageDialog, MessageKind,
};
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::Deserialize;

use super::desk::Desk;
use super::{Args, encode, func};
use crate::registry::Registration;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Filter {
    name: String,
    patterns: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FileOptions {
    title: String,
    dir: String,
    name: String,
    filters: Vec<Filter>,
    multiple: bool,
    show_hidden: bool,
    overwrite: bool,
    window: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct MessageOptions {
    kind: u8,
    title: String,
    message: String,
    detail: String,
    buttons: Vec<String>,
    default: i64,
    window: String,
}

impl Desk {
    /// The window a dialog belongs to. Without one it stands alone, as when
    /// the main window is closed.
    fn dialog_parent(&self, id: &str) -> Option<WindowRef> {
        self.window(id).ok().map(|v| v.on)
    }

    async fn files(&self, mode: FileMode, mut args: Args) -> HostResult<Vec<String>> {
        let o: FileOptions = args.optional("options")?.unwrap_or_default();
        args.done()?;
        let parent = self.dialog_parent(&o.window);
        let dialog = FileDialog {
            mode,
            title: o.title,
            dir: o.dir,
            name: o.name,
            filters: o
                .filters
                .into_iter()
                .map(|f| FileFilter {
                    name: f.name,
                    patterns: f.patterns,
                })
                .collect(),
            multiple: o.multiple,
            show_hidden: o.show_hidden,
            confirm_overwrite: o.overwrite,
        };
        let chosen: Chosen = self
            .ask(move |d, answer| d.file_dialog(parent, dialog, answer))
            .await?;
        let mut out = Vec::with_capacity(chosen.len());
        for path in chosen {
            self.granted(&path);
            out.push(path.to_string_lossy().into_owned());
        }
        Ok(out)
    }

    /// Lets the app use a file the user handed it.
    pub fn granted(&self, path: &Path) {
        // One that is gone again, or whose folder is, cannot be used anyway.
        let _ = self.files.grant(path);
    }

    async fn message(&self, mut args: Args) -> HostResult<Payload> {
        let o: MessageOptions = args.optional("options")?.unwrap_or_default();
        args.done()?;
        let parent = self.dialog_parent(&o.window);
        let dialog = MessageDialog {
            kind: match o.kind {
                1 => MessageKind::Warning,
                2 => MessageKind::Error,
                3 => MessageKind::Question,
                _ => MessageKind::Info,
            },
            title: o.title,
            message: o.message,
            detail: o.detail,
            buttons: o.buttons,
            // No button has a number below zero or this high.
            default: usize::try_from(o.default).unwrap_or(usize::MAX),
        };
        let pressed = self
            .ask(move |d, answer| d.message_dialog(parent, dialog, answer))
            .await?;
        encode(&pressed.map_or(-1, |n| i64::try_from(n).unwrap_or(-1)))
    }
}

pub fn area(desk: &Arc<Desk>) -> Vec<Registration> {
    let open = |id: &'static str, mode: FileMode| {
        let desk = desk.clone();
        func(id, move |_, args| {
            let desk = desk.clone();
            async move { encode(&desk.files(mode, args).await?) }
        })
    };
    let (save, message) = (desk.clone(), desk.clone());
    vec![
        open("krate/dialog.openFile", FileMode::Open),
        open("krate/dialog.openFolder", FileMode::Folder),
        func("krate/dialog.saveFile", move |_, args| {
            let desk = save.clone();
            async move { encode(&desk.files(FileMode::Save, args).await?.first()) }
        }),
        func("krate/dialog.message", move |_, args| {
            let desk = message.clone();
            async move { desk.message(args).await }
        }),
    ]
}
