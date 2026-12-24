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
    /// What the picker says: the days of the week from Sunday, the day a week
    /// starts with there, and its two buttons.
    pub(super) weekdays: [&'static str; 7],
    pub(super) first_day: u8,
    pub(super) words: [&'static str; 2],
    /// What the button of a week field says in place of the first.
    pub(super) this_week: &'static str,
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
    weekdays: ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"],
    first_day: 0,
    words: ["Today", "Clear"],
    this_week: "This week",
};

/// English elsewhere.
const GB: Locale = Locale { order: [Day, Month, Year], meridiem: None, first_day: 1, ..US };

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
        weekdays: ["ne", "po", "út", "st", "čt", "pá", "so"],
        words: ["Dnes", "Vymazat"],
        this_week: "Tento týden",
        ..EUROPE
    }),
    ("da", Locale {
        separator: ".",
        clock: ".",
        placeholders: ["dd", "mm", "åååå"],
        week: ["Uge ", ", ", ""],
        weekdays: ["sø", "ma", "ti", "on", "to", "fr", "lø"],
        words: ["I dag", "Ryd"],
        this_week: "Denne uge",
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
        weekdays: ["So", "Mo", "Di", "Mi", "Do", "Fr", "Sa"],
        words: ["Heute", "Löschen"],
        this_week: "Diese Woche",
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
        weekdays: ["do", "lu", "ma", "mi", "ju", "vi", "sá"],
        words: ["Hoy", "Borrar"],
        this_week: "Esta semana",
        ..EUROPE
    }),
    ("fi", Locale {
        separator: ".",
        clock: ".",
        datetime: " klo ",
        placeholders: ["pp", "kk", "vvvv"],
        week: ["Viikko ", ", ", ""],
        weekdays: ["su", "ma", "ti", "ke", "to", "pe", "la"],
        words: ["Tänään", "Tyhjennä"],
        this_week: "Tämä viikko",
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
        weekdays: ["di", "lu", "ma", "me", "je", "ve", "sa"],
        words: ["Aujourd’hui", "Effacer"],
        this_week: "Cette semaine",
        ..EUROPE
    }),
    ("hu", Locale {
        separator: ". ",
        date_end: ".",
        placeholders: ["nn", "hh", "éééé"],
        week: ["", ". hét, ", ""],
        week_year_first: false,
        weekdays: ["V", "H", "K", "Sze", "Cs", "P", "Szo"],
        words: ["Ma", "Törlés"],
        this_week: "Ez a hét",
        ..YMD
    }),
    ("it", Locale {
        placeholders: ["gg", "mm", "aaaa"],
        week: ["Settimana ", ", ", ""],
        months: Some([
            "gennaio", "febbraio", "marzo", "aprile", "maggio", "giugno", "luglio", "agosto",
            "settembre", "ottobre", "novembre", "dicembre",
        ]),
        weekdays: ["do", "lu", "ma", "me", "gi", "ve", "sa"],
        words: ["Oggi", "Cancella"],
        this_week: "Questa settimana",
        ..EUROPE
    }),
    ("ja", Locale {
        placeholders: ["日", "月", "年 "],
        week: ["", "年第", "週"],
        month: ["", "年", "月"],
        weekdays: ["日", "月", "火", "水", "木", "金", "土"],
        first_day: 0,
        words: ["今日", "削除"],
        this_week: "今週",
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
        weekdays: ["일", "월", "화", "수", "목", "금", "토"],
        first_day: 0,
        words: ["오늘", "삭제"],
        this_week: "이번 주",
        ..YMD
    }),
    ("lt", Locale {
        this_week: "Šią savaitę",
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
        weekdays: ["zo", "ma", "di", "wo", "do", "vr", "za"],
        words: ["Vandaag", "Wissen"],
        this_week: "Deze week",
        ..EUROPE
    }),
    ("pl", Locale {
        separator: ".",
        placeholders: ["dd", "mm", "rrrr"],
        week: ["Tydzień ", ", ", ""],
        weekdays: ["nd", "pn", "wt", "śr", "cz", "pt", "so"],
        words: ["Dzisiaj", "Wyczyść"],
        this_week: "W tym tygodniu",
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
        weekdays: ["do", "2ª", "3ª", "4ª", "5ª", "6ª", "sá"],
        first_day: 0,
        words: ["Hoje", "Limpar"],
        this_week: "Esta semana",
        ..EUROPE
    }),
    ("ru", Locale {
        separator: ".",
        placeholders: ["дд", "мм", "гггг"],
        week: ["Неделя ", ", ", ""],
        month: ["", " ", " г."],
        weekdays: ["вс", "пн", "вт", "ср", "чт", "пт", "сб"],
        words: ["Сегодня", "Удалить"],
        this_week: "Эта неделя",
        ..EUROPE
    }),
    ("sv", Locale {
        separator: "-",
        placeholders: ["dd", "mm", "åååå"],
        week: ["Vecka ", " ", ""],
        week_year_first: false,
        weekdays: ["sö", "må", "ti", "on", "to", "fr", "lö"],
        words: ["Idag", "Rensa"],
        this_week: "Den här veckan",
        ..YMD
    }),
    ("tr", Locale {
        separator: ".",
        datetime: " ",
        placeholders: ["gg", "aa", "yyyy"],
        week: ["", ". hafta, ", ""],
        weekdays: ["Pa", "Pt", "Sa", "Ça", "Pe", "Cu", "Ct"],
        words: ["Bugün", "Temizle"],
        this_week: "Bu hafta",
        ..EUROPE
    }),
    ("zh", Locale {
        placeholders: ["日", "月", "年 "],
        week: ["", " 年第 ", " 周"],
        month: ["", "年", "月"],
        weekdays: ["日", "一", "二", "三", "四", "五", "六"],
        words: ["今天", "清除"],
        this_week: "本周",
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
