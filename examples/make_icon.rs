//! Renders Resources/AppIcon.icon (the Icon Composer source) into Resources/AppIcon.icns.
//! Needs Apple's ictool, which ships with Icon Composer. Run it after editing the icon:
//!   cargo run --example make_icon

use std::error::Error;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use objc2_core_graphics::{CGBitmapContextCreateImage, CGContext, CGInterpolationQuality};
use sharemac::core::{export, prefs::ImageFormat};
use sharemac::platform::geometry::rect;
use sharemac::platform::graphics::bitmap_context;

/// Icon Composer on its own, then the copy inside Xcode. `/usr/bin/ictool` is a different tool that cannot export.
const ICTOOLS: [&str; 2] = [
    "/Applications/Icon Composer.app/Contents/Executables/ictool",
    "/Applications/Xcode.app/Contents/Applications/Icon Composer.app/Contents/Executables/ictool",
];

fn run(tool: &str, args: &[&OsStr]) -> Result<(), Box<dyn Error>> {
    // ictool prints an empty JSON object per export.
    let status = Command::new(tool).args(args).stdout(Stdio::null()).status()?;
    if status.success() { Ok(()) } else { Err(format!("{tool} failed: {status}").into()) }
}

/// The icon as a PNG, `size` pixels wide and high.
///
/// ictool renders the shape edge to edge; the macOS icon grid puts the 824 pt body in the middle of the 1024 pt canvas,
/// so the render is inset to match other icons.
fn render(ictool: &str, source: &Path, work: &Path, size: usize) -> Result<Vec<u8>, Box<dyn Error>> {
    let body = (size as f64 * 824.0 / 1024.0).round();
    let raw = work.join(format!("raw-{size}.png"));
    let pixels = body.to_string();
    let args =
        ["--platform", "macOS", "--rendition", "Default", "--width", &pixels, "--height", &pixels, "--scale", "1"];
    let mut all = vec![source.as_os_str(), "--export-image".as_ref(), "--output-file".as_ref(), raw.as_os_str()];
    all.extend(args.map(OsStr::new));
    run(ictool, &all)?;

    let (art, _) = export::load(&raw).ok_or("ictool wrote no readable image")?;
    let canvas = bitmap_context(size, size).ok_or("no bitmap context")?;
    let inset = (size as f64 - body) / 2.0;
    CGContext::set_interpolation_quality(Some(&canvas), CGInterpolationQuality::High);
    CGContext::draw_image(Some(&canvas), rect(inset, inset, body, body), Some(&art));
    let image = CGBitmapContextCreateImage(Some(&canvas)).ok_or("no image")?;
    Ok(export::data(&image, 1.0, ImageFormat::Png, 1.0).ok_or("PNG encoding failed")?)
}

fn build(ictool: &str, root: &Path, work: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let source = root.join("Resources/AppIcon.icon");
    let output = root.join("Resources/AppIcon.icns");
    let iconset = work.join("AppIcon.iconset");
    std::fs::create_dir_all(&iconset)?;
    for base in [16, 32, 128, 256, 512] {
        std::fs::write(iconset.join(format!("icon_{base}x{base}.png")), render(ictool, &source, work, base)?)?;
        std::fs::write(iconset.join(format!("icon_{base}x{base}@2x.png")), render(ictool, &source, work, base * 2)?)?;
    }
    run("/usr/bin/iconutil", &["-c".as_ref(), "icns".as_ref(), iconset.as_ref(), "-o".as_ref(), output.as_ref()])?;
    Ok(output)
}

fn main() -> Result<(), Box<dyn Error>> {
    let ictool = ICTOOLS.into_iter().find(|tool| Path::new(tool).exists());
    let ictool = ictool.ok_or("ictool not found; install Icon Composer")?;
    let work = std::env::temp_dir().join(format!("ShareMac-icon-{}", std::process::id()));
    let output = build(ictool, Path::new(env!("CARGO_MANIFEST_DIR")), &work);
    // Also after a failure; the folder may not exist then.
    let _ = std::fs::remove_dir_all(&work);
    println!("Wrote {}", output?.display());
    Ok(())
}
