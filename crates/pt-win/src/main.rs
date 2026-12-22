//! ProcrastiTracker for Windows: a tray app that records which program, site and window
//! the user spends time in.
//!
//! The main window is never shown. Every few seconds (the sample setting) the app looks
//! at the foreground window and, unless the user is idle, adds a sample to the database
//! it keeps in memory, which it saves every few minutes, at logoff and at exit.
//!
//! Threads:
//! * the main thread owns the window, the dialogs and the database ([`app`]);
//! * the hook thread runs the keyboard and mouse hooks ([`activity`]);
//! * the sampler thread looks at the foreground window, which includes UI Automation
//!   calls into browsers that can take a while ([`sampler`], [`address_bar`]);
//! * while the setting is on and a controller is connected, a thread polls game
//!   controllers ([`controller`]).
//!
//! It follows the C++ app (upstream commit 6400c8f). The rules that don't depend on
//! Windows are in [`pt_core::track`]; storage is [`pt_store`].

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod activity;
#[cfg(windows)]
mod address_bar;
#[cfg(windows)]
mod app;
#[cfg(windows)]
mod capture_activity;
#[cfg(windows)]
mod controller;
#[cfg(windows)]
mod controls;
#[cfg(windows)]
mod dialogs;
#[cfg(windows)]
mod exports;
#[cfg(windows)]
mod limits;
#[cfg(windows)]
mod sampler;
#[cfg(windows)]
mod stats;
#[cfg(windows)]
mod theme;
#[cfg(windows)]
mod tracking_rules;
#[cfg(windows)]
mod util;
#[cfg(windows)]
mod window;

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    app::run()
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("procrastitracker: this app is for Windows; Linux and macOS come later");
    ExitCode::FAILURE
}
