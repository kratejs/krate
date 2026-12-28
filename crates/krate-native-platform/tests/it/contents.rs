//! Zoom, finding text, pictures and printing.

use std::io::Cursor;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use krate_native_platform::page::{FindOptions, PdfOptions};
use krate_native_platform::{
    Event, ViewRef, WindowCommand as C, WindowEventKind, WindowOptions, WindowRef,
};
use tokio::time::sleep;

use crate::{PATIENCE, Test, input, soon};

/// The page is a red box of the whole window with some words to find.
const PAGE: &str = "document.title = 'Words'; document.body.style.cssText = \
    'margin:0;height:100vh;background:#f00;font:20px sans-serif'; \
    document.body.textContent = 'cat Cat dog cat';";
/// The page tells its zoom by the width it has left.
const WIDTH: &str = "fetch('/report', {method: 'POST', body: innerWidth})";

impl Test {
    async fn zoom_of(&self, view: ViewRef) -> f64 {
        self.on_main(move |d| d.zoom(view)).await.expect("a zoom")
    }

    /// The matches of a search, and which one is highlighted.
    async fn found(&mut self, view: ViewRef, text: &'static str, o: FindOptions) -> (u32, u32) {
        let find = self.on_main(move |d| d.find(view, text, o)).await;
        find.expect("searching");
        loop {
            if let Event::Find(f) = soon("a match", self.events.recv()).await {
                assert_eq!((f.view, &*f.text, f.last), (view, text, true));
                return (f.matches, f.active);
            }
        }
    }

    /// A window on no screen is drawn too.
    async fn out_of_sight(&mut self) {
        let options = WindowOptions {
            offscreen: true,
            ..WindowOptions::default()
        };
        let (window, view) = self.open_with("/blank", options).await;
        let js = "document.body.style = 'margin: 0; background: #00c800; height: 1500px'";
        self.eval(view, js).await;
        self.painted(view).await;
        let picture = self.asked("a picture", move |d, a| d.capture(view, true, a));
        let picture = picture.await.expect("a picture");
        assert!(picture.width >= 640, "{}", picture.width);
        // Only WebKitGTK draws what does not fit into the window.
        let high = if cfg!(target_os = "linux") { 1500 } else { 480 };
        assert!(picture.height >= high, "{}", picture.height);
        let pixels = picture.bgra().expect("pixels");
        assert_eq!(pixels.len() as u32, picture.width * picture.height * 4);
        let [b, g, r, a] = pixels[..4] else {
            unreachable!()
        };
        assert!(
            b < 80 && g > 150 && r < 80 && a == 255,
            "{:?}",
            &pixels[..4]
        );
        self.close(window).await;
    }

    pub async fn contents(&mut self) {
        let options = WindowOptions::default();
        let (w, view) = self.open_with("/blank", options).await;
        self.eval(view, PAGE).await;
        self.zoom(w, view).await;
        self.eval(view, PAGE).await;
        self.words(view).await;
        self.painted(view).await;

        let picture = self.asked("a picture", move |d, a| d.capture(view, false, a));
        let png = picture.await.expect("a picture").png().expect("a PNG");
        let mut picture = png::Decoder::new(Cursor::new(&png[..]))
            .read_info()
            .expect("a PNG");
        let (width, height) = picture.info().size();
        assert!(width >= 640 && height >= 480, "{width}x{height}");
        let mut pixels = vec![0; picture.output_buffer_size().expect("a size")];
        let frame = picture.next_frame(&mut pixels).expect("pixels");
        let last = &pixels[frame.buffer_size() - frame.color_type.samples()..];
        // A display may have colors of its own.
        assert!(last[0] > 200 && last[1] < 80 && last[2] < 80, "{last:?}");

        self.out_of_sight().await;
        self.paper(view).await;
        self.close(w).await;
    }

    /// The page has drawn what it has now.
    async fn painted(&mut self, view: ViewRef) {
        let js = "requestAnimationFrame(() => requestAnimationFrame(() => \
                  fetch('/report', {method: 'POST', body: '1'})))";
        self.eval(view, js).await;
        assert_eq!(self.report(view).await, 1);
    }

    async fn zoom(&mut self, w: WindowRef, view: ViewRef) {
        assert_eq!(self.zoom_of(view).await, 1.0);
        self.eval(view, WIDTH).await;
        let wide = self.report(view).await.as_f64().expect("a width");
        let zoomed = self.on_main(move |d| d.set_zoom(view, 2.0)).await;
        zoomed.expect("zoomed");
        assert_eq!(self.zoom_of(view).await, 2.0);
        let half = format!("Math.abs(innerWidth - {wide} / 2) < 2");
        self.until_page(view, &half, true).await;

        self.control(w, C::Release).await;
        self.window_event(w, WindowEventKind::Released).await;
        let gone = self.on_main(move |d| d.zoom(view)).await;
        assert!(gone.is_err(), "a released view has no zoom");
        self.control(w, C::Show).await;
        self.window_event(w, WindowEventKind::Restored).await;
        self.loaded(view, "/blank").await;
        assert_eq!(self.zoom_of(view).await, 2.0, "it comes back");

        // WebView2 has the zoom keys itself and tells no one.
        if cfg!(windows) {
            let reset = self.on_main(move |d| d.set_zoom(view, 1.0)).await;
            return reset.expect("zoomed");
        }
        self.control(w, C::Focus).await;
        input::wait_for(&self.app, "test /blank").await;
        let (more, less, reset) = if cfg!(target_os = "macos") {
            ("cmd+=", "cmd+-", "cmd+0")
        } else {
            ("ctrl+plus", "ctrl+minus", "ctrl+0")
        };
        for (key, zoom) in [
            (more, 2.5),
            (less, 2.0),
            (reset, 1.0),
            (less, 0.9),
            (reset, 1.0),
        ] {
            input::keys(&self.app, &[key]).await;
            // The key takes its way through the system and the page.
            let end = Instant::now() + PATIENCE;
            while self.zoom_of(view).await != zoom {
                let is = self.zoom_of(view).await;
                assert!(Instant::now() < end, "{key} gave {is}, not {zoom}");
                sleep(Duration::from_millis(30)).await;
            }
        }
    }

    async fn words(&mut self, view: ViewRef) {
        let plain = FindOptions::default();
        let next = FindOptions {
            go_on: true,
            ..plain
        };
        let back = FindOptions {
            backward: true,
            ..next
        };
        let cased = FindOptions {
            match_case: true,
            ..plain
        };
        assert_eq!(self.found(view, "cat", plain).await, (3, 1));
        assert_eq!(self.found(view, "cat", next).await, (3, 2));
        assert_eq!(self.found(view, "cat", back).await, (3, 1));
        assert_eq!(self.found(view, "Cat", cased).await, (1, 1));
        assert_eq!(self.found(view, "bird", plain).await, (0, 0));
        self.on_main(move |d| d.stop_find(view))
            .await
            .expect("stopped");
    }

    async fn paper(&mut self, view: ViewRef) {
        let file: PathBuf =
            std::env::temp_dir().join(format!("krate {} \u{e9}.pdf", std::process::id()));
        let mut sizes = Vec::new();
        for landscape in [false, true] {
            let to = file.clone();
            let options = PdfOptions {
                landscape,
                backgrounds: true,
                ..PdfOptions::default()
            };
            let printed = self.asked("a PDF", move |d, a| d.print_pdf(view, &options, &to, a));
            printed.await.expect("printed");
            let pdf = std::fs::read(&file).expect("the file");
            assert!(pdf.starts_with(b"%PDF"), "{} bytes", pdf.len());
            sizes.push(media_box(&pdf));
            std::fs::remove_file(&file).expect("removed");
        }
        println!("  paper: {sizes:?}");
        // A4 in points. Some systems hide this in a compressed part.
        if let [Some(tall), Some(wide)] = sizes[..] {
            let near = |a: f64, b: f64| (a - b).abs() < 2.0;
            assert!(near(tall.0, 595.0) && near(tall.1, 842.0), "{tall:?}");
            assert!(near(wide.0, 842.0) && near(wide.1, 595.0), "{wide:?}");
        }
    }
}

/// The size of the first sheet.
fn media_box(pdf: &[u8]) -> Option<(f64, f64)> {
    let text = String::from_utf8_lossy(pdf);
    let (_, after) = text.split_once("/MediaBox")?;
    let (numbers, _) = after.trim_start().strip_prefix('[')?.split_once(']')?;
    let numbers: Vec<f64> = numbers
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    match numbers[..] {
        [left, top, right, bottom] => Some((right - left, bottom - top)),
        _ => None,
    }
}
