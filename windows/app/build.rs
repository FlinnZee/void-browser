fn main() {
    println!("cargo:rerun-if-changed=assets/void.ico");
    println!("cargo:rerun-if-changed=../ui");
    let target_windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let host_windows = std::env::var("HOST").is_ok_and(|h| h.contains("windows"));
    if !(target_windows && host_windows) {
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id("assets/void.ico", "1")
        .set("ProductName", "Void")
        .set("FileDescription", "Void")
        .set("CompanyName", "TK NiRMAL (dr.v0id)")
        .set("LegalCopyright", "\u{a9} 2026 TK NiRMAL (dr.v0id)")
        .set("OriginalFilename", "void.exe")
        .set("InternalName", "void")
        .set("ProductVersion", version)
        .set("FileVersion", version)
        .set_manifest(MANIFEST);
    res.compile().expect("windows resources");
}

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="Void.Browser" version="1.0.0.0"/>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#;
