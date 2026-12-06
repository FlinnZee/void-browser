use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::Win32::Foundation::{E_POINTER, HWND};
use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STREAM_SEEK_SET};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{HSTRING, Interface, PWSTR, Result};

use crate::log::log;
use crate::paths;

pub const BG: COREWEBVIEW2_COLOR = COREWEBVIEW2_COLOR {
    A: 255,
    R: 10,
    G: 11,
    B: 15,
};

pub fn hs(s: &str) -> HSTRING {
    HSTRING::from(s)
}

/// Reads a `PWSTR` out-param and frees it.
pub fn take(f: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut p = PWSTR::null();
    if f(&mut p).is_err() || p.is_null() {
        return String::new();
    }
    take_pwstr(p)
}

pub fn runtime_version() -> Option<String> {
    let v = take(|p| unsafe { GetAvailableCoreWebView2BrowserVersionString(None, p) });
    (!v.is_empty()).then_some(v)
}

pub fn create_environment(
    done: impl FnOnce(Result<ICoreWebView2Environment>) + 'static,
) -> Result<()> {
    let options = CoreWebView2EnvironmentOptions::default();
    let scheme = CoreWebView2CustomSchemeRegistration::new("void".to_string());
    unsafe {
        scheme.set_treat_as_secure(true);
        scheme.set_has_authority_component(true);
        options.set_scheme_registrations(vec![Some(scheme.into())]);
        options.set_enable_tracking_prevention(true);
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let udf = paths::local().join("WebView2");
    let udf = HSTRING::from(udf.as_os_str());
    let handler =
        CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
            done(hr.and_then(|_| env.ok_or_else(|| E_POINTER.into())));
            Ok(())
        }));
    unsafe { CreateCoreWebView2EnvironmentWithOptions(None, &udf, &options, &handler) }
}

pub fn create_controller(
    env: &ICoreWebView2Environment,
    parent: HWND,
    private: bool,
    done: impl FnOnce(Result<ICoreWebView2Controller>) + 'static,
) -> Result<()> {
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, ctl| {
        done(hr.and_then(|_| ctl.ok_or_else(|| E_POINTER.into())));
        Ok(())
    }));
    unsafe {
        if private {
            let env10: ICoreWebView2Environment10 = env.cast()?;
            let opts = env10.CreateCoreWebView2ControllerOptions()?;
            opts.SetIsInPrivateModeEnabled(true)?;
            env10.CreateCoreWebView2ControllerWithOptions(parent, &opts, &handler)
        } else {
            env.CreateCoreWebView2Controller(parent, &handler)
        }
    }
}

pub fn stream(bytes: &[u8]) -> Option<IStream> {
    unsafe { SHCreateMemStream(Some(bytes)) }
}

pub fn read_stream(s: &IStream) -> Result<Vec<u8>> {
    unsafe {
        let mut stat = Default::default();
        s.Stat(&mut stat, STATFLAG_NONAME)?;
        let len = stat.cbSize as usize;
        s.Seek(0, STREAM_SEEK_SET, None)?;
        let mut buf = vec![0u8; len];
        let mut read = 0u32;
        s.Read(buf.as_mut_ptr().cast(), len as u32, Some(&mut read))
            .ok()?;
        buf.truncate(read as usize);
        Ok(buf)
    }
}

pub fn respond(
    env: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    status: i32,
    mime: &str,
    body: &[u8],
) {
    let headers = format!(
        "Content-Type: {mime}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff"
    );
    let reason = if status == 200 { "OK" } else { "Not Found" };
    let r = unsafe {
        env.CreateWebResourceResponse(stream(body).as_ref(), status, &hs(reason), &hs(&headers))
            .and_then(|resp| args.SetResponse(&resp))
    };
    if let Err(e) = r {
        log!("respond failed: {e}");
    }
}

pub fn block(env: &ICoreWebView2Environment, args: &ICoreWebView2WebResourceRequestedEventArgs) {
    let _ = unsafe {
        env.CreateWebResourceResponse(None, 403, &hs("Blocked"), &hs(""))
            .and_then(|resp| args.SetResponse(&resp))
    };
}

pub fn post_json(wv: &ICoreWebView2, json: &str) {
    if let Err(e) = unsafe { wv.PostWebMessageAsJson(&hs(json)) } {
        log!("post failed: {e}");
    }
}

pub fn add_script(wv: &ICoreWebView2, js: &str) {
    let handler =
        AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(())));
    let _ = unsafe { wv.AddScriptToExecuteOnDocumentCreated(&hs(js), &handler) };
}

pub fn cdp(wv: &ICoreWebView2, method: &str, params: &str) {
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
    let _ = unsafe { wv.CallDevToolsProtocolMethod(&hs(method), &hs(params), &handler) };
}

pub fn source(wv: &ICoreWebView2) -> String {
    take(|p| unsafe { wv.Source(p) })
}

pub fn color_scheme(wv: &ICoreWebView2, theme: &str) {
    let scheme = match theme {
        "dark" => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
        "light" => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT,
        _ => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO,
    };
    let _ = unsafe {
        wv.cast::<ICoreWebView2_13>()
            .and_then(|w| w.Profile())
            .and_then(|p| p.SetPreferredColorScheme(scheme))
    };
}
