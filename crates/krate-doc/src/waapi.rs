//! The animations of scripts, by name, as both script engines ask for them.
//! The picture is made by `blitz_dom::script_animation`.
//!
//! An operation is its name and its strings in one list, and its numbers and
//! node in another. A time that is not set is `NaN`.

use crate::editing::script::Answer;
use blitz_dom::script_animation::{Composite, CssAction, Easing, EffectState, Keyframe, Timing};
use blitz_dom::{BaseDocument, NodeId};

fn composite(code: f64, or: Composite) -> Composite {
    match code as i32 {
        0 => Composite::Replace,
        1 => Composite::Add,
        2 => Composite::Accumulate,
        _ => or,
    }
}

fn state(hold: f64, start: f64, rate: f64) -> EffectState {
    EffectState {
        hold: (!hold.is_nan()).then_some(hold),
        start: (!start.is_nan()).then_some(start),
        rate,
    }
}

/// Delay, end delay, duration, iterations, iteration start, direction and
/// fill, from the start of `n`.
fn timing(n: &[f64], easing: &str) -> Timing {
    let n = |i: usize| n.get(i).copied().unwrap_or(0.0);
    Timing {
        delay: n(0),
        end_delay: n(1),
        duration: n(2),
        iterations: n(3),
        iteration_start: n(4),
        direction: n(5) as u8,
        backwards: n(6) as u8 & 1 != 0,
        forwards: n(6) as u8 & 2 != 0,
        easing: Easing::parse(easing).unwrap_or(Easing::Linear),
    }
}

/// `id, node, timing (7), composite, hold, start, rate, count`, then for each
/// keyframe its offset, composite and number of declarations. The strings are
/// the easing of the whole, then for each keyframe its easing and its
/// properties and values.
fn effect(doc: &mut BaseDocument, n: &[f64], s: &[&[u8]]) {
    let number = |i: usize| n.get(i).copied().unwrap_or(0.0);
    let text = |i: usize| String::from_utf8_lossy(s.get(i).copied().unwrap_or_default());
    let whole = composite(number(9), Composite::Replace);
    let mut at = 1;
    let mut frames = Vec::new();
    for i in 0..number(13) as usize {
        let base = 14 + i * 3;
        let easing = Easing::parse(&text(at)).unwrap_or(Easing::Linear);
        at += 1;
        let mut values = Vec::new();
        for _ in 0..number(base + 2) as usize {
            values.push((text(at).into_owned(), text(at + 1).into_owned()));
            at += 2;
        }
        frames.push(Keyframe {
            offset: number(base),
            easing,
            composite: composite(number(base + 1), whole),
            values,
        });
    }
    doc.set_script_effect(
        number(0) as u64,
        NodeId::from_u64(number(1) as u64),
        timing(n.get(2..).unwrap_or_default(), &text(0)),
        frames,
        state(number(10), number(11), number(12)),
    );
}

/// One operation.
pub fn call(doc: &mut BaseDocument, numbers: &[f64], strings: &[&[u8]]) -> Answer {
    let n = |i: usize| numbers.get(i).copied().unwrap_or(0.0);
    let op = strings.first().copied().unwrap_or_default();
    let s = strings.get(1..).unwrap_or_default();
    let text = |i: usize| String::from_utf8_lossy(s.get(i).copied().unwrap_or_default());
    let numbers_of = |numbers: Vec<f64>| Answer {
        numbers,
        ..Answer::default()
    };
    let texts = |all: Vec<String>| Answer {
        items: all.into_iter().map(String::into_bytes).collect(),
        ..Answer::default()
    };
    match op {
        b"time" => numbers_of(vec![doc.timeline_time()]),
        b"effect" => {
            effect(doc, numbers, s);
            Answer::default()
        }
        b"state" => {
            doc.set_script_effect_state(n(0) as u64, state(n(1), n(2), n(3)));
            Answer::default()
        }
        b"drop" => {
            doc.remove_script_effect(n(0) as u64);
            Answer::default()
        }
        b"progress" => {
            let found = timing(numbers, &text(0)).sample(n(7), n(8));
            numbers_of(found.map_or_else(Vec::new, |f| vec![f.progress, f.iteration]))
        }
        b"easing" => numbers_of(vec![f64::from(u8::from(Easing::parse(&text(0)).is_some()))]),
        b"commit" => {
            let values = doc.script_effect_values(n(0) as u64);
            texts(values.into_iter().flat_map(|(a, b)| [a, b]).collect())
        }
        // Rows of kind, node, name, duration, delay, iterations, current
        // time and whether it is paused.
        b"css" => {
            let of = (n(0) >= 0.0).then(|| NodeId::from_u64(n(0) as u64));
            let rows = doc.css_animations(of).into_iter().flat_map(|a| {
                [
                    u8::from(a.transition).to_string(),
                    a.node.as_u64().to_string(),
                    a.name,
                    a.duration.to_string(),
                    a.delay.to_string(),
                    a.iterations.to_string(),
                    a.current_time.to_string(),
                    u8::from(a.paused).to_string(),
                ]
            });
            texts(rows.collect())
        }
        // `node, transition, action, time` and the name.
        b"cssdo" => {
            let node = NodeId::from_u64(n(0) as u64);
            let action = match n(2) as u8 {
                0 => CssAction::Finish,
                1 => CssAction::Cancel,
                2 => CssAction::Pause,
                3 => CssAction::Play,
                _ => CssAction::Seek(n(3)),
            };
            doc.change_css_animation(node, n(1) != 0.0, &text(0), action);
            Answer::default()
        }
        _ => Answer::default(),
    }
}
