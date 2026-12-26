use objc2_app_kit::NSWorkspace;
use objc2_application_services::AXIsProcessTrusted;
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_foundation::{NSProcessInfo, NSString, NSURL};

use crate::{Access, Error};

const SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_";

pub(crate) fn has(access: Access) -> bool {
    match access {
        Access::Accessibility => unsafe { AXIsProcessTrusted() },
        Access::ScreenRecording => CGPreflightScreenCaptureAccess(),
    }
}

pub(crate) fn name(access: Access) -> &'static str {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    match access {
        Access::Accessibility if version.majorVersion >= 27 => "Device Control and Data Access",
        Access::Accessibility => "Accessibility",
        Access::ScreenRecording if version.majorVersion >= 15 => "Screen & System Audio Recording",
        Access::ScreenRecording => "Screen Recording",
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
        Access::ScreenRecording => {
            // Only apps that have asked are in the list there.
            CGRequestScreenCaptureAccess();
            "ScreenCapture"
        }
    };
    let url = NSString::from_str(&format!("{SETTINGS}{page}"));
    if let Some(url) = NSURL::URLWithString(&url) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}
