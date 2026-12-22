//! ShareX-style name patterns: `%y-%mo-%d %t` becomes `2026-12-17 Inbox`.

use std::time::{SystemTime, UNIX_EPOCH};

use objc2::rc::Retained;
use objc2_foundation::{
    NSCalendar, NSCalendarUnit, NSCharacterSet, NSDate, NSDateComponents, NSDateFormatter, NSLocale, NSString,
    NSUserName, ns_string,
};
use objc2_system_configuration::SCDynamicStore;
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

use super::context::CaptureContext;
use crate::platform::CGSize;

pub const DEFAULT_FILE_NAME: &str = "ShareMac %y-%mo-%d at %h.%mi.%s";

const MAX_REPEAT: usize = 64;
const MAX_NAME_BYTES: usize = 200;

/// Everything a pattern can refer to.
#[derive(Clone, Debug)]
pub struct Values {
    pub context: CaptureContext,
    pub pixel_size: CGSize,
    /// Seconds since 1970.
    pub date: f64,
    /// Value of `%i`.
    pub index: i64,
}

impl Values {
    /// Values for a capture taken now.
    pub fn now(context: CaptureContext, pixel_size: CGSize, index: i64) -> Self {
        let date = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64();
        Values { context, pixel_size, date, index }
    }
}

pub struct Token {
    pub code: &'static str,
    pub help: &'static str,
    /// Accepts a `{n}` suffix that repeats it.
    pub repeats: bool,
}

const fn token(code: &'static str, help: &'static str) -> Token {
    Token { code, help, repeats: false }
}

const fn repeating(code: &'static str, help: &'static str) -> Token {
    Token { code, help, repeats: true }
}

/// The codes ShareX uses, in the order they are listed for the user.
pub static TOKENS: [Token; 26] = [
    token("%t", "Window title"),
    token("%pn", "App name"),
    token("%y", "Year"),
    token("%yy", "Year, two digits"),
    token("%mo", "Month"),
    token("%mon", "Month name"),
    token("%mon2", "Month name in English"),
    token("%d", "Day"),
    token("%w", "Weekday"),
    token("%w2", "Weekday in English"),
    token("%wy", "Week of the year"),
    token("%h", "Hour (12-hour when %pm is used)"),
    token("%mi", "Minute"),
    token("%s", "Second"),
    token("%ms", "Millisecond"),
    token("%pm", "AM or PM"),
    token("%unix", "Unix timestamp"),
    token("%i", "Counter, one higher for every file"),
    repeating("%rn", "Random digit (%rn{4} for four)"),
    repeating("%ra", "Random letter or digit (%ra{8} for eight)"),
    repeating("%rx", "Random hex digit (%rx{6} for six)"),
    token("%guid", "Random UUID"),
    token("%width", "Width in pixels"),
    token("%height", "Height in pixels"),
    token("%un", "User name"),
    token("%cn", "Computer name"),
];

/// A pattern's values with the date taken apart.
struct Resolved<'a> {
    values: &'a Values,
    calendar: Retained<NSCalendar>,
    date: Retained<NSDate>,
    parts: Retained<NSDateComponents>,
    /// ShareX rule: `%h` is a 12-hour value when the pattern also has `%pm`.
    twelve_hour: bool,
}

impl<'a> Resolved<'a> {
    fn new(pattern: &str, values: &'a Values) -> Self {
        let calendar = NSCalendar::currentCalendar();
        let date = NSDate::dateWithTimeIntervalSince1970(values.date);
        let units = NSCalendarUnit::Year
            | NSCalendarUnit::Month
            | NSCalendarUnit::Day
            | NSCalendarUnit::Hour
            | NSCalendarUnit::Minute
            | NSCalendarUnit::Second
            | NSCalendarUnit::Nanosecond
            | NSCalendarUnit::WeekOfYear;
        let parts = calendar.components_fromDate(units, &date);
        Resolved { values, calendar, date, parts, twelve_hour: pattern.contains("%pm") }
    }

    fn value(&self, code: &str) -> String {
        let (values, parts) = (self.values, &self.parts);
        match code {
            "%t" => values.context.window_title.clone(),
            "%pn" => values.context.app_name.clone(),
            "%y" => parts.year().to_string(),
            "%yy" => pad(parts.year() % 100),
            "%mo" => pad(parts.month()),
            "%mon" => self.month_name(),
            "%mon2" => self.date_name(ns_string!("LLLL"), &english()),
            "%d" => pad(parts.day()),
            "%w" => self.date_name(ns_string!("cccc"), &NSLocale::currentLocale()),
            "%w2" => self.date_name(ns_string!("cccc"), &english()),
            "%wy" => parts.weekOfYear().to_string(),
            "%h" if self.twelve_hour => pad((parts.hour() + 11) % 12 + 1),
            "%h" => pad(parts.hour()),
            "%mi" => pad(parts.minute()),
            "%s" => pad(parts.second()),
            "%ms" => (parts.nanosecond() / 1_000_000).to_string(),
            "%pm" if parts.hour() >= 12 => "PM".to_owned(),
            "%pm" => "AM".to_owned(),
            "%unix" => (values.date as i64).to_string(),
            "%i" => values.index.to_string(),
            "%rn" => random(b"0123456789"),
            "%ra" => random(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"),
            "%rx" => random(b"0123456789abcdef"),
            "%guid" => Uuid::new_v4().to_string(),
            "%width" => (values.pixel_size.width as i64).to_string(),
            "%height" => (values.pixel_size.height as i64).to_string(),
            "%un" => NSUserName().to_string(),
            "%cn" => computer_name(),
            _ => unreachable!("{code} is not in TOKENS"),
        }
    }

    /// The month as the current locale writes it on its own; a few use something else than its plain name.
    fn month_name(&self) -> String {
        let formatter = NSDateFormatter::new();
        formatter.setLocale(Some(&NSLocale::currentLocale()));
        formatter.setCalendar(Some(&self.calendar));
        formatter.setLocalizedDateFormatFromTemplate(ns_string!("MMMM"));
        formatter.stringFromDate(&self.date).to_string()
    }

    /// The name of the month or weekday, as it is written on its own.
    fn date_name(&self, format: &NSString, locale: &NSLocale) -> String {
        let formatter = NSDateFormatter::new();
        formatter.setLocale(Some(locale));
        formatter.setCalendar(Some(&self.calendar));
        formatter.setDateFormat(Some(format));
        formatter.stringFromDate(&self.date).to_string()
    }
}

fn english() -> Retained<NSLocale> {
    NSLocale::localeWithLocaleIdentifier(ns_string!("en_US_POSIX"))
}

fn computer_name() -> String {
    // SAFETY: both arguments are optional: no store session, and the encoding is not wanted.
    let name = unsafe { SCDynamicStore::computer_name(None, std::ptr::null_mut()) };
    name.map(|name| name.to_string()).unwrap_or_default()
}

fn pad(value: isize) -> String {
    format!("{value:02}")
}

fn random(alphabet: &[u8]) -> String {
    // SAFETY: plain C function without preconditions.
    let index = unsafe { libc::arc4random_uniform(alphabet.len() as u32) };
    char::from(alphabet[index as usize]).to_string()
}

/// Space, tab and the other characters that leave a gap within a line, as `NSCharacterSet.whitespaceCharacterSet` has
/// them.
pub(super) fn is_blank(c: char) -> bool {
    c == '\u{200B}' || c.is_whitespace() && !matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// Makes `name` safe as one path component: no separators or control characters, not hidden, not too long.
fn sanitized(name: &str) -> String {
    let control = NSCharacterSet::controlCharacterSet();
    let is_illegal = |c: char| {
        matches!(c, '/' | ':' | '\u{2028}' | '\u{2029}')
            || c.is_control()
            || !c.is_ascii() && control.longCharacterIsMember(c.into())
    };
    let safe: String = name.chars().map(|c| if is_illegal(c) { '-' } else { c }).collect();
    let visible = safe.trim_matches(is_blank).trim_start_matches('.');
    let mut end = visible.len();
    let mut characters = visible.grapheme_indices(true);
    while end > MAX_NAME_BYTES
        && let Some((start, _)) = characters.next_back()
    {
        end = start;
    }
    visible[..end].trim_matches(is_blank).to_owned()
}

pub fn expand(pattern: &str, values: &Values) -> String {
    if !pattern.contains('%') {
        return pattern.to_owned();
    }
    let resolved = Resolved::new(pattern, values);
    let mut out = String::with_capacity(pattern.len());
    let mut rest = pattern;
    while let Some(percent) = rest.find('%') {
        out.push_str(&rest[..percent]);
        rest = &rest[percent..];
        // `%mon2` has to win over `%mon` and `%mo`, `%width` over `%w`, and so on.
        let longest = TOKENS.iter().filter(|token| rest.starts_with(token.code)).max_by_key(|token| token.code.len());
        let Some(token) = longest else {
            out.push('%');
            rest = &rest[1..];
            continue;
        };
        rest = &rest[token.code.len()..];
        let mut count = 1;
        if token.repeats
            && let Some((digits, tail)) = rest.strip_prefix('{').and_then(|braced| braced.split_once('}'))
            && let Ok(n) = digits.parse::<isize>()
            && n > 0
        {
            count = MAX_REPEAT.min(n as usize);
            rest = tail;
        }
        for _ in 0..count {
            out.push_str(&resolved.value(token.code));
        }
    }
    out.push_str(rest);
    out
}

/// A file name without extension. Falls back to the default pattern when `pattern` yields nothing usable.
pub fn file_name(pattern: &str, values: &Values) -> String {
    let name = sanitized(&expand(pattern, values));
    if name.is_empty() { sanitized(&expand(DEFAULT_FILE_NAME, values)) } else { name }
}

/// The subfolders and the file name (no extension) that a pattern like `%y-%mo/%pn %t` stands for.
pub fn path(pattern: &str, values: &Values) -> (Vec<String>, String) {
    match pattern.rsplit_once('/') {
        Some((parents, name)) => (folders(parents, values), file_name(name, values)),
        None => (Vec::new(), file_name(pattern, values)),
    }
}

/// Folder names from a pattern like `%y/%mo`. Only slashes typed in the pattern add a level, never one that comes
/// from a window title.
pub fn folders(pattern: &str, values: &Values) -> Vec<String> {
    pattern.split('/').map(|level| sanitized(&expand(level, values))).filter(|name| !name.is_empty()).collect()
}

/// True when `pattern` consumes a counter value.
pub fn uses_index(pattern: &str) -> bool {
    pattern.contains("%i")
}
