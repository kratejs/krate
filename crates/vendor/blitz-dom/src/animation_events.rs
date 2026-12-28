//! Krate patch: what CSS animations and transitions tell scripts.
//!
//! The document notes the phase of each one it has a set for, after a style
//! traversal and when the events are taken, and queues an event for each
//! change, as css-animations-2 and css-transitions-2 say. Elements that do
//! not animate are never looked at.

use std::collections::HashMap;

use style::animation::{AnimationState, KeyframesIterationState};
use style::selector_parser::PseudoElement;

use crate::{BaseDocument, NodeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationEventKind {
    AnimationStart,
    AnimationIteration,
    AnimationEnd,
    AnimationCancel,
    TransitionRun,
    TransitionStart,
    TransitionEnd,
    TransitionCancel,
}

impl AnimationEventKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::AnimationStart => "animationstart",
            Self::AnimationIteration => "animationiteration",
            Self::AnimationEnd => "animationend",
            Self::AnimationCancel => "animationcancel",
            Self::TransitionRun => "transitionrun",
            Self::TransitionStart => "transitionstart",
            Self::TransitionEnd => "transitionend",
            Self::TransitionCancel => "transitioncancel",
        }
    }
}

#[derive(Clone, Debug)]
pub struct AnimationEventRecord {
    pub target: NodeId,
    pub kind: AnimationEventKind,
    /// The animation's name, or the property in transition.
    pub name: String,
    /// In seconds.
    pub elapsed: f64,
    /// "", "::before" or "::after".
    pub pseudo: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Before,
    Active,
    After,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    node: NodeId,
    pseudo: u8,
    transition: bool,
    name: String,
    /// Which of the same name.
    nth: usize,
}

#[derive(Clone, Copy, Debug)]
struct Seen {
    phase: Phase,
    iteration: f64,
    delay: f64,
    duration: f64,
    active: f64,
    /// The time on the animation clock at which the active time was zero.
    zero: f64,
    /// The active time it stands at.
    paused: Option<f64>,
    /// Tells a transition from one that replaced it.
    started: f64,
    /// Its place in the list of its element.
    index: usize,
}

impl Seen {
    fn time(&self, now: f64) -> f64 {
        self.paused.unwrap_or(now - self.zero)
    }

    fn phase_at(&self, time: f64) -> Phase {
        if time < -1e-9 {
            Phase::Before
        } else if time >= self.active - 1e-9 {
            Phase::After
        } else {
            Phase::Active
        }
    }
}

/// Times shorter than this are no time: see the zero durations of
/// `maybe_start_animations`.
const NOTHING: f64 = 1e-6;
const MOST_QUEUED: usize = 4096;

#[derive(Default)]
pub struct AnimationEvents {
    seen: HashMap<Key, Seen>,
    queue: Vec<(f64, AnimationEventRecord)>,
    /// Something began, ended or moved since this was last asked.
    moved: bool,
}

fn pseudo_of(pseudo: &Option<PseudoElement>) -> Option<u8> {
    match pseudo {
        None => Some(0),
        Some(PseudoElement::Before) => Some(1),
        Some(PseudoElement::After) => Some(2),
        Some(_) => None,
    }
}

fn rounded(seconds: f64) -> f64 {
    (seconds * 1e6).round() / 1e6
}

impl BaseDocument {
    /// Notes the phases at `now` and queues what changed.
    pub(crate) fn note_animation_phases(&mut self, now: f64) {
        if self.animation_events.seen.is_empty() && self.animations.sets.read().is_empty() {
            return;
        }
        let mut found: Vec<(Key, Seen)> = Vec::new();
        for (key, set) in self.animations.sets.read().iter() {
            let node = NodeId::from_u64(key.node.id() as u64);
            let Some(pseudo) = pseudo_of(&key.pseudo_element) else {
                continue;
            };
            let mut push = |key: Key, mut seen: Seen| {
                seen.phase = seen.phase_at(seen.time(now));
                let at = seen.time(now).clamp(0.0, seen.active);
                if seen.duration > 0.0 {
                    seen.iteration = (at / seen.duration).floor();
                    // The end of the last one is still that one.
                    if seen.phase == Phase::After {
                        seen.iteration = ((at / seen.duration).ceil() - 1.0).max(0.0);
                    }
                }
                found.push((key, seen));
            };
            for (index, t) in set.transitions.iter().enumerate() {
                if t.state == AnimationState::Canceled {
                    continue;
                }
                let property = &t.property_animation;
                let duration = property.duration;
                let zero = if t.state == AnimationState::Finished {
                    now - duration - 1.0
                } else {
                    t.start_time
                };
                let name = property.property_id().name().into_owned();
                push(
                    Key { node, pseudo, transition: true, name, nth: 0 },
                    Seen {
                        phase: Phase::Before,
                        iteration: 0.0,
                        delay: t.delay,
                        duration,
                        active: duration,
                        zero,
                        paused: None,
                        started: t.start_time,
                        index,
                    },
                );
            }
            let mut names: Vec<&str> = Vec::new();
            for (index, a) in set.animations.iter().enumerate() {
                if a.state == AnimationState::Canceled {
                    continue;
                }
                let (done, max) = match a.iteration_state {
                    KeyframesIterationState::Infinite(done) => (done, f64::INFINITY),
                    KeyframesIterationState::Finite(done, max) => (done, max),
                };
                let none = a.duration < NOTHING;
                let duration = if none { 0.0 } else { a.duration };
                let active = if none || max == 0.0 { 0.0 } else { duration * max };
                let paused = match a.state {
                    AnimationState::Paused(progress) => Some((done + progress) * duration),
                    _ => None,
                };
                let zero = if a.state == AnimationState::Finished {
                    now - active - 1.0
                } else {
                    a.started_at - done * duration
                };
                let name: &str = &a.name;
                let nth = names.iter().filter(|n| **n == name).count();
                names.push(name);
                push(
                    Key { node, pseudo, transition: false, name: name.to_string(), nth },
                    Seen {
                        phase: Phase::Before,
                        iteration: 0.0,
                        delay: a.delay,
                        duration,
                        active,
                        zero,
                        paused,
                        started: 0.0,
                        index,
                    },
                );
            }
        }

        let mut before = std::mem::take(&mut self.animation_events.seen);
        let mut events = Vec::new();
        let mut moved = false;
        for (key, seen) in found {
            let mut old = before.remove(&key);
            if let Some(was) = old
                && key.transition
                && (was.started - seen.started).abs() > 1e-9
            {
                ended(&key, &was, now, &mut events);
                old = None;
            }
            moved |= old.is_none_or(|was| {
                was.phase != seen.phase
                    || was.paused != seen.paused
                    || (was.zero - seen.zero).abs() > 1e-9 && seen.phase != Phase::After
                    || was.active != seen.active
            });
            changes(&key, old.as_ref(), &seen, now, &mut events);
            self.animation_events.seen.insert(key, seen);
        }
        // What is gone ended in between or was canceled.
        for (key, was) in before {
            moved = true;
            ended(&key, &was, now, &mut events);
        }
        self.animation_events.moved |= moved;
        if !events.is_empty() {
            self.order(&mut events);
            let queue = &mut self.animation_events.queue;
            queue.extend(events.into_iter().map(|(time, _, record)| (time, record)));
            if queue.len() > MOST_QUEUED {
                queue.drain(..queue.len() - MOST_QUEUED);
            }
        }
    }

    /// By scheduled time, then transitions before animations, the tree, the
    /// pseudo-element and the place in the list.
    fn order(&self, events: &mut [(f64, (bool, u8, usize), AnimationEventRecord)]) {
        if events.len() < 2 {
            return;
        }
        let mut paths: HashMap<NodeId, Vec<usize>> = HashMap::new();
        for (_, _, record) in events.iter() {
            paths.entry(record.target).or_insert_with(|| {
                let mut path = Vec::new();
                let mut at = record.target;
                while let Some(up) = self.get_node(at).and_then(|n| n.parent) {
                    let children = self.get_node(up).map(|n| n.children.as_slice());
                    path.push(children.and_then(|c| c.iter().position(|c| *c == at)).unwrap_or(0));
                    at = up;
                }
                path.reverse();
                path
            });
        }
        // Stable: the events of one animation keep their order.
        events.sort_by(|a, b| {
            let time = ((a.0 * 1e6).round()).total_cmp(&(b.0 * 1e6).round());
            time.then_with(|| (!a.1.0).cmp(&!b.1.0))
                .then_with(|| paths[&a.2.target].cmp(&paths[&b.2.target]))
                .then_with(|| a.1.1.cmp(&b.1.1))
                // Transitions that end together do so by property name, as
                // in Chromium.
                .then_with(|| {
                    let end = AnimationEventKind::TransitionEnd;
                    if a.2.kind == end && b.2.kind == end {
                        a.2.name.cmp(&b.2.name)
                    } else {
                        a.1.2.cmp(&b.1.2)
                    }
                })
        });
    }

    /// The events up to the animation clock, in order.
    pub fn take_animation_events(&mut self) -> Vec<AnimationEventRecord> {
        let now = self.animation_clock();
        self.note_animation_phases(now);
        let queue = std::mem::take(&mut self.animation_events.queue);
        queue.into_iter().map(|(_, record)| record).collect()
    }

    /// Whether there is anything whose events could be heard.
    pub fn has_css_animation_state(&self) -> bool {
        !self.animation_events.seen.is_empty()
            || !self.animation_events.queue.is_empty()
            || !self.animations.sets.read().is_empty()
    }

    /// The milliseconds from `seconds` on the animation clock to the next event
    /// that time alone brings, 0 when some wait. The iterations of what goes
    /// on are not counted: they come with its pictures.
    pub fn next_animation_event(&self, seconds: f64) -> Option<f64> {
        if !self.animation_events.queue.is_empty() {
            return Some(0.0);
        }
        self.animation_events
            .seen
            .values()
            .filter(|s| s.paused.is_none())
            .filter_map(|s| match s.phase {
                Phase::Before => Some(s.zero - seconds),
                Phase::Active if s.active.is_finite() => Some(s.zero + s.active - seconds),
                _ => None,
            })
            .map(|left| (left * 1000.0).max(0.0))
            .min_by(f64::total_cmp)
    }

    /// Whether what `next_animation_event` says may have changed since this was
    /// last asked.
    pub fn take_animation_schedule_moved(&mut self) -> bool {
        std::mem::take(&mut self.animation_events.moved)
    }
}

type Events = Vec<(f64, (bool, u8, usize), AnimationEventRecord)>;

fn event(
    key: &Key,
    seen: &Seen,
    kind: AnimationEventKind,
    scheduled: f64,
    elapsed: f64,
    events: &mut Events,
) {
    let record = AnimationEventRecord {
        target: key.node,
        kind,
        name: key.name.clone(),
        elapsed: rounded(elapsed),
        pseudo: ["", "::before", "::after"][usize::from(key.pseudo)],
    };
    events.push((scheduled, (key.transition, key.pseudo, seen.index), record));
}

fn changes(key: &Key, was: Option<&Seen>, is: &Seen, now: f64, events: &mut Events) {
    use AnimationEventKind::*;
    use Phase::{Active, After, Before};
    let from_start = (-is.delay).min(is.active).max(0.0);
    let at = |time: f64| if is.paused.is_some() { now } else { is.zero + time };
    let (start, end) = if key.transition {
        (TransitionStart, TransitionEnd)
    } else {
        (AnimationStart, AnimationEnd)
    };
    let old = was.map(|w| w.phase);
    if key.transition && old.is_none() {
        let created = if is.paused.is_some() { now } else { is.started - is.delay };
        event(key, is, TransitionRun, created, from_start, events);
    }
    match (old, is.phase) {
        (None | Some(Before), Active) => event(key, is, start, at(from_start), from_start, events),
        (None | Some(Before), After) => {
            event(key, is, start, at(from_start), from_start, events);
            event(key, is, end, at(is.active), is.active, events);
        }
        (Some(Active), Before) => event(key, is, end, now, from_start, events),
        (Some(Active), After) => event(key, is, end, at(is.active), is.active, events),
        (Some(After), Active) => event(key, is, start, now, is.active, events),
        (Some(After), Before) => {
            event(key, is, start, now, is.active, events);
            event(key, is, end, now, from_start, events);
        }
        (Some(Active), Active) if !key.transition => {
            if let Some(was) = was
                && was.iteration != is.iteration
            {
                let time = is.iteration.max(was.iteration.min(is.iteration + 1.0)) * is.duration;
                event(key, is, AnimationIteration, at(time), time, events);
            }
        }
        _ => {}
    }
}

/// Of one that is not there any more.
fn ended(key: &Key, was: &Seen, now: f64, events: &mut Events) {
    if was.phase == Phase::After {
        return;
    }
    let time = was.time(now);
    if was.phase_at(time) == Phase::After {
        let mut is = *was;
        is.phase = Phase::After;
        changes(key, Some(was), &is, now, events);
        return;
    }
    let kind = if key.transition {
        AnimationEventKind::TransitionCancel
    } else {
        AnimationEventKind::AnimationCancel
    };
    let elapsed = time.min(was.active).max(0.0);
    event(key, was, kind, now, elapsed, events);
}
