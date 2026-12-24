//! `Element.animate` as it is drawn, on a clock of the test.

use crate::dom::{self, ok, open_page};
use krate_script::Page as Opened;

/// The text a line of script gives.
#[track_caller]
fn eval(page: &mut Opened, source: &str) -> String {
    let json = dom::eval(page, source);
    json.trim_matches('"').to_string()
}

const PAGE: &str = "<style>div { width: 10px; height: 10px } #c { color: rgb(1, 2, 3) !important }
  @keyframes grow { to { width: 110px } } #css { animation: grow 1s linear }</style>
  <div id=a></div><div id=b style='opacity:0.5'></div><div id=c></div><div id=d></div><div id=css></div>
  <script>window.seen = [];
  const style = (el, p) => getComputedStyle(el)[p];</script>";

#[test]
fn keyframes_are_drawn_at_their_times() {
    let mut page = open_page("waapi-drawn", PAGE);
    ok(&mut page, "advance 20");
    eval(
        &mut page,
        "window.x = a.animate([{ opacity: 0, width: '10px' }, { opacity: 1, width: '110px' }], 1000);
         window.y = b.animate({ opacity: 1 }, { duration: 1000, fill: 'forwards' });
         window.z = c.animate({ color: ['red', 'blue'] }, 1000);
         window.w = d.animate([{ width: '20px' }, { width: '40px' }],
           { duration: 500, delay: 200, iterations: 2, direction: 'alternate', fill: 'both', composite: 'add' });
         x.finished.then(() => seen.push('promise'));
         x.onfinish = () => seen.push('event');
         0",
    );
    // Before its first frame it shows its start.
    assert_eq!(
        eval(&mut page, "[x.playState, x.pending, x.currentTime, style(a, 'opacity')].join()"),
        "running,true,0,0"
    );
    ok(&mut page, "advance 16");
    ok(&mut page, "advance 500");
    eval(&mut page, "for (const m of [x, y, z, w]) m.startTime = document.timeline.currentTime - 500; 0");
    assert_eq!(eval(&mut page, "x.currentTime"), "500");
    assert_eq!(
        eval(&mut page, "[style(a, 'opacity'), style(a, 'width'), style(b, 'opacity'), style(c, 'color')].join(' ')"),
        "0.5 60px 0.75 rgb(1, 2, 3)"
    );
    assert_eq!(eval(&mut page, "style(d, 'width')"), "42px");
    assert_eq!(
        eval(&mut page, "[d.getAnimations().length, document.getAnimations().length, x.effect.getComputedTiming().progress.toFixed(2)].join()"),
        "1,5,0.50"
    );
    ok(&mut page, "advance 600");
    assert_eq!(
        eval(&mut page, "[x.playState, style(a, 'opacity'), style(a, 'width'), style(b, 'opacity'), seen.join(' ')].join()"),
        "finished,1,10px,1,promise event"
    );
    assert_eq!(eval(&mut page, "[a.getAnimations().length, b.getAnimations().length].join()"), "0,1");
    // Kept by writing it, then dropped.
    eval(&mut page, "y.commitStyles(); y.cancel(); 0");
    assert_eq!(
        eval(&mut page, "[b.style.opacity, style(b, 'opacity'), y.playState].join()"),
        "1,1,idle"
    );
    // A filling animation at rest asks for no frames.
    ok(&mut page, "advance 1000");
    assert!(!page.doc.animating());
    assert_eq!(eval(&mut page, "style(d, 'width')"), "30px");
}

#[test]
fn an_animation_is_paused_sought_and_reversed() {
    let mut page = open_page("waapi-controls", PAGE);
    ok(&mut page, "advance 20");
    eval(
        &mut page,
        "window.x = a.animate({ width: ['0px', '100px'] }, { duration: 1000, easing: 'steps(4)', fill: 'both' });
         x.pause(); x.currentTime = 500; 0",
    );
    assert_eq!(eval(&mut page, "[x.playState, style(a, 'width')].join()"), "paused,50px");
    ok(&mut page, "advance 100");
    assert_eq!(eval(&mut page, "x.currentTime"), "500");
    eval(&mut page, "x.reverse(); 0");
    ok(&mut page, "advance 16");
    eval(&mut page, "x.startTime = document.timeline.currentTime + 250; 0");
    assert_eq!(
        eval(&mut page, "[x.playbackRate, Math.round(x.currentTime), style(a, 'width')].join()"),
        "-1,250,25px"
    );
    eval(&mut page, "x.effect.updateTiming({ easing: 'linear' }); 0");
    assert_eq!(eval(&mut page, "Math.round(parseFloat(style(a, 'width')))"), "25");
    eval(&mut page, "x.finish(); 0");
    assert_eq!(eval(&mut page, "[x.playState, x.currentTime, style(a, 'width')].join()"), "finished,0,0px");
    // Of a sheet's animation the script sees the time, and can end it.
    eval(&mut page, "window.s = css.getAnimations()[0]; 0");
    assert_eq!(eval(&mut page, "[s.animationName, s.playState, s.effect.getTiming().duration].join()"), "grow,running,1000");
    eval(&mut page, "s.pause(); s.currentTime = 500; 0");
    ok(&mut page, "advance 100");
    assert_eq!(eval(&mut page, "[s.playState, s.currentTime, style(css, 'width')].join()"), "paused,500,60px");
    eval(&mut page, "s.play(); s.finish(); 0");
    ok(&mut page, "advance 40");
    assert_eq!(eval(&mut page, "style(css, 'width')"), "10px");
}

#[test]
fn transform_and_opacity_lay_out_nothing() {
    let mut page = open_page("waapi-work", "<div id=a>text</div><div>more</div>");
    ok(&mut page, "advance 20");
    eval(
        &mut page,
        "a.animate({ opacity: [0, 1], transform: ['none', 'translateX(100px)'] }, { duration: 1000, fill: 'forwards' }); 0",
    );
    ok(&mut page, "advance 100");
    let count = |page: &krate_script::Page, name: &str| {
        let all = page.doc.inner().tree().work.all();
        all.iter().find(|c| c.0 == name).expect("a count").1
    };
    let (laid, styled) = (count(&page, "laid_out"), count(&page, "styled"));
    ok(&mut page, "advance 500");
    assert_eq!(count(&page, "laid_out"), laid);
    assert!(count(&page, "styled") > styled);
    ok(&mut page, "advance 1000");
    let styled = count(&page, "styled");
    ok(&mut page, "advance 1000");
    assert_eq!(count(&page, "styled"), styled);
}

/// The page that compiled scripts run says the same here.
#[test]
fn the_engine_says_what_compiled_pages_say() {
    let script = include_str!("../../../krate-js-rt/tests/pages/animations.js");
    let want = include_str!("../../../krate-js-rt/tests/pages/animations.out");
    let mut page = open_page("waapi-both", &format!("<script>{script}</script>"));
    ok(&mut page, "advance 500");
    let said: Vec<String> = page.take_console().into_iter().map(|e| e.message).collect();
    assert_eq!(said.join("\n"), want.trim_end());
}

#[test]
fn a_script_adds_to_the_animation_of_a_sheet() {
    let mut page = open_page("waapi-over", PAGE);
    ok(&mut page, "advance 20");
    eval(
        &mut page,
        "window.x = css.animate({ width: ['10px', '20px'] }, { duration: 1000, composite: 'add' });
         for (const a of css.getAnimations()) { a.pause(); a.currentTime = 100; } 0",
    );
    ok(&mut page, "advance 40");
    assert_eq!(eval(&mut page, "style(css, 'width')"), "31px");
    eval(&mut page, "css.getAnimations()[0].currentTime = 500; 0");
    ok(&mut page, "advance 40");
    assert_eq!(eval(&mut page, "style(css, 'width')"), "71px");
}

/// The events of CSS animations and transitions, as Chromium gives them; see
/// the page of the compiled tests.
#[test]
fn css_animations_and_transitions_tell_the_engine() {
    let script = include_str!("../../../krate-js-rt/tests/pages/animation_events.js");
    let want = include_str!("../../../krate-js-rt/tests/pages/animation_events.out");
    let mut page = open_page("waapi-events", &format!("<script>{script}</script>"));
    ok(&mut page, "advance 2000");
    let said: Vec<String> = page.take_console().into_iter().map(|e| e.message).collect();
    assert_eq!(said.join("\n"), want.trim_end());
}

/// A page that asks for none has none of them made.
#[test]
fn they_are_made_when_first_asked_for() {
    let mut page = open_page("waapi-lazy", "<div id=a></div>");
    ok(&mut page, "advance 20");
    let made = |page: &mut Opened| {
        let heap = ok(page, "heap");
        let from = heap.find("\"objects\":").expect("a count") + 10;
        let digits = heap[from..].split(|c: char| !c.is_ascii_digit()).next();
        digits.unwrap().parse::<u32>().expect("a number")
    };
    let before = made(&mut page);
    assert_eq!(eval(&mut page, "typeof a.animate"), "function");
    assert!(made(&mut page) < before + 20);
    assert_eq!(eval(&mut page, "a.getAnimations().length + typeof Animation"), "0function");
    assert!(made(&mut page) > before + 50);
}
