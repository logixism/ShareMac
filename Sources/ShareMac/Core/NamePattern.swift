import CoreGraphics
import Foundation
import SystemConfiguration

/// ShareX-style name patterns: `%y-%mo-%d %t` becomes `2026-12-17 Inbox`.
enum NamePattern {
    static let defaultFileName = "ShareMac %y-%mo-%d at %h.%mi.%s"

    /// Everything a pattern can refer to.
    struct Values {
        var context = CaptureContext()
        var pixelSize = CGSize.zero
        var date = Date()
        /// Value of `%i`.
        var index = 1
    }

    struct Token: Identifiable {
        let code: String
        let help: String
        /// Accepts a `{n}` suffix that repeats it.
        var repeats = false
        fileprivate let value: (Resolved) -> String
        var id: String { code }
    }

    fileprivate struct Resolved {
        let values: Values
        let parts: DateComponents
        /// ShareX rule: `%h` is a 12-hour value when the pattern also has `%pm`.
        let twelveHour: Bool
    }

    /// The codes ShareX uses, in the order they are listed for the user.
    static let tokens: [Token] = [
        Token(code: "%t", help: "Window title") { $0.values.context.windowTitle },
        Token(code: "%pn", help: "App name") { $0.values.context.appName },
        Token(code: "%y", help: "Year") { String($0.parts.year ?? 0) },
        Token(code: "%yy", help: "Year, two digits") { pad(($0.parts.year ?? 0) % 100) },
        Token(code: "%mo", help: "Month") { pad($0.parts.month ?? 0) },
        Token(code: "%mon", help: "Month name") { $0.values.date.formatted(Date.FormatStyle(locale: .current).month(.wide)) },
        Token(code: "%mon2", help: "Month name in English") { $0.values.date.formatted(Date.FormatStyle(locale: english).month(.wide)) },
        Token(code: "%d", help: "Day") { pad($0.parts.day ?? 0) },
        Token(code: "%w", help: "Weekday") { $0.values.date.formatted(Date.FormatStyle(locale: .current).weekday(.wide)) },
        Token(code: "%w2", help: "Weekday in English") { $0.values.date.formatted(Date.FormatStyle(locale: english).weekday(.wide)) },
        Token(code: "%wy", help: "Week of the year") { String($0.parts.weekOfYear ?? 0) },
        Token(code: "%h", help: "Hour (12-hour when %pm is used)") {
            let hour = $0.parts.hour ?? 0
            return pad($0.twelveHour ? (hour % 12 == 0 ? 12 : hour % 12) : hour)
        },
        Token(code: "%mi", help: "Minute") { pad($0.parts.minute ?? 0) },
        Token(code: "%s", help: "Second") { pad($0.parts.second ?? 0) },
        Token(code: "%ms", help: "Millisecond") { String(($0.parts.nanosecond ?? 0) / 1_000_000) },
        Token(code: "%pm", help: "AM or PM") { ($0.parts.hour ?? 0) >= 12 ? "PM" : "AM" },
        Token(code: "%unix", help: "Unix timestamp") { String(Int($0.values.date.timeIntervalSince1970)) },
        Token(code: "%i", help: "Counter, one higher for every file") { String($0.values.index) },
        Token(code: "%rn", help: "Random digit (%rn{4} for four)", repeats: true) { _ in random(from: "0123456789") },
        Token(code: "%ra", help: "Random letter or digit (%ra{8} for eight)", repeats: true) { _ in
            random(from: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789")
        },
        Token(code: "%rx", help: "Random hex digit (%rx{6} for six)", repeats: true) { _ in random(from: "0123456789abcdef") },
        Token(code: "%guid", help: "Random UUID") { _ in UUID().uuidString.lowercased() },
        Token(code: "%width", help: "Width in pixels") { String(Int($0.values.pixelSize.width)) },
        Token(code: "%height", help: "Height in pixels") { String(Int($0.values.pixelSize.height)) },
        Token(code: "%un", help: "User name") { _ in NSUserName() },
        Token(code: "%cn", help: "Computer name") { _ in SCDynamicStoreCopyComputerName(nil, nil) as String? ?? "" },
    ]

    /// `%mon2` has to win over `%mon` and `%mo`, `%width` over `%w`, and so on.
    private static let longestFirst = tokens.sorted { $0.code.count > $1.code.count }
    private static let english = Locale(identifier: "en_US_POSIX")
    private static let maxRepeat = 64
    private static let maxNameBytes = 200

    static func expand(_ pattern: String, _ values: Values) -> String {
        let parts = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute, .second, .nanosecond, .weekOfYear],
                                                    from: values.date)
        let resolved = Resolved(values: values, parts: parts, twelveHour: pattern.contains("%pm"))
        var out = ""
        var rest = Substring(pattern)
        while let percent = rest.firstIndex(of: "%") {
            out += rest[..<percent]
            rest = rest[percent...]
            guard let token = longestFirst.first(where: { rest.hasPrefix($0.code) }) else {
                out.append("%")
                rest = rest.dropFirst()
                continue
            }
            rest = rest.dropFirst(token.code.count)
            var count = 1
            if token.repeats, rest.first == "{", let close = rest.firstIndex(of: "}"),
               let n = Int(rest[rest.index(after: rest.startIndex)..<close]), n > 0 {
                count = min(n, maxRepeat)
                rest = rest[rest.index(after: close)...]
            }
            for _ in 0..<count { out += token.value(resolved) }
        }
        return out + rest
    }

    /// A file name without extension. Falls back to the default pattern when `pattern` yields nothing usable.
    static func fileName(_ pattern: String, _ values: Values) -> String {
        let name = sanitized(expand(pattern, values))
        return name.isEmpty ? sanitized(expand(defaultFileName, values)) : name
    }

    /// The subfolders and the file name (no extension) that a pattern like `%y-%mo/%pn %t` stands for.
    static func path(_ pattern: String, _ values: Values) -> (folders: [String], name: String) {
        guard let slash = pattern.lastIndex(of: "/") else { return ([], fileName(pattern, values)) }
        return (folders(String(pattern[..<slash]), values), fileName(String(pattern[pattern.index(after: slash)...]), values))
    }

    /// Folder names from a pattern like `%y/%mo`. Only slashes typed in the pattern add a level,
    /// never one that comes from a window title.
    static func folders(_ pattern: String, _ values: Values) -> [String] {
        pattern.split(separator: "/").map { sanitized(expand(String($0), values)) }.filter { !$0.isEmpty }
    }

    /// True when `pattern` consumes a counter value.
    static func usesIndex(_ pattern: String) -> Bool { pattern.contains("%i") }

    /// Makes `name` safe as one path component: no separators or control characters, not hidden, not too long.
    static func sanitized(_ name: String) -> String {
        var s = name.components(separatedBy: illegal).joined(separator: "-").trimmingCharacters(in: .whitespaces)
        while s.hasPrefix(".") { s.removeFirst() }
        while s.utf8.count > maxNameBytes { s.removeLast() }
        return s.trimmingCharacters(in: .whitespaces)
    }

    private static let illegal = CharacterSet(charactersIn: "/:").union(.controlCharacters).union(.newlines)

    private static func pad(_ value: Int) -> String { value < 10 ? "0\(value)" : String(value) }

    private static func random(from alphabet: String) -> String { String(alphabet.randomElement() ?? "0") }
}
