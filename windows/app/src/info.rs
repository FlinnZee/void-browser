pub const APP_NAME: &str = "Void";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const CREDIT: &str = "dr.v0id  \u{b7}  TK NiRMAL";
pub const COPYRIGHT: &str = "\u{a9} 2026 TK NiRMAL (dr.v0id)";
pub const PUBLISHER: &str = "TK NiRMAL (dr.v0id)";
pub const REPO: &str = "https://github.com/FlinnZee/void-browser";
#[cfg(windows)]
pub const USER_AGENT: &str = concat!("Void/", env!("CARGO_PKG_VERSION"));
