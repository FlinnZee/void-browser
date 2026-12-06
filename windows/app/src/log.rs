use std::fs::OpenOptions;
use std::io::Write;
use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static ENABLED: OnceLock<bool> = OnceLock::new();

pub fn init(force: bool) {
    START.get_or_init(Instant::now);
    ENABLED.get_or_init(|| force || std::env::var_os("VOID_LOG").is_some());
}

pub fn elapsed_ms() -> u128 {
    START.get_or_init(Instant::now).elapsed().as_millis()
}

pub fn write(line: std::fmt::Arguments) {
    if !*ENABLED.get().unwrap_or(&false) {
        return;
    }
    let dir = crate::paths::local().join("logs");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("void.log"))
    {
        let _ = writeln!(f, "[{:>7} ms] {}", elapsed_ms(), line);
    }
}

macro_rules! log {
    ($($t:tt)*) => { $crate::log::write(format_args!($($t)*)) };
}
pub(crate) use log;
