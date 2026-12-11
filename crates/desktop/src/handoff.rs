//! Windows and macOS: the clipboard a paste will put back, kept in the run
//! folder so every localflow process sees it. Each dictation is a process of
//! its own, and `localflow toggle` starts the next one while one finishes: a
//! paste made before the one before it has put yours back takes that restore
//! over, so yours comes back, not the dictation before it. (Linux keeps the
//! same files from a restore process of its own: paste.rs.)
//!
//! "clipboard.saved" holds what to put back, "clipboard.left" what the paste
//! left on the clipboard (to tell whether it changed since), and
//! "clipboard.token" whose restore it is.

use std::fs::{self, File, OpenOptions};
use std::path::PathBuf;
use std::time::Duration;

/// Held while a paste sets the clipboard and presses its keys, while a
/// restore checks and puts back, and while the learn key copies: none lands
/// in the middle of another, in any process. Let go when dropped.
pub struct Lock(#[allow(dead_code)] File);

/// None without a run folder, or on a file system without locks.
pub fn lock() -> Option<Lock> {
    let dir = crate::paths::make_run_dir().ok()?;
    let file = OpenOptions::new().create(true).write(true).truncate(false).open(dir.join("clipboard.lock")).ok()?;
    file.lock().ok()?;
    Some(Lock(file))
}

fn file(ext: &str) -> PathBuf {
    crate::paths::run_dir().join(format!("clipboard.{ext}"))
}

/// Each paste's own.
pub fn new_token() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

/// The clipboard a restore still to come will put back, if `now` (what the
/// clipboard holds) is what its paste left there, and it's recent. This
/// paste then takes the restore over (`token`): the earlier one's is skipped.
pub fn take_over(now: &[u8], token: &str) -> Option<Vec<u8>> {
    let left = file("left");
    let age = fs::metadata(&left).and_then(|m| m.modified()).ok()?.elapsed().ok()?;
    if age > Duration::from_secs(10) {
        // A process that ended before its restore: your old clipboard
        // doesn't stay in a file.
        for ext in ["saved", "left", "token"] {
            let _ = fs::remove_file(file(ext));
        }
        return None;
    }
    if fs::read(&left).ok()? != now {
        return None;
    }
    let saved = fs::read(file("saved")).ok()?;
    fs::write(file("token"), token).ok()?;
    Some(saved)
}

/// After a paste: what its restore puts back, and what it left. False if
/// the files couldn't be written (the restore then runs without them).
pub fn hand_over(saved: &[u8], left: &[u8], token: &str) -> bool {
    crate::paths::make_run_dir().is_ok()
        && fs::write(file("saved"), saved)
            .and_then(|_| fs::write(file("left"), left))
            .and_then(|_| fs::write(file("token"), token))
            .is_ok()
}

/// No newer paste has taken this restore over.
pub fn ours(token: &str) -> bool {
    fs::read(file("token")).is_ok_and(|t| t == token.as_bytes())
}

/// The files go once the restore is done (if they're still this paste's).
pub fn clear(token: &str) {
    if ours(token) {
        for ext in ["saved", "left", "token"] {
            let _ = fs::remove_file(file(ext));
        }
    }
}
