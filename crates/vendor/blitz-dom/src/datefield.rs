//! Krate patch: date and time fields, edited segment by segment as in Chromium.
//!
//! What a field shows is a shadow tree of its own, closed to scripts: a span
//! for each segment and for what stands between them. The value is "" until
//! every segment is filled. The `value` attribute is the default: what the user
//! or a script makes of the field is kept beside it.

mod locale;

use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) use locale::Locale;

use crate::{local_name, ns, BaseDocument, NodeId, QualName};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Month,
    /// The month of a month field, shown by its name.
    MonthName,
    Day,
    Year,
    Week,
    Hour,
    Minute,
    Second,
    Milli,
    Meridiem,
}

impl Part {
    fn range(self) -> (u32, u32) {
        match self {
            Part::Month | Part::MonthName | Part::Hour => (1, 12),
            Part::Day => (1, 31),
            Part::Year => (1, 275_760),
            Part::Week => (1, 53),
            Part::Minute | Part::Second => (0, 59),
            Part::Milli => (0, 999),
            Part::Meridiem => (0, 1),
        }
    }

    /// The name assistive technology hears.
    fn label(self) -> &'static str {
        match self {
            Part::Month | Part::MonthName => "Month",
            Part::Day => "Day",
            Part::Year => "Year",
            Part::Week => "Week",
            Part::Hour => "Hours",
            Part::Minute => "Minutes",
            Part::Second => "Seconds",
            Part::Milli => "Milliseconds",
            Part::Meridiem => "AM/PM",
        }
    }

    fn width(self) -> u32 {
        match self {
            Part::Year => 6,
            Part::Milli => 3,
            _ => 2,
        }
    }

    // Reserve room for the full value even when the placeholder or
    // the year currently shown takes fewer digits.
    fn style(self, year_digits: u32, highlighted: bool) -> String {
        let digits = match self {
            Part::Year => year_digits,
            Part::MonthName => 9,
            _ => self.width(),
        };
        let mut style = format!("padding:1px;flex:none;min-width:{digits}ch");
        if highlighted {
            style.push_str(";background:Highlight;color:HighlightText");
        }
        style
    }
}

fn picker_style(kind: &str, highlighted: bool) -> String {
    let size = if kind == "time" {
        "width:1.05em;height:1.05em;padding:3px"
    } else {
        "width:1em;height:1em;padding:2px"
    };
    let ring = if highlighted { ";outline:2px solid Highlight" } else { "" };
    format!("display:inline-block;box-sizing:content-box;{size};margin-inline-start:auto;flex:none{ring}")
}

/// What `min`, `max` and `step` say about the segments.
#[derive(Default)]
struct Limits {
    min: Vec<(Part, u32)>,
    max: Vec<(Part, u32)>,
    /// The step of a time in milliseconds.
    step: u64,
}

fn find(list: &[(Part, u32)], part: Part) -> Option<u32> {
    list.iter().find(|f| f.0 == part).map(|f| f.1)
}

impl Limits {
    fn year_digits(&self) -> u32 {
        let (_, max) = self.range(Part::Year);
        (max.ilog10() + 1).max(4)
    }

    /// The ends the arrows turn around at.
    fn range(&self, part: Part) -> (u32, u32) {
        let (mut low, mut high) = part.range();
        let (min, max) = (&self.min, &self.max);
        let year = find(min, Part::Year).filter(|y| find(max, Part::Year) == Some(*y));
        let applies = match part {
            Part::Year => true,
            Part::Month => year.is_some(),
            Part::MonthName | Part::Week => year.is_some(),
            Part::Day => year.is_some() && find(min, Part::Month) == find(max, Part::Month),
            _ => false,
        };
        if applies {
            low = find(min, part).unwrap_or(low);
            high = find(max, part).unwrap_or(high);
        }
        if low > high { part.range() } else { (low, high) }
    }

    /// How far one press of an arrow goes, and whether the step leaves the
    /// segment nothing to change.
    fn step(&self, part: Part) -> (u32, bool) {
        let unit: u64 = match part {
            Part::Hour => 3_600_000,
            Part::Minute => 60_000,
            Part::Second => 1000,
            Part::Milli => 1,
            _ => return (1, false),
        };
        let whole = match part {
            Part::Hour => 12 * unit,
            Part::Milli => 1000,
            _ => 60 * unit,
        };
        if self.step >= whole && self.step % whole == 0 && part != Part::Hour {
            return (1, true);
        }
        let by = self.step / unit;
        let even = self.step % unit == 0 && by > 1 && whole % self.step == 0;
        (if even { by as u32 } else { 1 }, false)
    }
}

pub(crate) struct DateField {
    kind: String,
    /// The value the segments were read from or written to.
    value: String,
    parts: Vec<Part>,
    values: Vec<Option<u32>>,
    spans: Vec<NodeId>,
    icon: NodeId,
    at: usize,
    /// Digits typed into the segment since it was entered.
    typed: u32,
    buffer: u32,
    /// Letters typed into a month shown by name.
    letters: String,
    locale: &'static Locale,
    /// Seconds and milliseconds have segments.
    precision: (bool, bool),
    year_digits: u32,
    highlighted: Option<usize>,
}

fn leap(year: u32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn month_days(year: u32, month: u32) -> u32 {
    match month {
        2 => 28 + u32::from(leap(year)),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn weeks(year: u32) -> u32 {
    // The weekday of January 1, Monday being 0.
    let y = year.wrapping_sub(1);
    let first = (y + y / 4 - y / 100 + y / 400) % 7;
    52 + u32::from(first == 3 || (leap(year) && first == 2))
}

fn this_year() -> u32 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    1970 + (now.map_or(0, |d| d.as_secs()) / 31_556_952) as u32
}

/// Whether a time has segments for seconds and milliseconds.
fn precision(value: &[(Part, u32)], step: u64) -> (bool, bool) {
    let milli = find(value, Part::Milli).is_some() || step % 1000 != 0;
    let seconds = find(value, Part::Second).is_some() || step % 60_000 != 0;
    (seconds || milli, milli)
}

/// The segments of a field and the text before each, then the text after.
fn layout(
    kind: &str,
    locale: &Locale,
    (seconds, milli): (bool, bool),
) -> (Vec<Part>, Vec<&'static str>, &'static str) {
    let date = || {
        let parts = locale.order.to_vec();
        let before = vec!["", locale.separator, locale.separator];
        (parts, before, locale.date_end)
    };
    let time = |lead: &'static str| {
        let mut parts = vec![Part::Hour, Part::Minute];
        let mut before = vec![lead, locale.clock];
        if seconds {
            parts.push(Part::Second);
            before.push(locale.clock);
        }
        if milli {
            parts.push(Part::Milli);
            before.push(".");
        }
        if locale.meridiem_first {
            before[0] = " ";
            parts.insert(0, Part::Meridiem);
            before.insert(0, lead);
        } else if locale.meridiem.is_some() {
            parts.push(Part::Meridiem);
            before.push(" ");
        }
        (parts, before)
    };
    match kind {
        "month" => {
            let month = if locale.months.is_some() { Part::MonthName } else { Part::Month };
            let [lead, gap, end] = locale.month;
            let parts = if locale.order[0] == Part::Year {
                vec![Part::Year, month]
            } else {
                vec![month, Part::Year]
            };
            (parts, vec![lead, gap], end)
        }
        "week" => {
            let [lead, gap, end] = locale.week;
            let parts = if locale.week_year_first {
                vec![Part::Year, Part::Week]
            } else {
                vec![Part::Week, Part::Year]
            };
            (parts, vec![lead, gap], end)
        }
        "time" => {
            let (parts, before) = time("");
            (parts, before, "")
        }
        "datetime-local" => {
            let (mut parts, mut before, _) = date();
            let (more, gaps) = time(locale.datetime);
            parts.extend(more);
            before.extend(gaps);
            (parts, before, "")
        }
        _ => date(),
    }
}

/// The segments of a value, by what they are.
fn parse(kind: &str, value: &str) -> Vec<(Part, u32)> {
    let number = |t: &str| t.parse::<u32>().ok().filter(|_| t.bytes().all(|b| b.is_ascii_digit()));
    let within = |part: Part, t: &str| {
        let (min, max) = part.range();
        number(t).filter(|v| (min..=max).contains(v)).map(|v| (part, v))
    };
    let date = |t: &str| -> Option<Vec<(Part, u32)>> {
        let mut at = t.split('-');
        let (y, m, d) = (at.next()?, at.next()?, at.next()?);
        let all = [within(Part::Year, y)?, within(Part::Month, m)?, within(Part::Day, d)?];
        (at.next().is_none() && all[2].1 <= month_days(all[0].1, all[1].1)).then(|| all.to_vec())
    };
    let time = |t: &str| -> Option<Vec<(Part, u32)>> {
        let mut at = t.split(':');
        let hour = number(at.next()?).filter(|h| *h < 24)?;
        let mut all = vec![
            (Part::Hour, (hour + 11) % 12 + 1),
            (Part::Meridiem, u32::from(hour >= 12)),
            within(Part::Minute, at.next()?)?,
        ];
        if let Some(second) = at.next() {
            let (whole, fraction) = second.split_once('.').unwrap_or((second, ""));
            all.push(within(Part::Second, whole)?);
            if !fraction.is_empty() && fraction.len() <= 3 {
                all.push((Part::Milli, number(&format!("{fraction:0<3}"))?));
            }
        }
        Some(all)
    };
    let found = match kind {
        "date" => date(value),
        "time" => time(value),
        "datetime-local" => value
            .split_once(['T', ' '])
            .and_then(|(d, t)| Some([date(d)?, time(t)?].concat())),
        "month" => value.split_once('-').and_then(|(y, m)| {
            let month = within(Part::Month, m)?;
            Some(vec![within(Part::Year, y)?, month, (Part::MonthName, month.1)])
        }),
        "week" => value.split_once("-W").and_then(|(y, w)| {
            let year = within(Part::Year, y)?;
            let week = within(Part::Week, w)?;
            (week.1 <= weeks(year.1)).then(|| vec![year, week])
        }),
        _ => None,
    };
    found.unwrap_or_default()
}

impl DateField {
    fn get(&self, part: Part) -> Option<u32> {
        let at = self.parts.iter().position(|p| *p == part)?;
        self.values[at]
    }

    /// The value the segments make, or "".
    fn compose(&self) -> String {
        if self.values.iter().any(Option::is_none) {
            return String::new();
        }
        let get = |part| self.get(part).unwrap_or(0);
        let year = get(Part::Year);
        let date = || {
            let (month, day) = (get(Part::Month), get(Part::Day));
            (day <= month_days(year, month)).then(|| format!("{year:04}-{month:02}-{day:02}"))
        };
        let time = || {
            let hour = if self.locale.meridiem.is_some() {
                get(Part::Hour) % 12 + 12 * get(Part::Meridiem)
            } else {
                get(Part::Hour)
            };
            let mut text = format!("{hour:02}:{:02}", get(Part::Minute));
            if self.parts.contains(&Part::Second) {
                text += &format!(":{:02}", get(Part::Second));
            }
            if self.parts.contains(&Part::Milli) {
                text += &format!(".{:03}", get(Part::Milli));
            }
            text
        };
        match self.kind.as_str() {
            "month" => {
                let month = self.get(Part::Month).unwrap_or_else(|| get(Part::MonthName));
                Some(format!("{year:04}-{month:02}"))
            }
            "week" => {
                let week = get(Part::Week);
                (week <= weeks(year)).then(|| format!("{year:04}-W{week:02}"))
            }
            "time" => Some(time()),
            "datetime-local" => date().map(|d| format!("{d}T{}", time())),
            _ => date(),
        }
        .unwrap_or_default()
    }

    fn read(&mut self, value: &str) {
        let found = parse(&self.kind, value);
        for (at, part) in self.parts.iter().enumerate() {
            self.values[at] = find(&found, *part);
        }
        // A clock of 24 hours shows the hour as it is in the value.
        if self.locale.meridiem.is_none() {
            if let (Some(at), Some(hour)) = (self.position(Part::Hour), find(&found, Part::Hour)) {
                let afternoon = find(&found, Part::Meridiem) == Some(1);
                self.values[at] = Some(hour % 12 + if afternoon { 12 } else { 0 });
            }
        }
        self.value = value.to_string();
        self.typed = 0;
    }

    fn position(&self, part: Part) -> Option<usize> {
        self.parts.iter().position(|p| *p == part)
    }

    fn range(&self, part: Part) -> (u32, u32) {
        match part {
            Part::Hour if self.locale.meridiem.is_none() => (0, 23),
            _ => part.range(),
        }
    }

    fn text(&self, part: Part, value: Option<u32>) -> String {
        let locale = self.locale;
        let Some(v) = value else {
            return match part {
                Part::Day => locale.placeholders[0].into(),
                Part::Month => locale.placeholders[1].into(),
                // A month and a week have no words for the year.
                Part::Year if matches!(self.kind.as_str(), "month" | "week") => "----".into(),
                Part::Year => locale.placeholders[2].into(),
                Part::MonthName => "---------".into(),
                Part::Milli => "---".into(),
                _ => "--".into(),
            };
        };
        match part {
            Part::MonthName => locale
                .months
                .map_or_else(String::new, |m| m[(v as usize).clamp(1, 12) - 1].into()),
            Part::Meridiem => locale.meridiem.map_or("", |m| m[(v as usize).min(1)]).into(),
            Part::Year => format!("{v:04}"),
            Part::Milli => format!("{v:03}"),
            _ => format!("{v:02}"),
        }
    }

    /// The last place Tab stops at: the button of the picker, which a field
    /// that cannot be changed does not have.
    fn last_stop(&self, writable: bool) -> usize {
        self.parts.len() - usize::from(!writable)
    }

    fn go(&mut self, at: usize) {
        // Zeros alone become the least there is.
        if let Some((part, value)) = self.parts.get(self.at).zip(self.values.get_mut(self.at)) {
            if self.typed > 0 && value.is_none() {
                *value = Some(if *part == Part::Hour { 12 } else { part.range().0 });
            }
        }
        self.at = at.min(self.parts.len());
        self.typed = 0;
        self.letters.clear();
    }

    /// The next segment, staying at the last one.
    fn advance(&mut self) {
        self.go((self.at + 1).min(self.parts.len() - 1));
    }

    /// One key at the current stop. False when the field has no use for it.
    fn key(&mut self, key: &str, shift: bool, writable: bool, limits: &Limits) -> bool {
        let count = self.parts.len();
        match key {
            "ArrowLeft" => self.go(self.at.saturating_sub(1)),
            "ArrowRight" => self.advance(),
            "Tab" if shift && self.at > 0 => self.go(self.at - 1),
            "Tab" if !shift && self.at < self.last_stop(writable) => self.go(self.at + 1),
            "Tab" => return false,
            _ if self.at >= count => return false,
            _ => return self.segment_key(key, writable, limits),
        }
        true
    }

    fn segment_key(&mut self, key: &str, writable: bool, limits: &Limits) -> bool {
        let part = self.parts[self.at];
        let now = self.values[self.at];
        let (step, fixed) = limits.step(part);
        match key {
            "/" | ":" | "-" | "." | "," | " " if self.typed > 0 => self.advance(),
            "ArrowUp" | "ArrowDown" => {
                let (mut min, mut max) = limits.range(part);
                if part == Part::Hour && self.locale.meridiem.is_none() {
                    (min, max) = (0, 23);
                }
                // A range of one leaves nothing to choose.
                if writable && !fixed && min < max {
                    let up = key == "ArrowUp";
                    let unbounded = part == Part::Year && (min, max) == part.range();
                    self.values[self.at] = Some(match now {
                        None if unbounded => this_year(),
                        None => if up { min } else { max },
                        Some(v) if up => {
                            let next = (v / step + 1) * step;
                            if next > max || next < min { min } else { next }
                        }
                        Some(v) => {
                            let next = v.checked_sub(1).map(|v| v / step * step);
                            match next {
                                Some(n) if n >= min && n <= max => n,
                                _ => max / step * step,
                            }
                        }
                    });
                    self.typed = 0;
                }
            }
            "Backspace" | "Delete" => {
                if writable && !fixed {
                    self.values[self.at] = None;
                    self.typed = 0;
                    self.letters.clear();
                }
            }
            _ => {
                let mut chars = key.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else {
                    return false;
                };
                if part == Part::Meridiem {
                    let value = match c.to_ascii_lowercase() {
                        'a' => 0,
                        'p' => 1,
                        _ => return false,
                    };
                    if writable {
                        self.values[self.at] = Some(value);
                    }
                } else if part == Part::MonthName && c.is_alphabetic() {
                    if writable {
                        self.letter(c);
                    }
                } else if let Some(digit) = c.to_digit(10) {
                    if writable && !fixed {
                        self.digit(digit);
                    }
                } else {
                    return false;
                }
            }
        }
        true
    }

    /// Goes to the month whose name starts with what was typed.
    fn letter(&mut self, c: char) {
        let Some(months) = self.locale.months else {
            return;
        };
        self.letters.extend(c.to_lowercase());
        let now = self.values[self.at].map_or(0, |v| v as usize);
        for start in [self.letters.clone(), c.to_lowercase().collect()] {
            // More letters may keep the month there is.
            let from = if start.chars().count() > 1 { now.saturating_sub(1) } else { now };
            let found = (0..12)
                .map(|i| (from + i) % 12)
                .find(|i| months[*i].to_lowercase().starts_with(&start));
            if let Some(found) = found {
                self.values[self.at] = Some(found as u32 + 1);
                self.letters = start;
                return;
            }
        }
    }

    fn digit(&mut self, digit: u32) {
        let part = self.parts[self.at];
        let (min, mut max) = self.range(part);
        // A clock of 12 hours takes an hour of 24 too.
        if part == Part::Hour {
            max = 23;
        }
        let mut number = if self.typed > 0 { self.buffer * 10 + digit } else { digit };
        let mut typed = self.typed + 1;
        if number > max {
            (number, typed) = (digit, 1);
        }
        self.buffer = number;
        self.typed = typed;
        let mut shown = (number >= min).then_some(number);
        if part == Part::Hour && self.locale.meridiem.is_some() {
            if number > 12 {
                shown = Some(number - 12);
                if let Some(at) = self.position(Part::Meridiem) {
                    self.values[at] = Some(1);
                }
            } else if number == 0 && typed > 1 {
                shown = Some(12);
            }
        }
        // A zero waits for the digit after it.
        self.values[self.at] = shown;
        if typed >= part.width() || number.saturating_mul(10) > max {
            self.advance();
        }
    }
}

fn is_date_kind(kind: &str) -> bool {
    matches!(kind, "date" | "month" | "week" | "time" | "datetime-local")
}

/// What a picker for a date or time field needs to know.
pub struct DatePicker {
    pub kind: String,
    pub value: String,
    pub min: String,
    pub max: String,
    pub step: String,
    /// The month names, when the language of the field has them listed.
    pub months: Option<[&'static str; 12]>,
    pub weekdays: [&'static str; 7],
    pub first_day: u8,
    /// "Today" and "Clear".
    pub words: [&'static str; 2],
    /// "This week".
    pub this_week: &'static str,
    /// The halves of the day, of a clock of 12 hours.
    pub meridiem: Option<[&'static str; 2]>,
    /// The time has seconds.
    pub seconds: bool,
}

impl BaseDocument {
    /// What a picker needs, for a field that can be changed.
    pub fn date_picker(&mut self, id: NodeId) -> Option<DatePicker> {
        self.update_date_fields();
        if !self.date_writable(id) {
            return None;
        }
        let field = self.date_fields.get(&id)?;
        let element = self.nodes.get(id)?.element_data()?;
        let attr = |name| element.attr(name).unwrap_or_default().to_string();
        let locale = field.locale;
        Some(DatePicker {
            kind: field.kind.clone(),
            value: field.value.clone(),
            min: attr(local_name!("min")),
            max: attr(local_name!("max")),
            step: attr(local_name!("step")),
            months: locale.months,
            weekdays: locale.weekdays,
            first_day: locale.first_day,
            words: locale.words,
            this_week: locale.this_week,
            meridiem: locale.meridiem,
            seconds: field.precision.0,
        })
    }

    /// Asks whoever shows the document for the picker of a field.
    pub fn ask_date_picker(&mut self, id: NodeId) {
        if self.date_picker(id).is_some() {
            self.date_picker_asked = Some(id);
        }
    }

    pub fn take_date_picker_asked(&mut self) -> Option<NodeId> {
        self.date_picker_asked.take()
    }

    /// The button that opens the picker of a date field.
    pub fn date_button(&self, id: NodeId) -> Option<NodeId> {
        let field = self.date_fields.get(&id)?;
        let kind = self.get_node(id)?.attr(local_name!("type"))?;
        kind.eq_ignore_ascii_case(&field.kind).then_some(field.icon)
    }

    /// Whether the keys go to the button.
    pub fn date_at_button(&self, id: NodeId) -> bool {
        self.date_fields.get(&id).is_some_and(|f| f.at == f.parts.len())
    }

    /// The language the date and time fields are written in, such as `de-DE`.
    pub fn set_locale(&mut self, locale: &str) {
        let locale = locale::of(locale);
        if !std::ptr::eq(locale, self.locale()) {
            self.locale = Some(locale);
            self.date_fields.values_mut().for_each(|f| f.kind.clear());
        }
    }

    fn locale(&self) -> &'static Locale {
        self.locale.unwrap_or_else(|| locale::of("en-US"))
    }

    fn date_limits(&self, id: NodeId, kind: &str) -> Limits {
        let Some(element) = self.nodes.get(id).and_then(|n| n.element_data()) else {
            return Limits::default();
        };
        let step = element.attr(local_name!("step")).and_then(|s| s.parse::<f64>().ok());
        let timed = matches!(kind, "time" | "datetime-local");
        let step = step.filter(|s| *s > 0.0 && timed).map_or(60_000, |s| (s * 1000.0).round() as u64);
        let ends = |name| parse(kind, element.attr(name).unwrap_or_default());
        Limits { min: ends(local_name!("min")), max: ends(local_name!("max")), step: step.max(1) }
    }

    fn date_writable(&self, id: NodeId) -> bool {
        let element = self.nodes.get(id).and_then(|n| n.element_data());
        element.is_some_and(|e| {
            !e.has_attr(local_name!("readonly")) && !e.has_attr(local_name!("disabled"))
        })
    }

    /// Gives the date and time fields their segments and brings what they
    /// show up to date. Called before a resolve.
    pub(crate) fn update_date_fields(&mut self) {
        let inputs: Vec<(NodeId, String, String)> = self
            .date_inputs
            .iter()
            .filter_map(|id| {
                let node = self.nodes.get(*id)?;
                let element = node.element_data()?;
                let kind = element.attr(local_name!("type"))?.to_ascii_lowercase();
                (node.flags.is_in_document()
                    && element.name.local == local_name!("input")
                    && is_date_kind(&kind))
                .then(|| {
                    let value = self.date_values.get(id).map(String::as_str);
                    let value = value.or_else(|| element.attr(local_name!("value")));
                    (*id, kind, value.unwrap_or_default().to_string())
                })
            })
            .collect();
        self.date_inputs.retain(|id| self.nodes.contains_key(*id));
        self.date_fields.retain(|id, _| self.nodes.contains_key(*id));
        self.date_values.retain(|id, _| self.nodes.contains_key(*id));
        for (id, kind, value) in inputs {
            let limits = self.date_limits(id, &kind);
            let stale = self.date_fields.get(&id).is_none_or(|f| {
                f.kind != kind || {
                    let need = precision(&parse(&kind, &value), limits.step);
                    // Segments are not taken away from under an edit.
                    f.value != value && !value.is_empty() && need != f.precision
                }
            });
            if stale {
                self.build_date_field(id, &kind, &value, &limits);
            }
            let focused = self.get_focussed_node_id() == Some(id);
            let Some(field) = self.date_fields.get_mut(&id) else {
                continue;
            };
            if field.value != value {
                field.read(&value);
            }
            if !focused {
                field.at = 0;
                field.typed = 0;
                field.letters.clear();
            }
            // A change to max can resize the year without discarding a
            // partially typed segment or moving the user's focus.
            if field.year_digits != limits.year_digits() {
                field.year_digits = limits.year_digits();
                if let Some(at) = field.parts.iter().position(|part| *part == Part::Year) {
                    let span = field.spans[at];
                    let style = Part::Year.style(field.year_digits, field.highlighted == Some(at));
                    let name = QualName::new(None, ns!(), local_name!("style"));
                    self.mutate().set_attribute(span, name, &style);
                }
            }
            self.show_date_field(id, focused);
        }
    }

    fn build_date_field(&mut self, id: NodeId, kind: &str, value: &str, limits: &Limits) {
        let locale = self.locale();
        let need = precision(&parse(kind, value), limits.step);
        let (parts, before, end) = layout(kind, locale, need);
        let old = self.get_node(id).and_then(|n| n.shadow_root_id());
        let name = |n: &str| QualName::new(None, ns!(html), n.into());
        let plain = |n: &str| QualName::new(None, ns!(), n.into());
        let root = match old {
            Some(root) => {
                self.mutate().remove_and_drop_all_children(root);
                root
            }
            None => {
                let root = self.mutate().create_element(name("#document-fragment"), Vec::new());
                if !self.attach_shadow(id, root, false) {
                    self.mutate().remove_and_drop_node(root);
                    return;
                }
                self.set_internal_shadow(root);
                root
            }
        };
        let mut spans = Vec::new();
        let mut mutator = self.mutate();
        // Only the editor shrinks when an author specifies a narrow field.
        // Keep the picker's hit target and the clipped text separate.
        let editor = mutator.create_element(name("span"), Vec::new());
        let gap = if kind == "time" { ";margin-inline-end:8px" } else { "" };
        let style = format!("display:flex;align-items:center;min-width:0;overflow:clip{gap}");
        mutator.set_attribute(editor, plain("style"), &style);
        mutator.append_children(root, &[editor]);
        let mut append = |text: &str| {
            let span = mutator.create_element(name("span"), Vec::new());
            let text = mutator.create_text_node(text);
            mutator.append_children(span, &[text]);
            mutator.append_children(editor, &[span]);
            span
        };
        for (part, gap) in parts.iter().zip(&before) {
            if !gap.is_empty() {
                append(gap);
            }
            spans.push((append(""), *part));
        }
        if !end.is_empty() {
            append(end);
        }
        for (span, part) in &spans {
            let (min, max) = match part {
                Part::Hour if locale.meridiem.is_none() => (0, 23),
                _ => part.range(),
            };
            mutator.set_attribute(*span, plain("role"), "spinbutton");
            mutator.set_attribute(*span, plain("aria-label"), part.label());
            mutator.set_attribute(*span, plain("aria-valuemin"), &min.to_string());
            mutator.set_attribute(*span, plain("aria-valuemax"), &max.to_string());
            mutator.set_attribute(*span, plain("style"), &part.style(limits.year_digits(), false));
        }
        let icon = mutator.create_element(name("span"), Vec::new());
        let what = match kind {
            "datetime-local" => "local date and time",
            other => other,
        };
        mutator.set_attribute(icon, plain("role"), "button");
        mutator.set_attribute(icon, plain("aria-label"), &format!("Show {what} picker"));
        mutator.set_attribute(icon, plain("style"), &picker_style(kind, false));
        mutator.append_children(root, &[icon]);
        drop(mutator);
        let mut field = DateField {
            kind: kind.to_string(),
            value: String::new(),
            values: vec![None; parts.len()],
            parts,
            spans: spans.iter().map(|s| s.0).collect(),
            icon,
            at: 0,
            typed: 0,
            buffer: 0,
            letters: String::new(),
            highlighted: None,
            locale,
            precision: need,
            year_digits: limits.year_digits(),
        };
        field.read(value);
        self.date_fields.insert(id, field);
    }

    fn show_date_field(&mut self, id: NodeId, focused: bool) {
        let Some(field) = self.date_fields.get_mut(&id) else {
            return;
        };
        let texts: Vec<(NodeId, String, Option<u32>)> = field
            .spans
            .iter()
            .zip(field.parts.iter().zip(&field.values))
            .map(|(span, (part, value))| (*span, field.text(*part, *value), *value))
            .collect();
        let highlight = focused.then_some(field.at);
        let old = std::mem::replace(&mut field.highlighted, highlight);
        let mut changed_styles = Vec::new();
        if old != highlight {
            for (at, on) in [(old, false), (highlight, true)] {
                let Some(at) = at else { continue };
                if let Some(part) = field.parts.get(at) {
                    changed_styles.push((field.spans[at], part.style(field.year_digits, on)));
                } else {
                    changed_styles.push((field.icon, picker_style(&field.kind, on)));
                }
            }
        }
        let plain = |n: &str| QualName::new(None, ns!(), n.into());
        for (span, text, value) in texts {
            let Some(node) = self.get_node(span).and_then(|n| n.children.first().copied()) else {
                continue;
            };
            if self.nodes[node].text_data().is_none_or(|t| t.content == text) {
                continue;
            }
            let mut mutator = self.mutate();
            mutator.set_node_text(node, &text);
            match value {
                Some(value) => {
                    mutator.set_attribute(span, plain("aria-valuenow"), &value.to_string());
                    mutator.set_attribute(span, plain("aria-valuetext"), &text);
                }
                None => {
                    mutator.clear_attribute(span, plain("aria-valuenow"));
                    mutator.set_attribute(span, plain("aria-valuetext"), "blank");
                }
            }
        }
        for (node, style) in changed_styles {
            self.mutate().set_attribute(node, plain("style"), &style);
        }
    }

    /// A key at a date or time field. None when the field has no use for it,
    /// otherwise whether its value changed.
    pub fn date_key(&mut self, id: NodeId, key: &str, shift: bool) -> Option<bool> {
        self.update_date_fields();
        let kind = self.date_fields.get(&id)?.kind.clone();
        let (limits, writable) = (self.date_limits(id, &kind), self.date_writable(id));
        let field = self.date_fields.get_mut(&id)?;
        if !field.key(key, shift, writable, &limits) {
            return None;
        }
        let value = field.compose();
        let changed = value != field.value;
        if changed {
            field.value = value.clone();
            self.set_date_value(id, &value);
        }
        self.show_date_field(id, true);
        Some(changed)
    }

    /// The boxes of the segments of a field, to find the one pressed.
    pub fn date_segments(&self, id: NodeId) -> Vec<NodeId> {
        self.date_fields.get(&id).map_or_else(Vec::new, |f| f.spans.clone())
    }

    /// What the user or a script made of a date field, when they did.
    pub fn date_value(&self, id: NodeId) -> Option<&str> {
        self.date_values.get(&id).map(String::as_str)
    }

    pub fn set_date_value(&mut self, id: NodeId, value: &str) {
        self.note_change(id);
        self.date_values.insert(id, value.to_string());
    }

    /// The segment of a date field that the keys go to, or its button.
    pub fn date_focus(&self, id: NodeId) -> Option<NodeId> {
        let field = self.date_fields.get(&id)?;
        field.spans.get(field.at).copied().or(Some(field.icon))
    }

    /// Enters a segment of a field: the one pressed, or the last stop when the
    /// focus came from behind.
    pub fn enter_date_segment(&mut self, id: NodeId, at: usize) {
        self.update_date_fields();
        let writable = self.date_writable(id);
        if let Some(field) = self.date_fields.get_mut(&id) {
            field.typed = 0;
            field.go(at.min(field.last_stop(writable)));
            self.show_date_field(id, true);
        }
    }
}
