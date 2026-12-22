//! Printing, finding text, zoom and pictures of the pages.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use krate_native_platform::dialog::Answer;
use krate_native_platform::page::{
    FindEvent, FindOptions, MAX_ZOOM, MIN_ZOOM, Margins, PdfOptions, paper_size,
};
use krate_native_platform::{Desktop, ViewRef};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::{Deserialize, Serialize};

use super::desk::{Desk, platform_error};
use super::{Args, encode, func};
use crate::registry::{Ctx, Registration};

/// The longest text to find, in bytes.
const MAX_TEXT: usize = 4096;
pub const CAPTURE_WITHIN: Duration = Duration::from_secs(30);
const PRINT_WITHIN: Duration = Duration::from_secs(60);

/// Zero, like something left out, means the default.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Pdf {
    landscape: bool,
    print_background: bool,
    page_size: String,
    page_width: f64,
    page_height: f64,
    margins: Option<Margins>,
}

impl Pdf {
    fn options(self) -> Result<PdfOptions, String> {
        let mut out = PdfOptions {
            landscape: self.landscape,
            backgrounds: self.print_background,
            ..PdfOptions::default()
        };
        if self.page_width != 0.0 || self.page_height != 0.0 {
            (out.width, out.height) = (self.page_width, self.page_height);
        } else if !self.page_size.is_empty() {
            (out.width, out.height) = paper_size(&self.page_size).ok_or_else(|| {
                let name = &self.page_size;
                format!("pageSize {name:?} must be A3, A4, A5, Letter, Legal or Tabloid")
            })?;
        }
        out.margins = self.margins.unwrap_or(out.margins);
        out.validate()?;
        Ok(out)
    }
}

impl Desk {
    /// A search found something. Called on the main thread.
    pub fn found(&self, found: &FindEvent) {
        #[derive(Serialize)]
        struct Found<'a> {
            view: &'a str,
            #[serde(flatten)]
            found: &'a FindEvent,
        }
        let views = self.windows.views();
        if let Some(v) = views.iter().find(|v| v.view == found.view) {
            self.find_events.publish(&Found { view: &v.id, found });
        }
    }

    /// The view an operation is about. The empty id is that of the caller.
    fn target(&self, ctx: &Ctx, id: &str) -> HostResult<ViewRef> {
        let id = if id.is_empty() { &*ctx.window } else { id };
        if id.is_empty() {
            return Err(HostError::bad_args(
                "no view given, and the call did not come from a page",
            ));
        }
        Ok(self.view(id)?.view)
    }

    async fn print_to_pdf(&self, view: ViewRef, options: PdfOptions) -> HostResult<Bytes> {
        let failed = |e: std::io::Error| HostError::internal(format!("printing to a PDF: {e}"));
        // Closed, so that the engine can write it, and removed at the end.
        let file = tempfile::Builder::new()
            .prefix("krate-print-")
            .suffix(".pdf")
            .tempfile()
            .map_err(failed)?
            .into_temp_path();
        let to = file.to_path_buf();
        self.ask_engine("printing", PRINT_WITHIN, move |d, answer| {
            d.print_pdf(view, &options, &to, answer)
        })
        .await?;
        let read = move || std::fs::read(<_ as AsRef<Path>>::as_ref(&file));
        let pdf = tokio::task::spawn_blocking(read).await;
        let pdf = pdf.map_err(|e| failed(e.into()))?.map_err(failed)?;
        if !pdf.starts_with(b"%PDF") {
            return Err(HostError::internal("the print job made no PDF"));
        }
        Ok(pdf.into())
    }
}

/// Registers an operation that takes the view first.
fn on_view<T, F, Fut>(
    desk: &Arc<Desk>,
    id: &'static str,
    read: fn(&'static str, &mut Args) -> HostResult<T>,
    run: F,
) -> Registration
where
    T: Send + 'static,
    F: Fn(Arc<Desk>, ViewRef, T) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = HostResult<Payload>> + Send + 'static,
{
    let desk = desk.clone();
    func(id, move |ctx, mut args| {
        let (desk, run) = (desk.clone(), run.clone());
        async move {
            let view: String = args.required("view")?;
            let more = read(id, &mut args)?;
            args.done()?;
            let view = desk.target(&ctx, &view)?;
            run(desk, view, more).await
        }
    })
}

fn nothing(_: &'static str, _: &mut Args) -> HostResult<()> {
    Ok(())
}

pub fn area(desk: &Arc<Desk>) -> Vec<Registration> {
    vec![
        desk.find_events.stream("krate/page.findEvents"),
        on_view(desk, "krate/page.print", nothing, async |desk, view, ()| {
            desk.on_main(move |d| d.print(view)).await?;
            Ok(Payload::null())
        }),
        on_view(
            desk,
            "krate/page.printToPdf",
            pdf_options,
            async |desk, view, o| Ok(Payload::bytes(desk.print_to_pdf(view, o).await?)),
        ),
        on_view(
            desk,
            "krate/page.find",
            find_options,
            async |desk, view, (text, o)| {
                desk.on_main(move |d| {
                    if text.is_empty() {
                        d.stop_find(view)
                    } else {
                        d.find(view, &text, o)
                    }
                })
                .await?;
                Ok(Payload::null())
            },
        ),
        on_view(
            desk,
            "krate/page.stopFind",
            nothing,
            async |desk, view, ()| {
                desk.on_main(move |d| d.stop_find(view)).await?;
                Ok(Payload::null())
            },
        ),
        on_view(desk, "krate/page.zoom", nothing, async |desk, view, ()| {
            encode(&desk.on_main(move |d| d.zoom(view)).await?)
        }),
        on_view(
            desk,
            "krate/page.setZoom",
            zoom,
            async |desk, view, zoom| {
                desk.on_main(move |d| d.set_zoom(view, zoom)).await?;
                Ok(Payload::null())
            },
        ),
        on_view(
            desk,
            "krate/page.capture",
            nothing,
            async |desk, view, ()| {
                let f = move |d: &dyn Desktop, answer: Answer<_>| d.capture(view, false, answer);
                let picture = desk.ask_engine("the picture", CAPTURE_WITHIN, f).await?;
                let png = tokio::task::spawn_blocking(move || picture.png()).await;
                let png = png.map_err(|e| HostError::internal(e.to_string()))?;
                let png = png.map_err(platform_error)?;
                Ok(Payload::bytes(png))
            },
        ),
    ]
}

fn pdf_options(id: &'static str, args: &mut Args) -> HostResult<PdfOptions> {
    let o: Pdf = args.optional("options")?.unwrap_or_default();
    o.options()
        .map_err(|e| HostError::bad_args(format!("{id}: {e}")))
}

fn find_options(id: &'static str, args: &mut Args) -> HostResult<(String, FindOptions)> {
    let text: String = args.required("text")?;
    let options = args.optional("options")?.unwrap_or_default();
    if text.len() > MAX_TEXT {
        let n = text.len();
        return Err(HostError::bad_args(format!(
            "{id}: the text is {n} bytes; the limit is {MAX_TEXT}"
        )));
    }
    Ok((text, options))
}

fn zoom(id: &'static str, args: &mut Args) -> HostResult<f64> {
    let zoom: f64 = args.required("factor")?;
    if (MIN_ZOOM..=MAX_ZOOM).contains(&zoom) {
        return Ok(zoom);
    }
    Err(HostError::bad_args(format!(
        "{id}: zoom factor {zoom} must be between {MIN_ZOOM} and {MAX_ZOOM}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_comes_by_name_or_size() {
        let options = |json: &str| {
            serde_json::from_str::<Pdf>(json)
                .expect("options")
                .options()
        };
        let a4 = options("{}").expect("the default");
        assert_eq!(a4, PdfOptions::default());
        let letter = options(r#"{"pageSize":"letter","landscape":true}"#).expect("a name");
        assert_eq!(letter.sheet(), (11.0, 8.5));
        let own = r#"{"pageSize":"A9","pageWidth":4,"pageHeight":6,"margins":{"top":1}}"#;
        let own = options(own).expect("a size of its own");
        assert_eq!((own.width, own.height), (4.0, 6.0));
        assert_eq!((own.margins.top, own.margins.left), (1.0, 0.0));
        for (bad, why) in [
            (r#"{"pageSize":"A9"}"#, "must be A3"),
            (r#"{"pageWidth":4}"#, "not valid"),
            (r#"{"margins":{"left":-1}}"#, "negative"),
            (r#"{"margins":{"left":5,"right":5}}"#, "no room"),
        ] {
            let e = options(bad).expect_err(bad);
            assert!(e.contains(why), "{e}");
        }
    }
}
