//! ShareX's name-pattern codes (`%y`, `%unix`, `%rn{4}`, ...), which ShareX also expands in parameter, header,
//! argument and body data values. Codes that need state or resources of the Windows app fail.

use objc2::rc::Retained;
use objc2_foundation::{
    NSCalendar, NSCalendarIdentifierGregorian, NSCalendarUnit, NSDate, NSLocale, NSProcessInfo, NSUserName, ns_string,
};
use uuid::Uuid;

use super::syntax::{ends_character, random_index, split_once};
use crate::error::UploadError;

#[derive(Clone, Copy)]
enum Code {
    /// The size of an image; no image is being named here, and ShareX yields nothing as well.
    ImageSize,
    MonthNameEnglish,
    MonthName,
    ShortYear,
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Millisecond,
    WeekOfYear,
    WeekdayEnglish,
    Weekday,
    Period,
    Unix,
    UserName,
    HostName,
    Newline,
    Guid,
    UpperGuid,
}

/// Longer codes precede the codes they start with.
const CODES: [(&str, Code); 23] = [
    ("%width", Code::ImageSize),
    ("%height", Code::ImageSize),
    ("%mon2", Code::MonthNameEnglish),
    ("%mon", Code::MonthName),
    ("%yy", Code::ShortYear),
    ("%y", Code::Year),
    ("%mo", Code::Month),
    ("%d", Code::Day),
    ("%h", Code::Hour),
    ("%mi", Code::Minute),
    ("%s", Code::Second),
    ("%ms", Code::Millisecond),
    ("%wy", Code::WeekOfYear),
    ("%w2", Code::WeekdayEnglish),
    ("%w", Code::Weekday),
    ("%pm", Code::Period),
    ("%unix", Code::Unix),
    ("%un", Code::UserName),
    ("%uln", Code::HostName),
    ("%cn", Code::HostName),
    ("%n", Code::Newline),
    ("%guid", Code::Guid),
    ("%GUID", Code::UpperGuid),
];

const RANDOM_ALPHABETS: [(&str, &[u8]); 5] = [
    ("%rna", b"23456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz"),
    ("%rn", b"0123456789"),
    ("%ra", b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"),
    ("%rx", b"0123456789abcdef"),
    ("%rX", b"0123456789ABCDEF"),
];

/// Auto-increment counters, word lists and emoji tables live in the ShareX application.
const UNSUPPORTED: [&str; 4] = ["%radjective", "%ranimal", "%remoji", "%i"];

/// With `keeping_escapes`, `\\` and `\%` pass through untouched for the syntax parser to resolve.
pub fn expand(text: &str, keeping_escapes: bool) -> Result<String, UploadError> {
    /// Far more than any token needs; an imported file could ask for enough to fill the memory.
    const MAX_REPEAT: i64 = 4096;
    if !text.contains('%') {
        return Ok(text.to_owned());
    }
    let now = NSDate::now();
    let twelve_hour = text.contains("%pm");
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c == '%' || (keeping_escapes && c == '\\')) {
        output.push_str(&rest[..start]);
        rest = &rest[start..];
        if rest.starts_with('\\') {
            let escape = ["\\\\", "\\%"].iter().any(|escape| strip_code(rest, escape).is_some());
            let (kept, tail) = rest.split_at(if escape { 2 } else { 1 });
            output.push_str(kept);
            rest = tail;
        } else if let Some(code) = UNSUPPORTED.iter().find(|code| strip_code(rest, code).is_some()) {
            return Err(UploadError::UnsupportedFunction((*code).to_owned()));
        } else if let Some((tail, alphabet)) = match_code(rest, &RANDOM_ALPHABETS) {
            rest = tail;
            let mut count = 1;
            // "%rn{6}" repeats the code.
            if let Some((digits, tail)) = rest.strip_prefix('{').and_then(|repeat| split_once(repeat, "}")) {
                count = digits.parse::<i64>().unwrap_or(0);
                rest = tail;
            }
            if count > MAX_REPEAT {
                return Err(UploadError::Syntax(format!("A random code cannot repeat {count} times.")));
            }
            for _ in 0..count {
                output.push(char::from(alphabet[random_index(alphabet.len())]));
            }
        } else if let Some((tail, code)) = match_code(rest, &CODES) {
            output.push_str(&value(code, &now, twelve_hour));
            rest = tail;
        } else {
            output.push('%');
            rest = &rest[1..];
        }
    }
    output.push_str(rest);
    Ok(output)
}

/// The text after the first code in `table` that `text` starts with, and what the code stands for.
fn match_code<'a, T: Copy>(text: &'a str, table: &[(&str, T)]) -> Option<(&'a str, T)> {
    table.iter().find_map(|(code, meaning)| Some((strip_code(text, code)?, *meaning)))
}

fn strip_code<'a>(text: &'a str, code: &str) -> Option<&'a str> {
    text.strip_prefix(code).filter(|_| ends_character(text, code.len()))
}

fn value(code: Code, date: &NSDate, twelve_hour: bool) -> String {
    let calendar = gregorian(matches!(code, Code::MonthNameEnglish | Code::WeekdayEnglish));
    let part = |unit| calendar.component_fromDate(unit, date);
    match code {
        Code::ImageSize => String::new(),
        Code::MonthNameEnglish | Code::MonthName => {
            calendar.standaloneMonthSymbols().objectAtIndex(part(NSCalendarUnit::Month) as usize - 1).to_string()
        }
        Code::ShortYear => format!("{:02}", part(NSCalendarUnit::Year) % 100),
        Code::Year => part(NSCalendarUnit::Year).to_string(),
        Code::Month => format!("{:02}", part(NSCalendarUnit::Month)),
        Code::Day => format!("{:02}", part(NSCalendarUnit::Day)),
        Code::Hour => match part(NSCalendarUnit::Hour) {
            0 if twelve_hour => "12".to_owned(),
            hour if twelve_hour && hour > 12 => format!("{:02}", hour - 12),
            hour => format!("{hour:02}"),
        },
        Code::Minute => format!("{:02}", part(NSCalendarUnit::Minute)),
        Code::Second => format!("{:02}", part(NSCalendarUnit::Second)),
        Code::Millisecond => format!("{:03}", part(NSCalendarUnit::Nanosecond) / 1_000_000),
        Code::WeekOfYear => part(NSCalendarUnit::WeekOfYear).to_string(),
        Code::WeekdayEnglish | Code::Weekday => {
            calendar.standaloneWeekdaySymbols().objectAtIndex(part(NSCalendarUnit::Weekday) as usize - 1).to_string()
        }
        Code::Period if part(NSCalendarUnit::Hour) >= 12 => "PM".to_owned(),
        Code::Period => "AM".to_owned(),
        Code::Unix => (date.timeIntervalSince1970() as i64).to_string(),
        Code::UserName => NSUserName().to_string(),
        Code::HostName => NSProcessInfo::processInfo().hostName().to_string(),
        Code::Newline => "\n".to_owned(),
        Code::Guid => Uuid::new_v4().to_string(),
        Code::UpperGuid => Uuid::new_v4().to_string().to_ascii_uppercase(),
    }
}

/// The Gregorian calendar, with English or the user's month and weekday names.
fn gregorian(english: bool) -> Retained<NSCalendar> {
    // SAFETY: the constant is valid for the life of the process.
    let identifier = unsafe { NSCalendarIdentifierGregorian };
    let calendar = NSCalendar::calendarWithIdentifier(identifier).expect("Foundation has a Gregorian calendar");
    let locale = if english {
        NSLocale::localeWithLocaleIdentifier(ns_string!("en_US_POSIX"))
    } else {
        NSLocale::currentLocale()
    };
    calendar.setLocale(Some(&locale));
    calendar
}
