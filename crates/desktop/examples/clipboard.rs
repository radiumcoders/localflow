//! A clipboard round trip, like the self-test's: text with unicode and
//! newlines; your clipboard is put back after.

use localflow_desktop::paste::{clipboard_get, clipboard_set};

fn main() {
    let old = clipboard_get();
    let sample = "localflow ✓ test\nline two";
    let set = clipboard_set(sample);
    // Windows keeps "\r\n" line endings.
    let got = clipboard_get().map(|t| t.replace("\r\n", "\n"));
    if let Some(old) = old {
        clipboard_set(&old);
    }
    println!("set {set}, read back the same: {}", got.as_deref() == Some(sample));
}
