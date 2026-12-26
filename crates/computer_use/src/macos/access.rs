use objc2_app_kit::NSWorkspace;
use objc2_application_services::AXIsProcessTrusted;
use objc2_core_graphics::CGPreflightScreenCaptureAccess;
use objc2_foundation::{NSString, NSURL};

use crate::{Access, Error};

const SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_";

pub(crate) fn has(access: Access) -> bool {
    match access {
        Access::Accessibility => unsafe { AXIsProcessTrusted() },
        Access::ScreenRecording => CGPreflightScreenCaptureAccess(),
    }
}

pub(super) fn check(access: Access) -> Result<(), Error> {
    match has(access) {
        true => Ok(()),
        false => Err(Error::NoAccess(access)),
    }
}

pub(crate) fn open_settings(access: Access) {
    let page = match access {
        Access::Accessibility => "Accessibility",
        Access::ScreenRecording => "ScreenCapture",
    };
    let url = NSString::from_str(&format!("{SETTINGS}{page}"));
    if let Some(url) = NSURL::URLWithString(&url) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}
