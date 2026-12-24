//! How a language writes dates and times in fields, as Chromium does.

use super::Part;
use Part::{Day, Month, Year};

pub(crate) struct Locale {
    pub(super) order: [Part; 3],
    pub(super) separator: &'static str,
    /// What follows a date.
    pub(super) date_end: &'static str,
    /// What stands between a date and a time.
    pub(super) datetime: &'static str,
    /// What stands between hours and minutes.
    pub(super) clock: &'static str,
    /// The halves of the day, of a clock of 12 hours.
    pub(super) meridiem: Option<[&'static str; 2]>,
    pub(super) meridiem_first: bool,
    /// Day, month and year of an empty field.
    pub(super) placeholders: [&'static str; 3],
    /// What stands before, between and after the segments of a week.
    pub(super) week: [&'static str; 3],
    pub(super) week_year_first: bool,
    /// The same of a month.
    pub(super) month: [&'static str; 3],
    /// None shows the month of a month field as a number.
    pub(super) months: Option<[&'static str; 12]>,
}

const US: Locale = Locale {
    order: [Month, Day, Year],
    separator: "/",
    date_end: "",
    datetime: ", ",
    clock: ":",
    meridiem: Some(["AM", "PM"]),
    meridiem_first: false,
    placeholders: ["dd", "mm", "yyyy"],
    week: ["Week ", ", ", ""],
    week_year_first: false,
    month: ["", " ", ""],
    months: Some([
        "January", "February", "March", "April", "May", "June", "July", "August", "September",
        "October", "November", "December",
    ]),
};

/// English elsewhere.
const GB: Locale = Locale { order: [Day, Month, Year], meridiem: None, ..US };

/// Day first and 24 hours.
const EUROPE: Locale = Locale { months: None, ..GB };

const YMD: Locale = Locale {
    order: [Year, Month, Day],
    datetime: " ",
    week_year_first: true,
    ..EUROPE
};

static LOCALES: &[(&str, Locale)] = &[
    ("cs", Locale {
        separator: ".",
        datetime: " ",
        placeholders: ["dd", "mm", "rrrr"],
        week: ["", ". týden, ", ""],
        ..EUROPE
    }),
    ("da", Locale {
        separator: ".",
        clock: ".",
        placeholders: ["dd", "mm", "åååå"],
        week: ["Uge ", ", ", ""],
        ..EUROPE
    }),
    ("de", Locale {
        separator: ".",
        placeholders: ["tt", "mm", "jjjj"],
        week: ["Woche ", ", ", ""],
        months: Some([
            "Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September",
            "Oktober", "November", "Dezember",
        ]),
        ..EUROPE
    }),
    ("en", GB),
    ("es", Locale {
        placeholders: ["dd", "mm", "aaaa"],
        week: ["Semana ", ", ", ""],
        month: ["", " de ", ""],
        months: Some([
            "enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto",
            "septiembre", "octubre", "noviembre", "diciembre",
        ]),
        ..EUROPE
    }),
    ("fi", Locale {
        separator: ".",
        clock: ".",
        datetime: " klo ",
        placeholders: ["pp", "kk", "vvvv"],
        week: ["Viikko ", ", ", ""],
        ..EUROPE
    }),
    ("fr", Locale {
        datetime: " ",
        placeholders: ["jj", "mm", "aaaa"],
        week: ["Semaine ", ", ", ""],
        months: Some([
            "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août",
            "septembre", "octobre", "novembre", "décembre",
        ]),
        ..EUROPE
    }),
    ("hu", Locale {
        separator: ". ",
        date_end: ".",
        placeholders: ["nn", "hh", "éééé"],
        week: ["", ". hét, ", ""],
        week_year_first: false,
        ..YMD
    }),
    ("it", Locale {
        placeholders: ["gg", "mm", "aaaa"],
        week: ["Settimana ", ", ", ""],
        months: Some([
            "gennaio", "febbraio", "marzo", "aprile", "maggio", "giugno", "luglio", "agosto",
            "settembre", "ottobre", "novembre", "dicembre",
        ]),
        ..EUROPE
    }),
    ("ja", Locale {
        placeholders: ["日", "月", "年 "],
        week: ["", "年第", "週"],
        month: ["", "年", "月"],
        ..YMD
    }),
    ("ko", Locale {
        separator: ". ",
        date_end: ".",
        meridiem: Some(["오전", "오후"]),
        meridiem_first: true,
        placeholders: ["일", "월", "연도"],
        week: ["", "년 ", "번째 주"],
        month: ["", "년 ", "월"],
        ..YMD
    }),
    ("lt", Locale {
        separator: "-",
        placeholders: ["dd", "mm", "mmmm"],
        week: ["", " m. ", " sav."],
        ..YMD
    }),
    ("nl", Locale {
        separator: "-",
        placeholders: ["dd", "mm", "jjjj"],
        months: Some([
            "januari", "februari", "maart", "april", "mei", "juni", "juli", "augustus",
            "september", "oktober", "november", "december",
        ]),
        ..EUROPE
    }),
    ("pl", Locale {
        separator: ".",
        placeholders: ["dd", "mm", "rrrr"],
        week: ["Tydzień ", ", ", ""],
        ..EUROPE
    }),
    ("pt", Locale {
        placeholders: ["dd", "mm", "aaaa"],
        week: ["Semana ", ", ", ""],
        month: ["", " de ", ""],
        months: Some([
            "janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto",
            "setembro", "outubro", "novembro", "dezembro",
        ]),
        ..EUROPE
    }),
    ("ru", Locale {
        separator: ".",
        placeholders: ["дд", "мм", "гггг"],
        week: ["Неделя ", ", ", ""],
        month: ["", " ", " г."],
        ..EUROPE
    }),
    ("sv", Locale {
        separator: "-",
        placeholders: ["dd", "mm", "åååå"],
        week: ["Vecka ", " ", ""],
        week_year_first: false,
        ..YMD
    }),
    ("tr", Locale {
        separator: ".",
        datetime: " ",
        placeholders: ["gg", "aa", "yyyy"],
        week: ["", ". hafta, ", ""],
        ..EUROPE
    }),
    ("zh", Locale {
        placeholders: ["日", "月", "年 "],
        week: ["", " 年第 ", " 周"],
        month: ["", "年", "月"],
        ..YMD
    }),
];

/// The locale of a tag such as `de-DE` or `pt_BR.UTF-8`; American English for
/// what is not known.
pub(super) fn of(tag: &str) -> &'static Locale {
    static AMERICAN: Locale = US;
    let tag = tag.split(['.', '@', ':']).next().unwrap_or_default();
    let mut parts = tag.split(['-', '_']);
    let language = parts.next().unwrap_or_default().to_ascii_lowercase();
    if language == "en" && parts.next().is_none_or(|r| r.eq_ignore_ascii_case("US")) {
        return &AMERICAN;
    }
    let found = LOCALES.iter().find(|l| l.0 == language);
    found.map_or(&AMERICAN, |l| &l.1)
}
