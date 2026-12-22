//! Checks the ported logic against reference results recorded from the original Swift app
//! (`tests/fixtures/golden.json`, `annotated.png`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use objc2::AnyThread;
use objc2_app_kit::NSEventModifierFlags;
use objc2_core_graphics::{
    CGBitmapContextGetBytesPerRow, CGBitmapContextGetData, CGContext, CGImage, CGInterpolationQuality,
};
use objc2_foundation::{
    NSCalendar, NSCalendarUnit, NSDate, NSDictionary, NSHTTPURLResponse, NSString, NSTimeZone, NSURL,
};
use serde_json::{Value, json};
use uuid::Uuid;

use sharemac::annotation::annotation::{Annotation, AnnotationTool, TextStyle, Typeface};
use sharemac::annotation::annotator::PALETTE;
use sharemac::annotation::{effects, render};
use sharemac::core::capture_tasks::{CaptureTasks, ClipboardContent, Workflow};
use sharemac::core::context::CaptureContext;
use sharemac::core::history::{HistoryItem, HistoryKind};
use sharemac::core::name_pattern::{self, TOKENS, Values};
use sharemac::core::prefs::LastRegion;
use sharemac::core::shortcut::{HotkeyAction, Shortcut};
use sharemac::core::{export, prefs::ImageFormat};
use sharemac::error::UploadError;
use sharemac::platform::geometry::{Vector, rect};
use sharemac::platform::graphics::{Color, bitmap_context, with_ns_context};
use sharemac::platform::{CGPoint, CGSize, Image};
use sharemac::upload::custom::{CustomUploader, Payload};
use sharemac::upload::destinations::{Selection, UploadDestination};
use sharemac::upload::name_codes;
use sharemac::upload::s3::S3Config;
use sharemac::upload::syntax::Syntax;
use sharemac::upload::types::{Body, Response, Source, UploadInput};

const DATE: f64 = 1_797_516_182.25;
const ID: Uuid = Uuid::from_u128(0x0F3A1B2C_1111_4222_8333_ABCDEFABCDEF);

static GOLDEN: LazyLock<Value> = LazyLock::new(|| {
    // SAFETY: runs once, before any test reads the time zone.
    unsafe { std::env::set_var("TZ", "UTC") };
    NSTimeZone::setDefaultTimeZone(&NSTimeZone::timeZoneWithName(&NSString::from_str("UTC")).unwrap());
    serde_json::from_slice(&std::fs::read(fixture("golden.json")).unwrap()).unwrap()
});

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn rows(key: &str) -> &'static [Value] {
    GOLDEN[key].as_array().unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

/// Equal as JSON, with every number compared as `f64`.
fn same_json(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_json(a, b)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(key, value)| b.get(key).is_some_and(|other| same_json(value, other)))
        }
        _ => a == b,
    }
}

/// `value` serialises to the JSON text recorded for it.
#[track_caller]
fn assert_json(value: &impl serde::Serialize, expected: &str) {
    let actual = serde_json::to_value(value).unwrap();
    let expected: Value = serde_json::from_str(expected).unwrap();
    assert!(same_json(&actual, &expected), "\n  actual {actual}\nexpected {expected}");
}

/// Collects every mismatch of a table, so one run shows them all.
#[derive(Default)]
struct Mismatches(Vec<String>);

impl Mismatches {
    fn check(&mut self, what: impl std::fmt::Display, actual: impl Into<Value>, expected: &Value) {
        let actual = actual.into();
        if !same_json(&actual, expected) {
            self.0.push(format!("{what}\n    actual {actual}\n  expected {expected}"));
        }
    }
}

impl Drop for Mismatches {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert!(self.0.is_empty(), "{} mismatches:\n{}", self.0.len(), self.0.join("\n"));
        }
    }
}

fn response(body: &str, status: isize, headers: &[(&str, &str)]) -> Response {
    let names: Vec<_> = headers.iter().map(|(name, _)| NSString::from_str(name)).collect();
    let values: Vec<_> = headers.iter().map(|(_, value)| NSString::from_str(value)).collect();
    let fields = NSDictionary::from_retained_objects(&names.iter().map(|name| &**name).collect::<Vec<_>>(), &values);
    let url = NSURL::URLWithString(&NSString::from_str("https://h.example/final?q=1")).unwrap();
    let http = NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
        NSHTTPURLResponse::alloc(),
        &url,
        status,
        None,
        Some(&fields),
    );
    Response::new(http.unwrap(), body.as_bytes().to_vec())
}

fn json_response() -> Response {
    response(text(&GOLDEN["jsonBody"]), 200, &[("Location", "https://loc/1"), ("X-Id", "77")])
}

fn outcome(result: Result<String, UploadError>) -> String {
    match result {
        Ok(value) => format!("ok:{value}"),
        Err(error) => format!("err:{error}"),
    }
}

#[test]
fn name_patterns() {
    let contexts = [
        CaptureContext { app_name: "Safari".into(), window_title: "Apple / Store: x\ny".into() },
        CaptureContext::default(),
    ];
    let mut mismatches = Mismatches::default();
    for row in rows("namePattern") {
        let pattern = text(&row["pattern"]);
        let context = contexts[row["ctx"].as_u64().unwrap() as usize].clone();
        let values = Values { context, pixel_size: CGSize::new(1920.0, 1080.0), date: DATE, index: 7 };
        let (folders, name) = name_pattern::path(pattern, &values);
        mismatches.check(format!("folders of {pattern:?}"), folders, &row["folders"]);
        if !pattern.contains("%rn") {
            mismatches.check(
                format!("expansion of {pattern:?}"),
                name_pattern::expand(pattern, &values),
                &row["expand"],
            );
            mismatches.check(format!("name of {pattern:?}"), name, &row["name"]);
        }
    }
}

#[test]
fn random_name_codes_have_the_requested_length() {
    LazyLock::force(&GOLDEN);
    let values = Values { context: CaptureContext::default(), pixel_size: CGSize::ZERO, date: DATE, index: 1 };
    let digits = name_pattern::expand("%rn{4}", &values);
    assert!(digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()), "{digits}");
    assert_eq!(name_pattern::expand("%rx{99}", &values).len(), 64);
}

#[test]
fn name_pattern_tokens() {
    let tokens: Vec<_> = TOKENS.iter().map(|token| json!([token.code, token.help])).collect();
    assert_eq!(Value::from(tokens), GOLDEN["tokens"]);
}

#[test]
fn default_workflows() {
    let mut mismatches = Mismatches::default();
    let workflows = Workflow::built_in();
    assert_eq!(workflows.len(), rows("workflowsDefault").len());
    for (workflow, row) in workflows.iter().zip(rows("workflowsDefault")) {
        let shortcut = workflow.shortcut;
        mismatches.check("action", serde_json::to_value(workflow.action).unwrap(), &row["action"]);
        mismatches.check("title", workflow.title(), &row["title"]);
        mismatches.check("display", shortcut.map_or("-".into(), |s| s.display()), &row["display"]);
        mismatches.check("carbon modifiers", shortcut.map_or(0, |s| s.carbon_modifiers()), &row["carbon"]);
        if let Some(shortcut) = shortcut {
            assert_json(&shortcut, text(&row["json"]));
        }
    }
}

#[test]
fn stored_settings_types() {
    let shortcut = Shortcut::new(20, NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
    let tasks = CaptureTasks {
        clipboard: ClipboardContent::FilePath,
        save: false,
        script: "x \"$1\"".into(),
        ..CaptureTasks::default()
    };
    let workflow = Workflow {
        id: ID,
        shortcut: Some(shortcut),
        tasks: Some(tasks),
        name: Some("My".into()),
        ..Workflow::new(HotkeyAction::RecordScreen)
    };
    assert_json(&workflow, text(&GOLDEN["workflow"]));
    assert_eq!(serde_json::from_str::<Workflow>(text(&GOLDEN["workflow"])).unwrap(), workflow);

    let minimal = Workflow { id: ID, ..Workflow::new(HotkeyAction::PickColor) };
    assert_json(&minimal, text(&GOLDEN["workflowMinimal"]));
    assert_eq!(serde_json::from_str::<Workflow>(text(&GOLDEN["workflowMinimal"])).unwrap(), minimal);

    let region = LastRegion { display_id: 5, rect: rect(1.5, 2.0, 300.0, 40.25) };
    assert_json(&region, text(&GOLDEN["lastRegion"]));
    assert_eq!(serde_json::from_str::<LastRegion>(text(&GOLDEN["lastRegion"])).unwrap(), region);

    let style = TextStyle { typeface: Typeface::Mono, outline: true, shadow: false };
    assert_json(&style, text(&GOLDEN["textStyle"]));

    let selection = Selection {
        image: Some(UploadDestination::S3 {}),
        file: Some(UploadDestination::Custom { _0: ID }),
        ..Selection::default()
    };
    assert_json(&selection, text(&GOLDEN["selection"]));
    assert_eq!(serde_json::from_str::<Selection>(text(&GOLDEN["selection"])).unwrap(), selection);
}

#[test]
fn stored_settings_tolerate_other_versions() {
    let tasks: CaptureTasks = serde_json::from_str(r#"{"clipboard":"hologram","save":null,"upload":true}"#).unwrap();
    assert_eq!(tasks, CaptureTasks { upload: true, ..CaptureTasks::default() });
    let workflow: Workflow = serde_json::from_str(r#"{"action":"recordScreen"}"#).unwrap();
    assert_eq!(workflow, Workflow { id: workflow.id, ..Workflow::new(HotkeyAction::RecordScreen) });
    assert!(serde_json::from_str::<Workflow>(r#"{"action":"timeTravel"}"#).is_err());
}

fn history_item() -> HistoryItem {
    HistoryItem {
        id: ID,
        date: DATE,
        path: "/tmp/a b.png".into(),
        kind: HistoryKind::Image,
        width: 10,
        height: 20,
        app_name: Some("Safari".into()),
        window_title: None,
        text: Some(
            "Hello wörld this is a long recognized line\nof text that keeps going beyond thirty characters".into(),
        ),
        remote_url: None,
        deletion_url: None,
    }
}

#[test]
fn history_items() {
    let mut item = history_item();
    assert_json(&[&item], text(&GOLDEN["history"]));
    let read: Vec<HistoryItem> = serde_json::from_str(text(&GOLDEN["history"])).unwrap();
    assert_eq!(read, [HistoryItem { date: DATE.floor(), ..item.clone() }]);

    let mut mismatches = Mismatches::default();
    for row in rows("historyMatch") {
        let query = text(&row[0]);
        let found = if item.matches(query) { "1" } else { "0" };
        let snippet = item.text_snippet(query).unwrap_or("-".into());
        mismatches.check(format!("search for {query:?}"), json!([query, found, snippet]), row);
    }
    item.path = String::new();
    let links = ["https://x.example/abc%20d.png", "https://x.example/", "https://x.example"];
    for (link, title) in links.into_iter().zip(rows("historyTitles")) {
        item.remote_url = Some(link.into());
        mismatches.check(format!("title of {link}"), item.title(), title);
    }
}

#[test]
fn history_reads_unknown_kinds_as_files() {
    let row = r#"{"id":"0F3A1B2C-1111-4222-8333-ABCDEFABCDEF","date":"2026-12-17T14:03:02Z","path":"","kind":"smell",
        "width":0,"height":0,"remoteURL":"https://x.example/a"}"#;
    let item: HistoryItem = serde_json::from_str(row).unwrap();
    assert_eq!((item.kind, item.date), (HistoryKind::File, DATE.floor()));
}

#[test]
fn s3_requests() {
    let mut mismatches = Mismatches::default();
    for row in rows("s3") {
        let config: S3Config = serde_json::from_str(text(&row["config"])).unwrap();
        assert_json(&config, text(&row["config"]));
        let what = format!("{} {}", config.endpoint, config.bucket);
        let signed = config.object_key("Shot (1)+ü.png").and_then(|key| Ok((config.object_url(&key)?, key)));
        match signed {
            Ok((url, key)) => {
                let headers = config.signed_headers(&url, "image/png", "abc123", "SECRET", DATE);
                mismatches.check(format!("{what} key"), key, &row["key"]);
                mismatches.check(format!("{what} url"), url.absoluteString().unwrap().to_string(), &row["url"]);
                mismatches.check(format!("{what} headers"), json!(headers), &row["headers"]);
            }
            Err(error) => mismatches.check(format!("{what} error"), error.to_string(), &row["error"]),
        }
    }
}

#[test]
fn uploader_syntax() {
    let json = json_response();
    let xml = response(text(&GOLDEN["xmlBody"]), 200, &[]);
    let mut mismatches = Mismatches::default();
    for row in rows("syntax") {
        let syntax = Syntax {
            file_name: "a b+ü.png",
            input: "https://x.y/?a=1&b",
            response: match text(&row["resp"]) {
                "json" => Some(&json),
                "xml" => Some(&xml),
                _ => None,
            },
            url_encodes: row["enc"] == "1",
        };
        let template = text(&row["text"]);
        mismatches.check(
            format!("{template} on {} (encoding {})", row["resp"], row["enc"]),
            outcome(syntax.evaluate(template)),
            &row["out"],
        );
    }
}

#[test]
fn uploader_name_codes() {
    LazyLock::force(&GOLDEN);
    let year = NSCalendar::currentCalendar().component_fromDate(NSCalendarUnit::Year, &NSDate::now());
    let mut mismatches = Mismatches::default();
    for row in rows("codes") {
        let template = text(&row[0]);
        // The only code in the table that depends on when it runs.
        let expected =
            if template == r"\%y" { text(&row[2]).replace("2026", &year.to_string()) } else { text(&row[2]).into() };
        mismatches.check(template, outcome(name_codes::expand(template, row[1] == "1")), &expected.into());
    }
}

#[test]
fn random_uploader_codes_have_a_limit() {
    assert_eq!(name_codes::expand("%rx{40}", true).unwrap().len(), 40);
    assert!(name_codes::expand("%rx{9999999999999}", true).is_err());
}

fn describe_request(uploader: &CustomUploader, input: &UploadInput) -> Result<BTreeMap<String, String>, UploadError> {
    let syntax = Syntax { file_name: &input.file_name, input: &input.input, response: None, url_encodes: false };
    let mut out = BTreeMap::new();
    out.insert("url".into(), uploader.make_url(&syntax)?.absoluteString().unwrap().to_string());
    for (name, value) in uploader.evaluated(&uploader.headers, &syntax)? {
        out.insert(format!("header.{name}"), value);
    }
    match uploader.make_payload(input, &syntax)? {
        Payload::Body { body, content_type } => {
            out.insert("contentType".into(), content_type.unwrap_or("-".into()));
            let body = match body {
                Body::None => "<none>".into(),
                Body::Data(data) => String::from_utf8(data).unwrap(),
                Body::File(path) => format!("<file {}>", path.file_name().unwrap().display()),
            };
            out.insert("body".into(), body);
        }
        Payload::Form(form) => {
            let fields: Vec<_> = form.fields.iter().map(|(name, value)| format!("{name}={value}")).collect();
            out.insert("fields".into(), fields.join("&"));
            let file = form.file.map(|file| format!("{};{};{}", file.name, file.file_name, file.mime_type));
            out.insert("file".into(), file.unwrap_or("-".into()));
        }
    }
    Ok(out)
}

fn describe_result(uploader: &CustomUploader, response: &Response) -> String {
    outcome(uploader.result_from(response, "a b.png").map(|result| {
        let or_dash = |link: Option<String>| link.unwrap_or("-".into());
        format!("{}|{}|{}", result.url, or_dash(result.thumbnail_url), or_dash(result.deletion_url))
    }))
}

#[test]
fn custom_uploaders() {
    let note = "say \"hi\" <b>\n";
    let inputs = [
        ("file", Source::File("/tmp/z.png".into()), "a b.png", "image/png", ""),
        ("text", Source::Data(note.into()), "n.txt", "text/plain", note),
        ("url", Source::None, "", "", "https://l.example/?a=b c"),
    ]
    .map(|(name, source, file_name, mime_type, input)| {
        let input =
            UploadInput { source, file_name: file_name.into(), mime_type: mime_type.into(), input: input.into() };
        (name, input)
    });
    let responses = [json_response(), response("bad  thing\n here", 500, &[]), response("", 200, &[])];

    let mut mismatches = Mismatches::default();
    for row in rows("uploaders") {
        let sxcu = text(&row["sxcu"]);
        let uploader = match CustomUploader::from_sxcu(sxcu.as_bytes()) {
            Ok(uploader) => uploader,
            Err(error) => {
                mismatches.check(sxcu, error.to_string(), &row["error"]);
                continue;
            }
        };
        let stored: Value = serde_json::from_str(row["json"].as_str().unwrap_or("null")).unwrap();
        mismatches.check(format!("{sxcu} stored"), serde_json::to_value(&uploader).unwrap(), &stored);
        assert_eq!(serde_json::from_value::<CustomUploader>(stored).unwrap(), uploader);
        mismatches.check(format!("{sxcu} display name"), uploader.display_name(), &row["display"]);
        let mut kinds: Vec<_> = uploader.kinds().into_iter().map(|kind| kind.raw()).collect();
        kinds.sort();
        mismatches.check(format!("{sxcu} kinds"), json!(kinds), &row["kinds"]);
        for (name, input) in &inputs {
            let request = describe_request(&uploader, input)
                .unwrap_or_else(|error| BTreeMap::from([("error".into(), error.to_string())]));
            mismatches.check(format!("{sxcu} request for {name}"), json!(request), &row["requests"][*name]);
        }
        let results: Vec<_> = responses.iter().map(|response| describe_result(&uploader, response)).collect();
        mismatches.check(format!("{sxcu} results"), results, &row["results"]);
    }
}

/// The scene behind `geometry` and `annotated.png`, without effect images.
fn scene() -> Vec<Annotation> {
    use AnnotationTool::*;
    let (red, blue, yellow) = (PALETTE[0], PALETTE[4], PALETTE[2]);
    let p = CGPoint::new;
    let shape = |tool, a: CGPoint, b: CGPoint, color: Color, size: f64, filled: bool| {
        let middle = (a.x + b.x) / 2.0;
        let points = vec![a, p(middle, a.y - 15.0), p(middle + 9.0, b.y), b];
        Annotation { points, filled, ..Annotation::new(tool, a, b, color, size) }
    };
    let words = |at: CGPoint, color, size, filled, text: &str, text_style| Annotation {
        text: text.into(),
        text_style,
        ..shape(Text, at, at, color, size, filled)
    };
    let plain = TextStyle::default();
    vec![
        shape(Rectangle, p(10.0, 10.0), p(80.0, 60.0), red, 4.0, false),
        shape(Rectangle, p(90.0, 60.0), p(150.0, 10.0), blue, 6.0, true),
        shape(Ellipse, p(160.0, 10.0), p(230.0, 60.0), red, 4.0, false),
        shape(Ellipse, p(240.0, 10.0), p(300.0, 60.0), yellow, 4.0, true),
        shape(Line, p(10.0, 80.0), p(80.0, 130.0), red, 4.0, false),
        Annotation { bend: Vector::new(0.1, 0.4), ..shape(Line, p(90.0, 80.0), p(150.0, 130.0), blue, 5.0, false) },
        shape(Arrow, p(160.0, 130.0), p(230.0, 80.0), red, 4.0, true),
        Annotation { bend: Vector::new(0.0, -0.5), ..shape(Arrow, p(240.0, 130.0), p(300.0, 80.0), blue, 5.0, true) },
        shape(Arrow, p(310.0, 130.0), p(380.0, 80.0), red, 4.0, false),
        Annotation { bend: Vector::new(0.05, 0.3), ..shape(Arrow, p(310.0, 60.0), p(380.0, 10.0), red, 8.0, false) },
        shape(Pen, p(10.0, 180.0), p(80.0, 170.0), red, 4.0, false),
        shape(Highlighter, p(90.0, 180.0), p(150.0, 170.0), yellow, 5.0, false),
        words(p(160.0, 150.0), red, 6.0, false, "Hello", plain),
        words(p(250.0, 150.0), yellow, 6.0, true, "Fill", TextStyle { typeface: Typeface::Serif, ..plain }),
        words(
            p(320.0, 150.0),
            blue,
            8.0,
            false,
            "Out",
            TextStyle { typeface: Typeface::Rounded, outline: true, shadow: true },
        ),
        Annotation { number: 12, ..shape(Counter, p(30.0, 220.0), p(30.0, 220.0), blue, 5.0, false) },
        shape(SmartEraser, p(60.0, 200.0), p(100.3, 240.7), yellow, 4.0, false),
        shape(Pixelate, p(110.0, 200.0), p(170.0, 245.0), red, 5.0, false),
        shape(Blur, p(180.0, 200.0), p(240.0, 245.0), red, 5.0, false),
        shape(Spotlight, p(0.0, 0.0), p(400.0, 190.0), red, 4.0, false),
    ]
}

#[track_caller]
fn assert_close(what: &str, actual: &[f64], expected: &Value) {
    let expected: Vec<f64> = expected.as_array().unwrap().iter().map(|value| value.as_f64().unwrap()).collect();
    assert!(
        actual.len() == expected.len() && actual.iter().zip(&expected).all(|(a, b)| (a - b).abs() < 1e-9),
        "{what}\n  actual {actual:?}\nexpected {expected:?}"
    );
}

#[test]
fn annotation_geometry() {
    let scene = scene();
    assert_eq!(scene.len(), rows("geometry").len());
    for (index, (shape, row)) in scene.iter().zip(rows("geometry")).enumerate() {
        let what = format!("#{index} {}", shape.tool.raw());
        assert_eq!(shape.tool.raw(), row["tool"]);
        assert_eq!(shape.color.hex(), row["color"], "{what} color");
        let bounds = shape.bounds();
        let bounds = [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height];
        assert_close(&format!("{what} bounds"), &bounds, &row["bounds"]);

        let mut hits = String::new();
        for y in 0..25 {
            for x in 0..40 {
                hits.push(if shape.hit_test(CGPoint::new(x as f64 * 10.0, y as f64 * 10.0)) { '1' } else { '0' });
            }
        }
        assert_eq!(hits, row["hits"], "{what} hits");

        let drags = row["drags"].as_array().unwrap();
        assert_eq!(shape.handles().len() * 2, drags.len(), "{what} handles");
        for (i, expected) in drags.iter().enumerate() {
            let handle = shape.handles()[i / 2];
            let d = shape.dragging(handle, Vector::new(17.0, -9.0), i % 2 == 1);
            let last = d.points.last().unwrap();
            let actual = [d.start.x, d.start.y, d.end.x, d.end.y, d.bend.dx, d.bend.dy, last.x, last.y];
            assert_close(&format!("{what} {handle:?} constrained {}", i % 2 == 1), &actual, expected);
        }
    }
}

/// The pixels of `image` as BGRA rows without padding.
fn pixels(image: &CGImage) -> Vec<u8> {
    let (width, height) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    let ctx = bitmap_context(width, height).unwrap();
    CGContext::draw_image(Some(&ctx), rect(0.0, 0.0, width as f64, height as f64), Some(image));
    let (data, stride) = (CGBitmapContextGetData(Some(&ctx)) as *const u8, CGBitmapContextGetBytesPerRow(Some(&ctx)));
    // SAFETY: the context owns `stride * height` bytes and outlives the copy.
    let bytes = unsafe { std::slice::from_raw_parts(data, stride * height) };
    bytes.chunks(stride).flat_map(|row| &row[..width * 4]).copied().collect()
}

fn render_scene(source: &Image) -> Image {
    let mut scene = scene();
    for shape in scene.iter_mut().filter(|shape| shape.tool.is_effect()) {
        shape.effect_image = effects::render(shape.tool, shape.rect(), shape.size, source, 2.0);
        assert!(shape.effect_image.is_some());
    }
    let ctx = bitmap_context(800, 500).unwrap();
    CGContext::set_interpolation_quality(Some(&ctx), CGInterpolationQuality::High);
    // Whether macOS smooths fonts depends on the state of the machine; the reference was drawn without it.
    CGContext::set_allows_font_smoothing(Some(&ctx), false);
    CGContext::draw_image(Some(&ctx), rect(0.0, 0.0, 800.0, 500.0), Some(source));
    CGContext::translate_ctm(Some(&ctx), 0.0, 500.0);
    CGContext::scale_ctm(Some(&ctx), 2.0, -2.0);
    with_ns_context(&ctx, true, || render::draw(&scene, &ctx, rect(0.0, 0.0, 400.0, 250.0)));
    objc2_core_graphics::CGBitmapContextCreateImage(Some(&ctx)).unwrap()
}

#[test]
fn annotation_rendering() {
    let (source, scale) = export::load(&fixture("source.png")).unwrap();
    assert_eq!(scale, 2.0);
    let (expected, _) = export::load(&fixture("annotated.png")).unwrap();
    let rendered = render_scene(&source);
    let (actual, expected) = (pixels(&rendered), pixels(&expected));
    assert_eq!(actual.len(), expected.len());

    let mut different = Vec::new();
    for (i, (a, b)) in actual.as_chunks::<4>().0.iter().zip(expected.as_chunks::<4>().0).enumerate() {
        if a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 8) {
            different.push((i % 800, i / 800));
        }
    }
    if different.len() > 400 {
        let path = std::env::temp_dir().join("sharemac-annotated-actual.png");
        std::fs::write(&path, export::data(&rendered, 2.0, ImageFormat::Png, 1.0).unwrap()).unwrap();
        let bounds =
            different.iter().fold((800, 500, 0, 0), |b, &(x, y)| (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y)));
        panic!("{} pixels differ, within {bounds:?}; rendered image: {}", different.len(), path.display());
    }
}

#[test]
fn exported_images_keep_their_scale() {
    let (source, scale) = export::load(&fixture("source.png")).unwrap();
    let folder = std::env::temp_dir();
    for format in ImageFormat::ALL {
        let path = export::unique_path(&folder, &format!("sharemac-export-test.{}", format.file_extension()));
        std::fs::write(&path, export::data(&source, scale, format, 0.9).unwrap()).unwrap();
        let (image, loaded_scale) = export::load(&path).unwrap();
        assert_ne!(export::unique_path(&folder, &path.file_name().unwrap().to_string_lossy()), path);
        std::fs::remove_file(&path).unwrap();
        let size = export::pixel_size(&image);
        assert_eq!((size.width, size.height, loaded_scale), (800.0, 500.0, 2.0), "{format:?}");
    }
}
