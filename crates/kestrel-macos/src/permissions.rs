//! Task 7 (partial): permission bootstrap + Secure Input Mode detection.
//!
//! Kestrel reads the screen and (later) taps the keyboard — a keylogger's
//! silhouette (PRD §11.6). We must be able to say, precisely and out loud,
//! whether we currently hold the permissions we need and whether the OS is
//! actively blocking event taps.

use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use core_foundation_sys::base::Boolean;

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn IsSecureEventInputEnabled() -> Boolean;
}

/// Is another process holding Secure Input Mode? While it is, `CGEventTap`
/// keystroke capture is silently suppressed by the OS (password fields, and
/// some terminal configs). We must detect this and tell the user rather than
/// appear broken.
pub fn secure_input_enabled() -> bool {
    unsafe { IsSecureEventInputEnabled() != 0 }
}

/// Whether this process is trusted for the Accessibility API. When `prompt` is
/// true and we are not trusted, macOS shows the "grant access" system dialog
/// (once per app binary).
pub fn accessibility_trusted(prompt: bool) -> bool {
    let key = unsafe { CFString::wrap_under_get_rule(accessibility_sys::kAXTrustedCheckOptionPrompt) };
    let value = if prompt {
        CFBoolean::true_value()
    } else {
        CFBoolean::false_value()
    };
    let options =
        CFDictionary::from_CFType_pairs(&[(key.as_CFType(), value.as_CFType())]);
    unsafe {
        accessibility_sys::AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef())
    }
}

/// Gate a command that needs Accessibility. Prints guidance and returns `false`
/// if we are not trusted; also warns (non-fatally) about Secure Input Mode.
pub fn require_accessibility() -> bool {
    if secure_input_enabled() {
        eprintln!(
            "warning: Secure Input Mode is active (some app is holding it). \
             Keystroke capture will be suppressed by macOS until it is released. \
             AX enumeration below is unaffected.\n"
        );
    }

    if accessibility_trusted(true) {
        return true;
    }

    eprintln!(
        "kestrel-macos is not trusted for the Accessibility API.\n\n\
         A system dialog should have appeared. If not, open:\n  \
         System Settings > Privacy & Security > Accessibility\n\
         enable this binary (or your terminal, if you ran it from one), then re-run.\n\n\
         Nothing was read from the screen."
    );
    false
}
