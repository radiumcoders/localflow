//! localflow: talk, and get clean text where you type.
//!
//!     localflow                        # settings (Linux), or the background app
//!                                      # (macOS / Windows: the hotkey; settings the first time)
//!     localflow settings               # the settings window
//!     localflow onboarding             # the first-run window, again
//!     localflow quit                   # stop the background app (macOS / Windows)
//!     localflow setup [--model FILE.gguf] [--speech-model ID]   # the same without the window
//!
//! Dictation (Linux: bind keys to these; nothing runs between dictations):
//!     localflow start [raw]            # start recording (raw: paste the transcript as is)
//!     localflow stop                   # transcribe, clean up, paste
//!     localflow toggle [raw]           # start, or stop if recording
//!     localflow cancel                 # stop recording and throw it away
//!     localflow learn                  # learn from the dictation you just fixed
//!
//! Tools:
//!     localflow history [N]            # the last N dictations: what was heard, what went out
//!     localflow history --last | --clear
//!     localflow snippets               # your snippets: what each trigger pastes
//!     localflow visualize TEXT|-       # draw a diagram of TEXT: Mermaid on stdout, the PNG's path on stderr
//!     localflow models [download ID]   # speech, cleanup and diagram models: list, or download one
//!     localflow mics                   # the microphones, with the ids LOCALFLOW_MIC takes
//!     localflow listen [SECONDS]       # record, transcribe, clean up, print
//!     localflow transcribe FILE.wav    # a 16-bit WAV through the speech model and the cleanup
//!     localflow record SECONDS FILE.wav
//!     echo "meet at 3 wait at 2" | localflow -
//!     localflow --check                # does the cleanup work: the model loads, Claude Haiku answers
//!     localflow --eval                 # run cases.txt through the cleanup
//!     localflow --selftest             # check each piece that doesn't need a person
//!     localflow --version
//!
//! Settings: LOCALFLOW_* variables or the env file the settings window writes
//! (see `localflow_core::Config`).

#![cfg_attr(windows, windows_subsystem = "windows")]

mod cleanup_model;
mod cli;
mod dictation;
// On every Windows build, so CI checks it: it does nothing unless
// vulkan-1.dll is delay-loaded (the vulkan feature, build.rs).
#[cfg(windows)]
mod no_vulkan;
mod platform;
mod selftest;
mod session;
mod setup;
mod ui;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let raw = args.iter().skip(1).any(|a| a == "raw");
    if !args.is_empty() {
        platform::attach_console();
    }
    if platform::intel_build_on_apple_silicon() {
        let msg = "This is the Intel build of localflow. On this Mac, download localflow-…-arm64.dmg instead.";
        eprintln!("localflow: {msg}");
        localflow_desktop::notify(msg, 8000);
        return ExitCode::FAILURE;
    }
    match args.first().map(String::as_str) {
        None => session::app(),
        Some("settings") => session::settings(),
        Some("onboarding") => session::onboarding(),
        Some("quit") => session::quit(),
        Some("setup") => {
            platform::quiet_on_closed_pipe();
            setup::run(&args[1..])
        }
        Some("--background") => session::background(),
        Some("start") => session::start(raw),
        Some("stop") => session::signal("stop"),
        Some("cancel") => session::signal("cancel"),
        Some("toggle") => session::toggle(raw),
        Some("learn") => session::learn(),
        Some("_session") => session::run_session(raw),
        Some("_message") => session::run_message(&args[1..]),
        Some("--selftest") => selftest::run(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(3.0)),
        Some(_) => {
            platform::quiet_on_closed_pipe();
            cli::run(&args)
        }
    }
}
