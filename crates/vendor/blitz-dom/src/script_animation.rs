//! Krate patch: the animations of scripts (`Element.animate`), drawn.
//!
//! The embedder keeps what a script sees of an animation and tells this what
//! decides the picture: the keyframes, the timing, and either the time it
//! holds at or when it started. A resolve works out which of them changed,
//! and gives their elements a block of declarations at the animation level
//! of the cascade, over the animations of style sheets.

use std::collections::{BTreeMap, BTreeSet};

use style::animation::{
    Animation, AnimationSetKey, AnimationState, KeyframesIterationState,
};
use style::invalidation::element::restyle_hints::RestyleHint;
use style::context::{CascadeInputs, StyleContext, ThreadLocalStyleContext};
use style::properties::animated_properties::{AnimationValue, AnimationValueMap};
use style::properties::{
    ComputedValues, PropertyDeclarationBlock, parse_style_attribute,
};
use style::rule_tree::{CascadeLevel, CascadeOrigin, RuleCascadeFlags, StrongRuleNode};
use style::servo_arc::Arc;
use style::shared_lock::{Locked, StylesheetGuards};
use style::style_resolver::{PseudoElementResolution, StyleResolverForElement};
use style::stylist::RuleInclusion;
use style::values::animated::{Animate, Procedure};
use style::context::{QuirksMode, SharedStyleContext};
use style::stylesheets::{CssRuleType, layer_rule::LayerOrder};
use style::thread_state::ThreadState;
use style::traversal_flags::TraversalFlags;

use crate::stylo::RegisteredPaintersImpl;
use crate::{BaseDocument, NodeId};

/// An easing function of CSS.
#[derive(Clone, Debug, PartialEq)]
pub enum Easing {
    Linear,
    /// `linear()`: inputs and outputs.
    Points(Vec<(f64, f64)>),
    Bezier(f64, f64, f64, f64),
    /// The number of steps, and whether it jumps at the start and at the end.
    Steps(u32, bool, bool),
}

impl Easing {
    /// Reads a CSS `<easing-function>`.
    pub fn parse(text: &str) -> Option<Easing> {
        let text = text.trim().to_ascii_lowercase();
        let bezier = |a, b, c, d| Some(Easing::Bezier(a, b, c, d));
        match text.as_str() {
            "linear" => return Some(Easing::Linear),
            "ease" => return bezier(0.25, 0.1, 0.25, 1.0),
            "ease-in" => return bezier(0.42, 0.0, 1.0, 1.0),
            "ease-out" => return bezier(0.0, 0.0, 0.58, 1.0),
            "ease-in-out" => return bezier(0.42, 0.0, 0.58, 1.0),
            "step-start" => return Some(Easing::Steps(1, true, false)),
            "step-end" => return Some(Easing::Steps(1, false, true)),
            _ => {}
        }
        let (name, rest) = text.split_once('(')?;
        let args: Vec<&str> = rest.strip_suffix(')')?.split(',').map(str::trim).collect();
        let number = |s: &str| s.parse::<f64>().ok().filter(|n| n.is_finite());
        match name {
            "cubic-bezier" => {
                let n: Vec<f64> = args.iter().filter_map(|a| number(a)).collect();
                let x = |v: f64| (0.0..=1.0).contains(&v);
                (args.len() == 4 && n.len() == 4 && x(n[0]) && x(n[2]))
                    .then(|| Easing::Bezier(n[0], n[1], n[2], n[3]))
            }
            "steps" => {
                let count: u32 = args.first()?.parse().ok().filter(|c| *c > 0)?;
                let (start, end) = match args.get(1).copied().unwrap_or("end") {
                    "start" | "jump-start" => (true, false),
                    "end" | "jump-end" => (false, true),
                    "jump-both" => (true, true),
                    "jump-none" if count > 1 => (false, false),
                    _ => return None,
                };
                (args.len() <= 2).then_some(Easing::Steps(count, start, end))
            }
            "linear" => linear_points(&args),
            _ => None,
        }
    }

    /// The output for an input; `before` is the before flag of the steps.
    pub fn at(&self, x: f64, before: bool) -> f64 {
        match self {
            Easing::Linear => x,
            Easing::Points(points) => {
                let after = points.iter().position(|p| p.0 > x);
                let i = after.unwrap_or(points.len() - 1).max(1);
                let (a, b) = (points[i - 1], points[i]);
                if b.0 == a.0 {
                    return b.1;
                }
                a.1 + (x - a.0) / (b.0 - a.0) * (b.1 - a.1)
            }
            Easing::Bezier(x1, y1, x2, y2) => {
                // Outside of the unit interval the curve goes on along its ends.
                if x < 0.0 {
                    let slope = if *x1 > 0.0 {
                        y1 / x1
                    } else if *y1 == 0.0 && *x2 > 0.0 {
                        y2 / x2
                    } else {
                        0.0
                    };
                    return slope * x;
                }
                if x > 1.0 {
                    let slope = if *x2 < 1.0 {
                        (y2 - 1.0) / (x2 - 1.0)
                    } else if *y2 == 1.0 && *x1 < 1.0 {
                        (y1 - 1.0) / (x1 - 1.0)
                    } else {
                        0.0
                    };
                    return 1.0 + slope * (x - 1.0);
                }
                style::bezier::Bezier::calculate_bezier_output(
                    x,
                    1e-7,
                    *x1 as f32,
                    *y1 as f32,
                    *x2 as f32,
                    *y2 as f32,
                )
            }
            Easing::Steps(count, start, end) => {
                let steps = f64::from(*count);
                let scaled = x * steps;
                let mut step = scaled.floor();
                if *start {
                    step += 1.0;
                }
                if before && scaled.rem_euclid(1.0) == 0.0 {
                    step -= 1.0;
                }
                let jumps = steps + f64::from(u8::from(*start)) + f64::from(u8::from(*end)) - 1.0;
                if x >= 0.0 && step < 0.0 {
                    step = 0.0;
                }
                if x <= 1.0 && step > jumps {
                    step = jumps;
                }
                step / jumps
            }
        }
    }
}

fn linear_points(args: &[&str]) -> Option<Easing> {
    let mut points: Vec<(Option<f64>, f64)> = Vec::new();
    for arg in args {
        let mut output = None;
        let mut inputs = Vec::new();
        for word in arg.split_whitespace() {
            match word.strip_suffix('%') {
                Some(p) => inputs.push(p.parse::<f64>().ok()? / 100.0),
                None if output.is_none() => output = Some(word.parse::<f64>().ok()?),
                None => return None,
            }
        }
        let output = output?;
        if inputs.len() > 2 {
            return None;
        }
        if inputs.is_empty() {
            points.push((None, output));
        }
        points.extend(inputs.into_iter().map(|i| (Some(i), output)));
    }
    if points.len() < 2 {
        return None;
    }
    // Inputs that are left out are spread; none goes back.
    let last = points.len() - 1;
    points[0].0.get_or_insert(0.0);
    points[last].0.get_or_insert(1.0);
    let mut largest = f64::MIN;
    for point in &mut points {
        if let Some(input) = &mut point.0 {
            *input = input.max(largest);
            largest = *input;
        }
    }
    let mut from = 0;
    for i in 1..=last {
        if let Some(to) = points[i].0 {
            let a = points[from].0.unwrap_or(0.0);
            for j in from + 1..i {
                points[j].0 = Some(a + (to - a) * (j - from) as f64 / (i - from) as f64);
            }
            from = i;
        }
    }
    Some(Easing::Points(
        points.into_iter().map(|p| (p.0.unwrap_or(0.0), p.1)).collect(),
    ))
}

/// The timing of an effect, in milliseconds.
#[derive(Clone, Debug)]
pub struct Timing {
    pub delay: f64,
    pub end_delay: f64,
    pub duration: f64,
    pub iterations: f64,
    pub iteration_start: f64,
    /// `normal`, `reverse`, `alternate`, `alternate-reverse`.
    pub direction: u8,
    /// Whether it fills before and after.
    pub backwards: bool,
    pub forwards: bool,
    pub easing: Easing,
}

/// Where an effect is at a time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// The progress through the iteration, after its easing.
    pub progress: f64,
    pub iteration: f64,
}

impl Timing {
    fn active_duration(&self) -> f64 {
        if self.duration == 0.0 || self.iterations == 0.0 {
            0.0
        } else {
            self.duration * self.iterations
        }
    }

    pub fn end_time(&self) -> f64 {
        (self.delay + self.active_duration() + self.end_delay).max(0.0)
    }

    /// The progress at a local time, `None` when the effect is not in effect.
    pub fn sample(&self, local: f64, rate: f64) -> Option<Sample> {
        let active = self.active_duration();
        let end = self.end_time();
        let from = self.delay.min(end).max(0.0);
        let to = (self.delay + active).min(end).max(0.0);
        let before = local < from || (rate < 0.0 && local == from);
        let after = !before && (local > to || (rate >= 0.0 && local == to));
        let time = if before {
            self.backwards.then(|| (local - self.delay).max(0.0))?
        } else if after {
            self.forwards.then(|| (local - self.delay).min(active).max(0.0))?
        } else {
            local - self.delay
        };
        let mut overall = if self.duration == 0.0 {
            if before { 0.0 } else { self.iterations }
        } else {
            time / self.duration
        };
        overall += self.iteration_start;
        let mut simple = if overall.is_infinite() {
            self.iteration_start % 1.0
        } else {
            overall % 1.0
        };
        if simple == 0.0 && !before && time == active && self.iterations != 0.0 {
            simple = 1.0;
        }
        let iteration = if after && self.iterations.is_infinite() {
            f64::INFINITY
        } else if simple == 1.0 {
            overall.floor() - 1.0
        } else {
            overall.floor()
        };
        let forwards = match self.direction {
            0 => true,
            1 => false,
            d => {
                let n = iteration + if d == 3 { 1.0 } else { 0.0 };
                n.is_infinite() || n % 2.0 == 0.0
            }
        };
        let directed = if forwards { simple } else { 1.0 - simple };
        let before_flag = (before && forwards) || (after && !forwards);
        Some(Sample {
            progress: self.easing.at(directed, before_flag),
            iteration,
        })
    }
}

/// How a keyframe value meets what is under it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Composite {
    #[default]
    Replace,
    Add,
    Accumulate,
}

/// One keyframe of a script.
pub struct Keyframe {
    pub offset: f64,
    pub easing: Easing,
    pub composite: Composite,
    /// The declarations, as property and value.
    pub values: Vec<(String, String)>,
}

type Block = Arc<Locked<PropertyDeclarationBlock>>;

/// The values of the keyframes against the style of an element.
struct Resolved {
    /// The rules without animations and the style of the parent it was made
    /// with.
    rules: StrongRuleNode,
    parent: Option<Arc<ComputedValues>>,
    /// The values of the element without the animation.
    base: AnimationValueMap,
    frames: Vec<AnimationValueMap>,
}

struct Effect {
    node: NodeId,
    timing: Timing,
    frames: Vec<(f64, Easing, Composite, Option<Block>)>,
    /// The time it stands at, or else when it started on the timeline.
    hold: Option<f64>,
    start: Option<f64>,
    rate: f64,
    resolved: Option<Resolved>,
    applied: Option<Sample>,
}

impl Effect {
    fn local_time(&self, now: f64) -> Option<f64> {
        self.hold
            .or_else(|| Some((now - self.start?) * self.rate))
    }

    fn sample(&self, now: f64) -> Option<Sample> {
        self.timing.sample(self.local_time(now)?, self.rate)
    }

    fn running(&self, now: f64) -> bool {
        if self.hold.is_some() || self.start.is_none() {
            return false;
        }
        let at = self.local_time(now).unwrap_or(0.0);
        (self.rate > 0.0 && at < self.timing.end_time()) || (self.rate < 0.0 && at > 0.0)
    }
}

/// The animations of scripts of a document.
#[derive(Default)]
pub struct ScriptAnimations {
    /// By composite order.
    effects: BTreeMap<u64, Effect>,
    /// Elements whose block has to be made again.
    stale: BTreeSet<NodeId>,
    /// What the animations of sheets gave the animated elements, which those
    /// of scripts go over.
    sheets: BTreeMap<NodeId, AnimationValueMap>,
    /// The clock of the animations, in seconds, and the time of the timeline
    /// of scripts when it was zero, in milliseconds.
    clock: f64,
    origin: f64,
}

impl ScriptAnimations {
    fn timeline_at(&self, seconds: f64) -> f64 {
        self.origin + seconds * 1000.0
    }
}

/// Where an effect of a script stands.
#[derive(Clone, Copy, Debug)]
pub struct EffectState {
    pub hold: Option<f64>,
    pub start: Option<f64>,
    pub rate: f64,
}

impl BaseDocument {
    /// The clock the animations are resolved at next.
    pub fn set_animation_clock(&mut self, seconds: f64) {
        self.script_animations.clock = seconds;
    }

    /// What the timeline of scripts said when the animation clock was zero.
    pub fn set_timeline_origin(&mut self, milliseconds: f64) {
        self.script_animations.origin = milliseconds;
    }

    pub(crate) fn animation_clock(&self) -> f64 {
        self.script_animations.clock
    }

    /// `document.timeline.currentTime`.
    pub fn timeline_time(&self) -> f64 {
        let all = &self.script_animations;
        all.timeline_at(all.clock)
    }

    /// Gives an element an effect, or replaces the one with this number.
    /// Effects with higher numbers go over those with lower ones.
    pub fn set_script_effect(
        &mut self,
        id: u64,
        node: NodeId,
        timing: Timing,
        frames: Vec<Keyframe>,
        state: EffectState,
    ) {
        let url = self.url.url_extra_data();
        let frames = frames
            .into_iter()
            .map(|frame| {
                let text: String = frame
                    .values
                    .iter()
                    .filter(|(_, value)| !value.contains(';'))
                    .map(|(name, value)| format!("{name}: {value};"))
                    .collect();
                let block = parse_style_attribute(
                    &text,
                    &url,
                    None,
                    QuirksMode::NoQuirks,
                    CssRuleType::Style,
                );
                let block = (!block.is_empty()).then(|| Arc::new(self.guard.wrap(block)));
                (frame.offset, frame.easing, frame.composite, block)
            })
            .collect();
        let effect = Effect {
            node,
            timing,
            frames,
            hold: state.hold,
            start: state.start,
            rate: state.rate,
            resolved: None,
            applied: None,
        };
        if let Some(old) = self.script_animations.effects.insert(id, effect) {
            self.script_animations.stale.insert(old.node);
        }
        self.script_animations.stale.insert(node);
    }

    /// Moves an effect in time.
    pub fn set_script_effect_state(&mut self, id: u64, state: EffectState) {
        if let Some(effect) = self.script_animations.effects.get_mut(&id) {
            effect.hold = state.hold;
            effect.start = state.start;
            effect.rate = state.rate;
        }
    }

    pub fn remove_script_effect(&mut self, id: u64) {
        if let Some(effect) = self.script_animations.effects.remove(&id) {
            self.script_animations.stale.insert(effect.node);
        }
    }

    pub(crate) fn has_running_script_animations(&self) -> bool {
        let all = &self.script_animations;
        let now = all.timeline_at(all.clock);
        all.effects.values().any(|effect| {
            effect.running(now)
                && self
                    .get_node(effect.node)
                    .is_some_and(|n| n.flags.is_in_document())
        })
    }

    /// Whether a resolve at this time would show the animations otherwise.
    pub(crate) fn script_animations_pending(&self, seconds: f64) -> bool {
        let all = &self.script_animations;
        if !all.stale.is_empty() {
            return true;
        }
        let seconds = if seconds.is_nan() { all.clock } else { seconds };
        let now = all.timeline_at(seconds);
        all.effects
            .values()
            .any(|effect| effect.resolved.is_some() && effect.sample(now) != effect.applied)
    }

    /// Brings the blocks of the animated elements to `seconds`. Whether an
    /// element needs to be styled again.
    pub(crate) fn update_script_animations(&mut self, seconds: f64) -> bool {
        if self.script_animations.effects.is_empty() && self.script_animations.stale.is_empty() {
            return false;
        }
        let mut all = std::mem::take(&mut self.script_animations);
        all.clock = seconds;
        let now = all.timeline_at(seconds);
        all.effects.retain(|_, e| self.nodes.get(e.node).is_some());

        // Keyframes are resolved again when what they stand on changed.
        style::thread_state::enter(ThreadState::LAYOUT);
        for effect in all.effects.values_mut() {
            if self.resolve_keyframes(effect) {
                all.stale.insert(effect.node);
            }
            if effect.resolved.is_some() && effect.sample(now) != effect.applied {
                all.stale.insert(effect.node);
            }
        }
        style::thread_state::exit(ThreadState::LAYOUT);

        let nodes: BTreeSet<NodeId> = all.effects.values().map(|e| e.node).collect();
        all.sheets.retain(|node, _| nodes.contains(node));
        for node in nodes {
            let found = self.sheet_values(node, seconds);
            if all.sheets.get(&node) != found.as_ref() {
                match found {
                    Some(found) => all.sheets.insert(node, found),
                    None => all.sheets.remove(&node),
                };
                all.stale.insert(node);
            }
        }

        let mut changed = false;
        for node_id in std::mem::take(&mut all.stale) {
            let mut values = AnimationValueMap::default();
            for effect in all.effects.values_mut().filter(|e| e.node == node_id) {
                if effect.resolved.is_none() {
                    continue;
                }
                effect.applied = effect.sample(now);
                let under = all.sheets.get(&node_id);
                apply_at(effect, effect.applied, under, &mut values);
            }
            let block = (!values.is_empty()).then(|| {
                let block = PropertyDeclarationBlock::from_animation_value_map(&values);
                Arc::new(self.guard.wrap(block))
            });
            let Some(node) = self.nodes.get_mut(node_id) else {
                continue;
            };
            let Some(element) = node.element_data_mut() else {
                continue;
            };
            if element.script_animation.is_none() && block.is_none() {
                continue;
            }
            element.script_animation = block;
            if let Some(element) = node.element_data() {
                element
                    .may_have_animations
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            node.set_restyle_hint(RestyleHint::RESTYLE_CSS_ANIMATIONS);
            changed = true;
        }
        self.script_animations = all;
        changed
    }

    /// What the CSS animations of an element give it at a time.
    fn sheet_values(&self, node: NodeId, seconds: f64) -> Option<AnimationValueMap> {
        let sets = self.animations.sets.read();
        if sets.is_empty() {
            return None;
        }
        let opaque = style::dom::TNode::opaque(&crate::stylo::BlitzNode(self.get_node(node)?));
        sets.get(&AnimationSetKey::new_for_non_pseudo(opaque))?
            .get_value_map_for_active_animations(seconds)
    }

    /// Resolves the keyframes of an effect against the style its element has.
    /// Whether it changed.
    fn resolve_keyframes(&self, effect: &mut Effect) -> bool {
        let Some(node) = self.get_node(effect.node) else {
            return false;
        };
        if !node.flags.is_in_document() || !node.is_element() {
            return false;
        }
        let parent = node.flat_parent_id().and_then(|id| {
            let data = self.get_node(id)?.try_stylo_element_data()?.get()?;
            data.styles.get_primary().cloned()
        });
        let Some(primary) = node
            .try_stylo_element_data()
            .and_then(|d| d.get())
            .and_then(|d| d.styles.get_primary().cloned())
        else {
            return false;
        };
        let tree = self.stylist.rule_tree();
        let Some(rules) = primary.rules.as_ref().map(|r| tree.remove_animation_rules(r)) else {
            return false;
        };
        if let Some(old) = &effect.resolved
            && old.rules == rules
            && match (&old.parent, &parent) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            }
        {
            return false;
        }

        let guard = self.guard.read();
        let guards = StylesheetGuards {
            author: &guard,
            ua_or_user: &guard,
        };
        let shared = SharedStyleContext {
            traversal_flags: TraversalFlags::empty(),
            stylist: &self.stylist,
            options: style::global_style_data::GLOBAL_STYLE_DATA.options.clone(),
            guards,
            visited_styles_enabled: false,
            animations: self.animations.clone(),
            current_time_for_animations: 0.0,
            snapshot_map: &self.snapshots,
            registered_speculative_painters: &RegisteredPaintersImpl,
        };
        let mut thread_local = ThreadLocalStyleContext::new();
        let mut context = StyleContext {
            shared: &shared,
            thread_local: &mut thread_local,
        };
        let element = crate::stylo::BlitzNode(node);
        context.thread_local.current_dom_depth = style::dom::TNode::depth(&element);
        let mut resolver = StyleResolverForElement::new(
            element,
            &mut context,
            RuleInclusion::All,
            PseudoElementResolution::IfApplicable,
        );
        let visited = primary.visited_rules().cloned();
        let flags = primary.flags.for_cascade_inputs();
        let mut style_of = |rules: StrongRuleNode| {
            resolver
                .cascade_style_and_visited_with_default_parents(CascadeInputs {
                    rules: Some(rules),
                    visited_rules: visited.clone(),
                    flags,
                    included_cascade_flags: RuleCascadeFlags::empty(),
                })
                .0
        };
        let base_style = style_of(rules.clone());
        let mut base = AnimationValueMap::default();
        let mut frames = Vec::with_capacity(effect.frames.len());
        for (_, _, _, block) in &effect.frames {
            let mut values = AnimationValueMap::default();
            if let Some(block) = block {
                let mut important = false;
                let with = tree.update_rule_at_level(
                    CascadeLevel::new(CascadeOrigin::Animations),
                    LayerOrder::root(),
                    Some(block.borrow_arc()),
                    &rules,
                    &shared.guards,
                    &mut important,
                );
                let style = style_of(with.unwrap_or_else(|| rules.clone()));
                for declaration in block.read_with(&guard).declarations() {
                    let id = declaration.id().to_physical(style.writing_mode);
                    let Some(value) = AnimationValue::from_computed_values(id, &style) else {
                        continue;
                    };
                    if let Some(under) = AnimationValue::from_computed_values(id, &base_style) {
                        base.insert(id.to_owned(), under);
                    }
                    values.insert(id.to_owned(), value);
                }
            }
            frames.push(values);
        }
        effect.resolved = Some(Resolved {
            rules,
            parent,
            base,
            frames,
        });
        true
    }

    /// The values an element's effects up to this one give now, as CSS text:
    /// what `commitStyles` writes.
    pub fn script_effect_values(&mut self, id: u64) -> Vec<(String, String)> {
        let all = &self.script_animations;
        let Some(last) = all.effects.get(&id) else {
            return Vec::new();
        };
        let node = last.node;
        let now = all.timeline_at(all.clock);
        let Some(resolved) = &last.resolved else {
            return Vec::new();
        };
        let mut values = AnimationValueMap::default();
        for (_, effect) in all.effects.range(..=id).filter(|e| e.1.node == node) {
            if effect.resolved.is_some() {
                let under = all.sheets.get(&node);
                apply_at(effect, effect.sample(now), under, &mut values);
            }
        }
        // Of this effect's properties; one that is not in effect leaves what is
        // under it.
        let mut out = Vec::new();
        for (property, under) in &resolved.base {
            let value = values.get(property).unwrap_or(under);
            let mut one = AnimationValueMap::default();
            one.insert(property.clone(), value.clone());
            let block = PropertyDeclarationBlock::from_animation_value_map(&one);
            for declaration in block.declarations() {
                let mut css = String::new();
                if declaration.to_css(&mut css).is_ok() {
                    let name = declaration.id().name().into_owned();
                    out.push((name, css));
                }
            }
        }
        out.sort();
        out
    }
}

/// A CSS animation or transition of an element, for `getAnimations`.
pub struct CssAnimation {
    pub node: NodeId,
    pub transition: bool,
    /// The name of the animation, or of the property in transition.
    pub name: String,
    /// In milliseconds.
    pub duration: f64,
    pub delay: f64,
    pub iterations: f64,
    pub current_time: f64,
    pub paused: bool,
}

/// What a script does to a CSS animation or transition. A transition can only
/// be ended.
#[derive(Clone, Copy, Debug)]
pub enum CssAction {
    Finish,
    Cancel,
    Pause,
    Play,
    /// To a current time in milliseconds.
    Seek(f64),
}

impl BaseDocument {
    /// The CSS animations and transitions of an element, or of all.
    pub fn css_animations(&self, of: Option<NodeId>) -> Vec<CssAnimation> {
        let now = self.script_animations.clock;
        let mut out = Vec::new();
        let sets = self.animations.sets.read();
        for (key, set) in sets.iter() {
            let node = NodeId::from_u64(key.node.id() as u64);
            if key.pseudo_element.is_some() || of.is_some_and(|of| of != node) {
                continue;
            }
            if self.get_node(node).is_none_or(|n| !n.flags.is_in_document()) {
                continue;
            }
            let over = |state: &AnimationState| {
                matches!(state, AnimationState::Canceled | AnimationState::Finished)
            };
            for t in set.transitions.iter().filter(|t| !over(&t.state)) {
                let property = &t.property_animation;
                out.push(CssAnimation {
                    node,
                    transition: true,
                    name: property.property_id().name().into_owned(),
                    duration: property.duration * 1000.0,
                    delay: t.delay * 1000.0,
                    iterations: 1.0,
                    current_time: (now - t.start_time + t.delay).max(0.0) * 1000.0,
                    paused: false,
                });
            }
            for a in set.animations.iter().filter(|a| !over(&a.state)) {
                let (done, max) = match a.iteration_state {
                    KeyframesIterationState::Infinite(done) => (done, f64::INFINITY),
                    KeyframesIterationState::Finite(done, max) => (done, max),
                };
                let (current, paused) = match a.state {
                    AnimationState::Paused(progress) => ((done + progress) * a.duration, true),
                    _ => (now - a.started_at + done * a.duration, false),
                };
                out.push(CssAnimation {
                    node,
                    transition: false,
                    name: a.name.to_string(),
                    duration: a.duration * 1000.0,
                    delay: a.delay * 1000.0,
                    iterations: max,
                    current_time: (current + a.delay).max(0.0) * 1000.0,
                    paused,
                });
            }
        }
        out
    }

    /// Ends, holds or moves a CSS animation or transition.
    pub fn change_css_animation(
        &mut self,
        node: NodeId,
        transition: bool,
        name: &str,
        action: CssAction,
    ) {
        let now = self.script_animations.clock;
        {
            let mut sets = self.animations.sets.write();
            for (key, set) in sets.iter_mut() {
                if key.pseudo_element.is_some() || NodeId::from_u64(key.node.id() as u64) != node {
                    continue;
                }
                if transition {
                    for t in &mut set.transitions {
                        if t.property_animation.property_id().name() != name {
                            continue;
                        }
                        match action {
                            CssAction::Cancel => t.state = AnimationState::Canceled,
                            CssAction::Finish => {
                                t.start_time = now - t.property_animation.duration - 1.0;
                            }
                            CssAction::Seek(at) => t.start_time = now + t.delay - at / 1000.0,
                            CssAction::Pause | CssAction::Play => {}
                        }
                    }
                } else {
                    for a in set.animations.iter_mut().filter(|a| &*a.name == name) {
                        change_animation(a, now, action);
                    }
                }
            }
        }
        if let Some(node) = self.nodes.get_mut(node) {
            node.set_restyle_hint(RestyleHint::RESTYLE_SELF);
        }
        self.has_active_animations = true;
    }
}

fn change_animation(a: &mut Animation, now: f64, action: CssAction) {
    let done = match a.iteration_state {
        KeyframesIterationState::Infinite(done) | KeyframesIterationState::Finite(done, _) => done,
    };
    match action {
        CssAction::Cancel => a.state = AnimationState::Canceled,
        CssAction::Finish => {
            if let KeyframesIterationState::Finite(_, max) = a.iteration_state {
                a.iteration_state = KeyframesIterationState::Finite(max, max);
                a.started_at = now - a.duration - 1.0;
                a.state = AnimationState::Running;
            }
        }
        CssAction::Pause => {
            if !matches!(a.state, AnimationState::Paused(_)) && a.duration > 0.0 {
                let progress = (now - a.started_at) / a.duration;
                a.state = AnimationState::Paused(progress.clamp(0.0, 1.0));
            }
        }
        CssAction::Play => {
            if let AnimationState::Paused(progress) = a.state {
                a.started_at = now - progress * a.duration;
                a.state = AnimationState::Running;
            }
        }
        CssAction::Seek(at) => {
            let into = at / 1000.0 - a.delay - done * a.duration;
            match a.state {
                AnimationState::Paused(_) if a.duration > 0.0 => {
                    a.state = AnimationState::Paused((into / a.duration).clamp(0.0, 1.0));
                }
                _ => a.started_at = now - into,
            }
        }
    }
}

/// Puts what an effect gives at a sample over `values`.
fn apply_at(
    effect: &Effect,
    sample: Option<Sample>,
    sheets: Option<&AnimationValueMap>,
    values: &mut AnimationValueMap,
) {
    let (Some(sample), Some(resolved)) = (sample, &effect.resolved) else {
        return;
    };
    let p = sample.progress;
    for (property, base) in &resolved.base {
        // The keyframes of this property; an end that none names is what is
        // under the effect.
        let mut frames: Vec<(f64, &Easing, Composite, Option<&AnimationValue>)> = effect
            .frames
            .iter()
            .zip(&resolved.frames)
            .filter_map(|((offset, easing, composite, _), values)| {
                Some((*offset, easing, *composite, Some(values.get(property)?)))
            })
            .collect();
        if frames.first().is_none_or(|f| f.0 > 0.0) {
            frames.insert(0, (0.0, &Easing::Linear, Composite::Replace, None));
        }
        if frames.last().is_none_or(|f| f.0 < 1.0) {
            frames.push((1.0, &Easing::Linear, Composite::Replace, None));
        }
        let from = if p < 0.0 {
            0
        } else if p >= 1.0 {
            frames.len() - 2
        } else {
            frames.iter().rposition(|f| f.0 <= p).unwrap_or(0)
        };
        let (a, b) = (&frames[from], &frames[from + 1]);
        let under = values
            .get(property)
            .or_else(|| sheets?.get(property))
            .unwrap_or(base);
        let composited = |frame: &(f64, &Easing, Composite, Option<&AnimationValue>)| {
            let Some(value) = frame.3 else {
                return under.clone();
            };
            let procedure = match frame.2 {
                Composite::Replace => return value.clone(),
                Composite::Add => Procedure::Add,
                Composite::Accumulate => Procedure::Accumulate { count: 1 },
            };
            under
                .animate(value, procedure)
                .unwrap_or_else(|()| value.clone())
        };
        let (start, end) = (composited(a), composited(b));
        let local = if b.0 > a.0 {
            (p - a.0) / (b.0 - a.0)
        } else {
            1.0
        };
        let local = a.1.at(local, false);
        let value = start
            .animate(&end, Procedure::Interpolate { progress: local })
            .unwrap_or_else(|()| if local < 0.5 { start.clone() } else { end.clone() });
        values.insert(property.clone(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing() {
        let ease = Easing::parse("ease").unwrap();
        assert!((ease.at(0.5, false) - 0.8024).abs() < 1e-3);
        assert_eq!(Easing::parse("steps(4, end)").unwrap().at(0.5, false), 0.5);
        let points = Easing::parse("linear(0, 0.5 25% 75%, 1)").unwrap();
        assert_eq!(points.at(0.5, false), 0.5);
        assert_eq!(Easing::parse("cubic-bezier(2, 0, 0, 0)"), None);
    }
}
