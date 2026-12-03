// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A screenshot of one Ravel window for the live-edit door.
//!
//! macOS only. The window's `CGWindowID` is read from its `NSView` and handed
//! to `screencapture -l`, which composites that one window from the window
//! server: no raise to the front is needed and windows lying over it do not
//! appear. Other platforms answer `unsupported-platform`.
//!
//! The first run asks macOS for Screen Recording permission for the process
//! that launched Ravel; without it `screencapture` fails and the reply says so.

use std::path::{Path, PathBuf};

/// A refusal: the stable `code` of the reply and its text.
pub struct CaptureError {
    pub code: &'static str,
    pub message: String,
}

impl CaptureError {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            code: "capture-failed",
            message: message.into(),
        }
    }
}

/// A saved capture, in pixels.
pub struct Captured {
    pub width: u32,
    pub height: u32,
}

/// The arguments that make `screencapture` write window `number` to `path` as
/// a PNG: no sound (`-x`), no window shadow (`-o`).
pub fn screencapture_args(number: u32, path: &Path) -> Vec<std::ffi::OsString> {
    vec![
        "-x".into(),
        "-o".into(),
        "-t".into(),
        "png".into(),
        "-l".into(),
        number.to_string().into(),
        path.as_os_str().to_owned(),
    ]
}

/// The CGWindowID of `window`. Must run on the main thread (AppKit).
#[cfg(target_os = "macos")]
pub fn window_number(window: &gpui::Window) -> Result<u32, CaptureError> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let handle = HasWindowHandle::window_handle(window)
        .map_err(|e| CaptureError::failed(format!("the window has no native handle: {e}")))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Err(CaptureError::failed("the window is not an AppKit window"));
    };
    let view = handle.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: `ns_view` is the live NSView of `window`, which the caller
    // borrows for the whole call on the main thread; `window` and
    // `windowNumber` are plain getters returning an object pointer / NSInteger.
    let number: isize = unsafe {
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return Err(CaptureError::failed("the view is not in a window yet"));
        }
        msg_send![ns_window, windowNumber]
    };
    u32::try_from(number)
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| CaptureError::failed("the window is not on screen"))
}

#[cfg(not(target_os = "macos"))]
pub fn window_number(_: &gpui::Window) -> Result<u32, CaptureError> {
    Err(unsupported())
}

pub fn unsupported() -> CaptureError {
    CaptureError {
        code: "unsupported-platform",
        message: "window capture is implemented on macOS only".into(),
    }
}

/// Write window `number` to `path` (blocking: run off the main thread).
pub fn save(number: u32, path: &Path) -> Result<Captured, CaptureError> {
    if !cfg!(target_os = "macos") {
        return Err(unsupported());
    }
    // Captured beside `path` and renamed over it only on success, so a failed
    // capture leaves whatever was at `path` untouched and is never mistaken
    // for a stale file there.
    let mut name = path.as_os_str().to_owned();
    name.push(".capturing");
    let partial = PathBuf::from(name);
    let _ = std::fs::remove_file(&partial);
    let captured = run_screencapture(number, &partial).and_then(|()| {
        let size = image::image_dimensions(&partial).map_err(|e| {
            CaptureError::failed(format!("the capture is not a readable image: {e}"))
        })?;
        std::fs::rename(&partial, path)
            .map_err(|e| CaptureError::failed(format!("cannot write {}: {e}", path.display())))?;
        Ok(size)
    });
    if captured.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    let (width, height) = captured?;
    Ok(Captured { width, height })
}

fn run_screencapture(number: u32, path: &Path) -> Result<(), CaptureError> {
    let out = std::process::Command::new("screencapture")
        .args(screencapture_args(number, path))
        .output()
        .map_err(|e| CaptureError::failed(format!("cannot run screencapture: {e}")))?;
    if !out.status.success() || !path.exists() {
        return Err(CaptureError::failed(format!(
            "screencapture failed ({}); check Screen Recording permission: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_names_the_window_and_the_file() {
        let args = screencapture_args(42, Path::new("/t/a.png"));
        let args: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        let at = args.iter().position(|a| a == "-l").expect("-l");
        assert_eq!(args[at + 1], "42");
        assert_eq!(args.last().unwrap(), "/t/a.png");
    }
}
