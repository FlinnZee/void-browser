#![cfg_attr(windows, windows_subsystem = "windows")]

mod info;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod clipboard;
#[cfg(windows)]
mod credentials;
#[cfg(windows)]
mod dialog;
#[cfg(windows)]
mod hello;
#[cfg(windows)]
mod install;
#[cfg(windows)]
mod instance;
#[cfg(windows)]
mod log;
#[cfg(windows)]
mod net;
#[cfg(windows)]
mod page;
#[cfg(windows)]
mod passwords;
#[cfg(windows)]
mod paths;
#[cfg(windows)]
mod scheme;
#[cfg(windows)]
mod shield;
#[cfg(windows)]
mod store;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod updater;
#[cfg(windows)]
mod web;
#[cfg(windows)]
mod window;

#[cfg(windows)]
fn main() {
    std::process::exit(app::main());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("{} {} runs on Windows only.", info::APP_NAME, info::VERSION);
    std::process::exit(1);
}
