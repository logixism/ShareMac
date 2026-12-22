//! Which app and window a capture shows.

use objc2_app_kit::NSWorkspace;

use super::screen_capture::WindowInfo;
use crate::platform::CGRect;
use crate::platform::geometry::RectExt;

/// The app and window a capture shows. Feeds file names (`%pn`, `%t`).
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct CaptureContext {
    pub app_name: String,
    pub window_title: String,
}

impl From<&WindowInfo> for CaptureContext {
    fn from(window: &WindowInfo) -> Self {
        CaptureContext { app_name: window.owner_name.clone(), window_title: window.title.clone() }
    }
}

/// The windows on screen when a capture started, to tell afterwards what the captured area shows.
#[derive(Clone, Debug)]
pub struct CaptureScene {
    /// Front to back.
    pub windows: Vec<WindowInfo>,
    /// The topmost ordinary window of the app the user was in.
    pub active_window: Option<WindowInfo>,
    /// That app, and the title of that window.
    pub frontmost: CaptureContext,
}

impl CaptureScene {
    /// Take it before ShareMac puts its own overlay in front.
    pub fn new(windows: Vec<WindowInfo>) -> Self {
        let own = std::process::id() as i32;
        // No other app in front means the capture was started from ShareMac's own menu: the window right behind it is
        // the one the user means.
        let app = NSWorkspace::sharedWorkspace().frontmostApplication().filter(|app| app.processIdentifier() != own);
        let pid = app.as_ref().map(|app| app.processIdentifier());
        let active_window =
            windows.iter().find(|window| window.layer == 0 && pid.is_none_or(|pid| window.owner_pid == pid)).cloned();
        let active = active_window.as_ref().map(CaptureContext::from).unwrap_or_default();
        let app_name = app.and_then(|app| app.localizedName()).map_or(active.app_name, |name| name.to_string());
        let frontmost = CaptureContext { app_name, window_title: active.window_title };
        CaptureScene { windows, active_window, frontmost }
    }

    /// The topmost window under the middle of `rect` (global Cocoa coordinates), else the frontmost app.
    pub fn context_at(&self, rect: CGRect) -> CaptureContext {
        let center = rect.center();
        let window = self.windows.iter().find(|window| window.frame.contains(center));
        window.map_or_else(|| self.frontmost.clone(), CaptureContext::from)
    }

    pub fn context_for(&self, window: u32) -> CaptureContext {
        let window = self.windows.iter().find(|candidate| candidate.id == window);
        window.map_or_else(|| self.frontmost.clone(), CaptureContext::from)
    }
}
