//! Windows Hello (face, fingerprint or PIN) before a password is shown,
//! copied or exported. One success covers the next minute.

use std::cell::Cell;
use std::time::{Duration, Instant};

use windows::Security::Credentials::UI::{
    UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
};
use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
use windows::core::HSTRING;
use windows_future::IAsyncOperation;

use crate::app::{self, App};
use crate::log::log;
use crate::ui;

const GRACE: Duration = Duration::from_secs(60);

thread_local! {
    static PASSED: Cell<Option<Instant>> = const { Cell::new(None) };
    static WARNED: Cell<bool> = const { Cell::new(false) };
}

type Then = Box<dyn FnOnce(&mut App, bool) + Send>;

pub fn forget() {
    PASSED.with(|p| p.set(None));
}

/// Calls `then` with true once the person at the PC is confirmed. Without
/// Windows Hello set up there is nothing to check against, so it says so once
/// and goes ahead.
pub fn verify(app: &mut App, reason: &str, then: impl FnOnce(&mut App, bool) + Send + 'static) {
    let recent = PASSED
        .with(|p| p.get())
        .is_some_and(|t| t.elapsed() < GRACE);
    if recent || app.smoke.is_some() {
        then(app, true);
        return;
    }
    let then: Then = Box::new(then);
    let check = match UserConsentVerifier::CheckAvailabilityAsync() {
        Ok(op) => op,
        Err(e) => {
            log!("hello availability failed: {e}");
            unavailable(app, then);
            return;
        }
    };
    let reason = reason.to_string();
    app::spawn(
        move || check.join(),
        move |app, available| match available {
            Ok(UserConsentVerifierAvailability::Available) => request(app, &reason, then),
            other => {
                log!("hello not available: {:?}", other.map(|a| a.0));
                unavailable(app, then);
            }
        },
    );
}

fn unavailable(app: &mut App, then: Then) {
    if !WARNED.with(|w| w.replace(true)) {
        ui::toast(
            app,
            "Windows Hello is not set up, so Void cannot confirm it is you. Add a PIN in Windows Settings to protect your passwords.",
        );
    }
    then(app, true);
}

fn request(app: &mut App, reason: &str, then: Then) {
    let op: windows::core::Result<IAsyncOperation<UserConsentVerificationResult>> = (|| unsafe {
        let interop = windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
        interop.RequestVerificationForWindowAsync(app.hwnd, &HSTRING::from(reason))
    })();
    let op = match op {
        Ok(op) => op,
        Err(e) => {
            log!("hello request failed: {e}");
            ui::toast(app, "Windows Hello could not start.");
            then(app, false);
            return;
        }
    };
    app::spawn(
        move || op.join(),
        move |app, result| {
            let ok = matches!(result, Ok(UserConsentVerificationResult::Verified));
            if ok {
                PASSED.with(|p| p.set(Some(Instant::now())));
            } else {
                let why = match result {
                    Ok(UserConsentVerificationResult::Canceled) => "Windows Hello was cancelled.",
                    Ok(UserConsentVerificationResult::RetriesExhausted) => {
                        "Too many tries. Try again later."
                    }
                    Ok(UserConsentVerificationResult::DeviceBusy) => {
                        "Windows Hello is busy. Try again."
                    }
                    _ => "Windows Hello did not confirm it is you.",
                };
                ui::toast(app, why);
            }
            then(app, ok);
        },
    );
}
