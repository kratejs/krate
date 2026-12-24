//! The picker of a date or time field: a month of days, the months of a year, or
//! columns of hours and minutes, as a small document that a window shows in a
//! popup. What is pressed in it is the element with the id `i<number>`.

use std::fmt::Write;

use blitz_dom::DatePicker;

use crate::editing::dates;

const DAY: i64 = 86_400_000;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    /// Months to move the month that is shown by.
    Page(i64),
    /// A day, a month or a week, as the number of its value.
    Pick(i64),
    /// A value of a column of the time.
    Set(usize, i64),
    Today,
    Clear,
}

/// What came of a key or a press.
#[derive(Clone, PartialEq, Debug)]
pub enum Picked {
    Nothing,
    /// The document is another one now.
    Changed,
    /// The field takes this value and the picker closes.
    Value(String),
    Close,
}

pub struct Picker {
    info: DatePicker,
    /// The day the grid's cursor is on, in days since 1970; for a month field
    /// the months since 1970.
    cursor: i64,
    /// Hours, minutes and seconds.
    time: [i64; 3],
    /// The column of the time the arrows move in; none while they move in the
    /// grid.
    column: Option<usize>,
    today: i64,
    acts: Vec<Act>,
}

fn month_of(day: i64) -> i64 {
    let (year, month, _) = dates::date(day);
    (year - 1970) * 12 + month - 1
}

fn first_of(month: i64) -> i64 {
    dates::days(1970 + month.div_euclid(12), month.rem_euclid(12) + 1, 1)
}

/// The same day of another month, or its last.
fn shift_months(day: i64, by: i64) -> i64 {
    let month = month_of(day) + by;
    let offset = day - first_of(month_of(day));
    first_of(month) + offset.min(first_of(month + 1) - first_of(month) - 1)
}

/// The weekday, Sunday being 0.
fn weekday(day: i64) -> i64 {
    (day + 4).rem_euclid(7)
}

impl Picker {
    /// `today` is in days since 1970.
    pub fn new(info: DatePicker, today: i64) -> Picker {
        let number = dates::number(&info.kind, &info.value).map(|n| n as i64);
        let mut picker = Picker {
            cursor: 0,
            time: [12, 0, 0],
            column: (info.kind == "time").then_some(0),
            today,
            acts: Vec::new(),
            info,
        };
        picker.cursor = match picker.info.kind.as_str() {
            "month" => number.unwrap_or_else(|| month_of(today)),
            "time" => today,
            _ => number.map_or(today, |n| n.div_euclid(DAY)),
        };
        if let Some(n) = number.filter(|_| matches!(picker.info.kind.as_str(), "time" | "datetime-local")) {
            let n = n.rem_euclid(DAY) / 1000;
            picker.time = [n / 3600, n / 60 % 60, n % 60];
        }
        if number.is_none() {
            picker.cursor = picker.within(picker.cursor);
        }
        // As in Chromium, the cursor starts on a day that can be chosen.
        if picker.info.kind != "time" && !picker.open(picker.cursor) {
            let near = (1..400).flat_map(|by| [picker.cursor + by, picker.cursor - by]);
            if let Some(at) = near.into_iter().find(|at| picker.open(*at)) {
                picker.cursor = at;
            }
        }
        picker
    }

    fn limit(&self, text: &str) -> Option<i64> {
        dates::number(&self.info.kind, text).map(|n| n as i64)
    }

    /// The nearest to a day or month that `min` and `max` allow.
    fn within(&self, at: i64) -> i64 {
        let unit = if matches!(self.info.kind.as_str(), "month" | "time") { 1 } else { DAY };
        let mut at = at;
        if let Some(min) = self.limit(&self.info.min) {
            at = at.max(min.div_euclid(unit));
        }
        if let Some(max) = self.limit(&self.info.max) {
            at = at.min(max.div_euclid(unit));
        }
        at
    }

    /// Whether a value number is between the ends and on a step.
    fn allowed(&self, number: i64) -> bool {
        let min = self.limit(&self.info.min);
        let max = self.limit(&self.info.max);
        // A time may run over midnight.
        let inside = match (min, max) {
            (Some(min), Some(max)) if self.info.kind == "time" && min > max => number >= min || number <= max,
            _ => min.is_none_or(|m| number >= m) && max.is_none_or(|m| number <= m),
        };
        let (unit, usual) = dates::step(&self.info.kind);
        let step = match self.info.step.as_str() {
            "any" => return inside,
            text => text.parse::<f64>().ok().filter(|s| *s > 0.0).unwrap_or(usual) * unit,
        };
        // Weeks count from the Monday before 1970.
        let start = if self.info.kind == "week" { -3 * DAY } else { 0 };
        let base = min.unwrap_or(start);
        inside && ((number - base) as f64 / step).fract().abs() < 1e-7
    }

    /// The value number of the day or month the cursor would pick.
    fn number(&self, at: i64) -> i64 {
        match self.info.kind.as_str() {
            "month" => at,
            "week" => (at - (weekday(at) + 6) % 7) * DAY,
            "datetime-local" => at * DAY + self.time_of(),
            _ => at * DAY,
        }
    }

    fn time_of(&self) -> i64 {
        let [h, m, s] = self.time;
        (h * 3600 + m * 60 + s) * 1000
    }

    /// Whether a day can be picked: with a time, at some time of it.
    fn open(&self, at: i64) -> bool {
        if self.info.kind != "datetime-local" {
            return self.allowed(self.number(at));
        }
        let min = self.limit(&self.info.min).map(|m| m.div_euclid(DAY));
        let max = self.limit(&self.info.max).map(|m| m.div_euclid(DAY));
        min.is_none_or(|m| at >= m) && max.is_none_or(|m| at <= m)
    }

    fn today_cursor(&self) -> i64 {
        match self.info.kind.as_str() {
            "month" => month_of(self.today),
            _ => self.today,
        }
    }

    fn value(&self) -> Picked {
        let number = match self.info.kind.as_str() {
            "time" => self.time_of(),
            _ => self.number(self.cursor),
        };
        if !self.allowed(number) {
            return Picked::Nothing;
        }
        Picked::Value(dates::text(&self.info.kind, number as f64))
    }

    fn columns(&self) -> usize {
        match self.info.kind.as_str() {
            "time" | "datetime-local" => 2 + usize::from(self.info.seconds),
            _ => 0,
        }
    }

    /// How far one of a column is from the next.
    fn column_step(&self, column: usize) -> i64 {
        let step = self.info.step.parse::<f64>().ok().filter(|s| *s > 0.0).unwrap_or(60.0) as i64;
        let (unit, whole) = [(3600, 24), (60, 60), (1, 60)][column];
        let by = step / unit;
        if by > 1 && step % unit == 0 && by < whole && whole % by == 0 { by } else { 1 }
    }

    fn turn(&mut self, column: usize, by: i64) {
        let whole = if column == 0 { 24 } else { 60 };
        self.time[column] = (self.time[column] + by * self.column_step(column)).rem_euclid(whole);
    }

    fn act(&mut self, act: Act) -> Picked {
        match act {
            Act::Page(by) if self.info.kind == "month" => self.cursor = self.within(self.cursor + by),
            Act::Page(by) => self.cursor = self.within(shift_months(self.cursor, by)),
            Act::Pick(at) => {
                if !self.open(at) {
                    return Picked::Nothing;
                }
                self.cursor = at;
                // A time is chosen beside the day.
                if self.info.kind != "datetime-local" {
                    return self.value();
                }
            }
            Act::Set(column, to) => {
                self.time[column] = to;
                self.column = Some(column);
                if self.info.kind == "time" && column + 1 == self.columns() {
                    return self.value();
                }
            }
            Act::Today => {
                self.cursor = self.today_cursor();
                return self.value();
            }
            Act::Clear => return Picked::Value(String::new()),
        }
        Picked::Changed
    }

    /// A press on the element `i<index>`.
    pub fn press(&mut self, index: usize) -> Picked {
        match self.acts.get(index) {
            Some(act) => self.act(*act),
            None => Picked::Nothing,
        }
    }

    pub fn key(&mut self, key: &str, shift: bool) -> Picked {
        match key {
            "Escape" => return Picked::Close,
            "Enter" | " " => return self.value(),
            // Between the days and the time of a date with a time.
            "Tab" if self.info.kind == "datetime-local" => {
                self.column = match self.column {
                    None => Some(0),
                    Some(c) if c + 1 < self.columns() => Some(c + 1),
                    Some(_) => None,
                };
                return Picked::Changed;
            }
            "Tab" => return Picked::Close,
            _ => {}
        }
        if let Some(column) = self.column {
            match key {
                "ArrowUp" => self.turn(column, -1),
                "ArrowDown" => self.turn(column, 1),
                "ArrowLeft" => self.column = Some(column.saturating_sub(1)),
                "ArrowRight" => self.column = Some((column + 1).min(self.columns() - 1)),
                _ => return Picked::Nothing,
            }
            return Picked::Changed;
        }
        let month = self.info.kind == "month";
        let row = if month { 3 } else { 7 };
        let start = (weekday(self.cursor) - i64::from(self.info.first_day)).rem_euclid(7);
        let to = match key {
            "ArrowLeft" => self.cursor - 1,
            "ArrowRight" => self.cursor + 1,
            "ArrowUp" => self.cursor - row,
            "ArrowDown" => self.cursor + row,
            "PageUp" | "PageDown" => {
                let by = if key == "PageUp" { -1 } else { 1 };
                if month {
                    self.cursor + 12 * by
                } else {
                    shift_months(self.cursor, if shift { 12 * by } else { by })
                }
            }
            "Home" if !month => self.cursor - start,
            "End" if !month => self.cursor + 6 - start,
            _ => return Picked::Nothing,
        };
        self.cursor = self.within(to);
        Picked::Changed
    }

    /// The wheel over the element `i<index>` turns its column or the months.
    pub fn wheel(&mut self, index: Option<usize>, steps: i64) -> Picked {
        match index.and_then(|i| self.acts.get(i).copied()) {
            Some(Act::Set(column, _)) => self.turn(column, steps),
            _ if self.info.kind == "time" => return Picked::Nothing,
            _ => return self.act(Act::Page(if self.info.kind == "month" { 12 * steps } else { steps })),
        }
        Picked::Changed
    }

    /// How many elements can be pressed.
    pub fn count(&self) -> usize {
        self.acts.len()
    }

    /// The element the keys are at, for those who are told of it.
    pub fn focus(&self) -> Option<usize> {
        let at = |wanted: Act| self.acts.iter().position(|a| *a == wanted);
        match self.column {
            Some(column) => at(Act::Set(column, self.time[column])),
            None => at(Act::Pick(self.cursor)),
        }
    }

    fn button(&mut self, out: &mut String, act: Act, class: &str, role: &str, label: &str, text: &str) {
        let n = self.acts.len();
        self.acts.push(act);
        let selected = if class.contains("cur") { " aria-selected=\"true\"" } else { "" };
        let disabled = if class.contains("off") { " aria-disabled=\"true\"" } else { "" };
        let _ = write!(
            out,
            "<div id=\"i{n}\" class=\"{class}\" role=\"{role}\" aria-label=\"{label}\"{selected}{disabled}>{text}</div>"
        );
    }

    fn month_name(&self, month: i64) -> String {
        let at = month.rem_euclid(12) as usize;
        self.info.months.map_or_else(|| format!("{:02}", at + 1), |m| m[at].into())
    }

    fn grid(&mut self, out: &mut String) {
        let month = if self.info.kind == "month" { self.cursor } else { month_of(self.cursor) };
        let year = 1970 + month.div_euclid(12);
        let months = self.info.kind == "month";
        let title = if months { format!("{year}") } else { format!("{} {year}", self.month_name(month)) };
        out.push_str("<div class=\"head\">");
        self.button(out, Act::Page(-12), "nav", "button", "Previous year", "«");
        if !months {
            self.button(out, Act::Page(-1), "nav", "button", "Previous month", "‹");
        }
        let _ = write!(out, "<div class=\"title\">{title}</div>");
        if !months {
            self.button(out, Act::Page(1), "nav", "button", "Next month", "›");
        }
        self.button(out, Act::Page(12), "nav", "button", "Next year", "»");
        out.push_str("</div>");
        if months {
            out.push_str("<div class=\"grid months\" role=\"grid\">");
            let now = month_of(self.today);
            for m in (year - 1970) * 12..(year - 1969) * 12 {
                let mut class = String::from("cell");
                for (on, name) in [(m == self.cursor, " cur"), (m == now, " now"), (!self.open(m), " off")] {
                    if on {
                        class.push_str(name);
                    }
                }
                let name = self.month_name(m);
                let short: String = name.chars().take(3).collect();
                self.button(out, Act::Pick(m), &class, "gridcell", &format!("{name} {year}"), &short);
            }
            out.push_str("</div>");
            return;
        }
        let first_day = i64::from(self.info.first_day);
        out.push_str("<div class=\"grid days\" role=\"grid\">");
        for i in 0..7 {
            let name = self.info.weekdays[((first_day + i) % 7) as usize];
            let _ = write!(out, "<div class=\"week\">{name}</div>");
        }
        let start = first_of(month) - (weekday(first_of(month)) - first_day).rem_euclid(7);
        let week = |day: i64| day - (weekday(day) + 6) % 7;
        for day in start..start + 42 {
            let (y, m, d) = dates::date(day);
            let cursor = if self.info.kind == "week" { week(day) == week(self.cursor) } else { day == self.cursor };
            let mut class = String::from("cell");
            for (on, name) in [
                (cursor, " cur"),
                (day == self.today, " now"),
                (month_of(day) != month, " out"),
                (!self.open(day), " off"),
            ] {
                if on {
                    class.push_str(name);
                }
            }
            let label = format!("{y:04}-{m:02}-{d:02}");
            self.button(out, Act::Pick(day), &class, "gridcell", &label, &d.to_string());
        }
        out.push_str("</div>");
    }

    /// Seven values of each column, around the one that is chosen.
    fn times(&mut self, out: &mut String) {
        out.push_str("<div class=\"times\">");
        for column in 0..self.columns() {
            let label = ["Hours", "Minutes", "Seconds"][column];
            let _ = write!(out, "<div class=\"column\" role=\"listbox\" aria-label=\"{label}\">");
            let (now, step) = (self.time[column], self.column_step(column));
            let whole = if column == 0 { 24 } else { 60 };
            for offset in -3..=3 {
                let value = (now + offset * step).rem_euclid(whole);
                let text = match self.info.meridiem {
                    Some(half) if column == 0 => {
                        format!("{:02} {}", (value + 11) % 12 + 1, half[usize::from(value >= 12)])
                    }
                    _ => format!("{value:02}"),
                };
                let class = match offset {
                    0 if self.column == Some(column) => "cell cur at",
                    0 => "cell cur",
                    _ => "cell",
                };
                self.button(out, Act::Set(column, value), class, "option", &text, &text);
            }
            out.push_str("</div>");
        }
        out.push_str("</div>");
    }

    /// The document of the picker. `colors` are the background, the text, the
    /// borders, what is chosen and what is dim.
    pub fn html(&mut self, colors: [&str; 5]) -> String {
        let [bg, fg, border, hover, dim] = colors;
        let mut out = format!(
            "<!doctype html><html><head><style>html,body{{margin:0;padding:0;background:{bg};overflow:hidden}}\
             body{{font:13px/18px system-ui,sans-serif;color:{fg}}}\
             #m{{display:inline-block;box-sizing:border-box;padding:6px;border:1px solid {border};background:{bg};white-space:nowrap}}\
             .body{{display:flex;gap:8px}}.head{{display:flex;align-items:center;margin-bottom:4px}}\
             .title{{flex:1;text-align:center;font-weight:bold}}.nav{{width:22px;text-align:center}}\
             .grid{{display:grid;text-align:center}}.days{{grid-template-columns:repeat(7,28px)}}\
             .months{{grid-template-columns:repeat(3,60px)}}.months .cell{{padding:6px 0}}\
             .week{{color:{dim};font-size:11px}}.cell{{padding:2px 0;border:1px solid transparent}}\
             .now{{border-color:{border}}}.out,.off{{color:{dim}}}.off{{opacity:.45}}.cur{{background:{hover}}}\
             .at{{border-color:{fg}}}.times{{display:flex;gap:4px;text-align:center}}.column{{min-width:30px;padding:0 2px}}\
             .foot{{display:flex;justify-content:space-between;margin-top:4px}}.foot div{{padding:2px 6px}}\
             </style></head><body><div id=\"m\" role=\"dialog\">"
        );
        self.acts.clear();
        out.push_str("<div class=\"body\">");
        if self.info.kind != "time" {
            out.push_str("<div>");
            self.grid(&mut out);
            out.push_str("</div>");
        }
        if self.columns() > 0 {
            self.times(&mut out);
        }
        out.push_str("</div><div class=\"foot\">");
        let [today, clear] = self.info.words;
        self.button(&mut out, Act::Clear, "nav2", "button", clear, clear);
        if self.info.kind != "time" {
            let class = if self.open(self.today_cursor()) { "nav2" } else { "nav2 off" };
            self.button(&mut out, Act::Today, class, "button", today, today);
        }
        out.push_str("</div></div></body></html>");
        out
    }
}
