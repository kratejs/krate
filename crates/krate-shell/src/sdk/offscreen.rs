//! Windows nobody sees, and pictures of pages, one or many.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use krate_native_platform::{Picture, ViewRef, WindowOptions};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use serde::{Deserialize, Serialize};

use super::desk::{Desk, platform_error};
use super::page::CAPTURE_WITHIN;
use super::{Args, encode, func, stream};
use crate::registry::Registration;
use crate::shell::scoped_path;

const DEFAULT_FPS: f64 = 10.0;
const MAX_FPS: f64 = 60.0;

#[derive(Default, Deserialize)]
#[serde(default)]
struct OpenOptions {
    path: String,
    width: i32,
    height: i32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    #[default]
    #[serde(alias = "")]
    Png,
    Bgra,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CaptureOptions {
    format: Format,
    full_document: bool,
    fps: f64,
    /// 0 means no limit.
    max_frames: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Frame {
    seq: u64,
    time_ms: u64,
    width: u32,
    height: u32,
    format: Format,
    /// How many were left out before this one, because drawing or whoever
    /// reads them was too slow.
    dropped: u64,
    data: Bytes,
}

fn interval(fps: f64) -> Duration {
    let fps = if fps > 0.0 { fps } else { DEFAULT_FPS };
    Duration::from_secs_f64(1.0 / fps.min(MAX_FPS))
}

/// The frames that did not come while one took this long.
fn missed(busy: Duration, interval: Duration) -> u64 {
    let whole = busy.as_nanos() / interval.as_nanos().max(1);
    u64::try_from(whole).unwrap_or(u64::MAX).saturating_sub(1)
}

impl Desk {
    async fn frame(
        &self,
        view: ViewRef,
        o: &CaptureOptions,
        seq: u64,
        dropped: u64,
    ) -> HostResult<Frame> {
        let whole = o.full_document;
        let drawn = self.ask_engine("the picture", CAPTURE_WITHIN, move |d, answer| {
            d.capture(view, whole, answer)
        });
        let picture: Picture = drawn.await?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let (format, width, height) = (o.format, picture.width, picture.height);
        let data = tokio::task::spawn_blocking(move || match format {
            Format::Png => picture.png(),
            Format::Bgra => picture.bgra(),
        });
        let data = data.await.map_err(|e| HostError::internal(e.to_string()))?;
        Ok(Frame {
            seq,
            time_ms: now.map_or(0, |t| u64::try_from(t.as_millis()).unwrap_or(0)),
            width,
            height,
            format,
            dropped,
            data: data.map_err(platform_error)?,
        })
    }

    /// The view a picture is wanted of, and how.
    fn wanted(&self, mut args: Args) -> HostResult<(ViewRef, CaptureOptions)> {
        let id: String = args.required("window")?;
        let options = args.optional("options")?.unwrap_or_default();
        args.done()?;
        self.app()?;
        Ok((self.view(&id)?.view, options))
    }
}

pub fn area(desk: &Arc<Desk>) -> Vec<Registration> {
    let (open, capture, frames) = (desk.clone(), desk.clone(), desk.clone());
    vec![
        func("krate/offscreen.open", move |ctx, mut args| {
            let desk = open.clone();
            async move {
                let o: OpenOptions = args.optional("options")?.unwrap_or_default();
                args.done()?;
                desk.app()?;
                let claim = desk.windows.claim_next("w");
                let id = claim.id().clone();
                let mut path = o.path;
                if claim.scope::<&str>(&ctx.window, None)? {
                    path = scoped_path(if path.is_empty() { "/" } else { &path }, &id);
                }
                let size = |n: i32, default: i32| if n > 0 { n } else { default };
                let options = WindowOptions {
                    title: "offscreen".into(),
                    width: size(o.width, 1024),
                    height: size(o.height, 768),
                    resizable: true,
                    path,
                    offscreen: true,
                    ..WindowOptions::default()
                };
                desk.on_main(move |desktop| {
                    let (window, view) = desktop.open_window(options)?;
                    claim.open_window(window, view);
                    Ok(())
                })
                .await?;
                encode(&*id)
            }
        }),
        func("krate/offscreen.capture", move |_, args| {
            let desk = capture.clone();
            async move {
                let (view, options) = desk.wanted(args)?;
                encode(&desk.frame(view, &options, 1, 0).await?)
            }
        }),
        stream("krate/offscreen.frames", move |_, args, out| {
            let desk = frames.clone();
            async move {
                let (view, options) = desk.wanted(args)?;
                let interval = interval(options.fps);
                let mut dropped = 0;
                for seq in 1.. {
                    let started = Instant::now();
                    let frame = desk.frame(view, &options, seq, dropped).await?;
                    out.send(encode(&frame)?).await?;
                    if seq == options.max_frames {
                        break;
                    }
                    let busy = started.elapsed();
                    dropped = missed(busy, interval);
                    tokio::time::sleep(interval.saturating_sub(busy)).await;
                }
                Ok(())
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_has_limits() {
        let ms = Duration::from_millis;
        for (fps, want) in [(0.0, 100), (-3.0, 100), (f64::NAN, 100), (4.0, 250)] {
            assert_eq!(interval(fps), ms(want), "{fps}");
        }
        assert_eq!(interval(500.0), interval(60.0));
        for (busy, want) in [(0, 0), (100, 0), (199, 0), (200, 1), (570, 4)] {
            assert_eq!(missed(ms(busy), ms(100)), want, "{busy}");
        }
        let format = |json| serde_json::from_str::<Format>(json).ok();
        assert_eq!(format("\"\""), Some(Format::Png));
        assert_eq!(format("\"bgra\""), Some(Format::Bgra));
        assert_eq!(format("\"gif\""), None);
    }
}
