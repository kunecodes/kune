#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Permission {
    Granted,
    // macOS asks once the microphone is opened, and gives silence until there's an answer.
    Unasked,
    Denied,
}

// Only looks. `requestAccess` would end Kune if macOS holds an app without
// `NSMicrophoneUsageDescription` responsible for it, as when it's started from that app's terminal.
#[cfg(target_os = "macos")]
pub(crate) fn permission() -> Permission {
    use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};

    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return Permission::Granted;
    };
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) } {
        AVAuthorizationStatus::NotDetermined => Permission::Unasked,
        AVAuthorizationStatus::Denied | AVAuthorizationStatus::Restricted => Permission::Denied,
        _ => Permission::Granted,
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn permission() -> Permission {
    Permission::Granted
}
