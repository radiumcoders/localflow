//! Paste into the focused window: put the text on the clipboard, press the
//! paste keys, then restore the clipboard a moment later. Pasting instead of
//! typing keeps a list's newlines from pressing Enter. When the keys can't be
//! sent, the text stays on the clipboard (Pasted::OnClipboard).

use localflow_core::Part;

/// How a paste went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pasted {
    /// The paste keys were sent.
    Yes,
    /// The keys couldn't be sent: the text is on the clipboard, to paste
    /// with Ctrl+V (Cmd+V).
    OnClipboard,
    /// Not even that: the clipboard couldn't be set (another program holds
    /// it, or there's no tool to set it). Yours is put back if the paste
    /// changed it.
    No,
    /// Some parts went in, then the clipboard couldn't be set for the next;
    /// yours is put back.
    Partly,
}

/// Paste `text` where you're typing.
pub fn paste_text(text: &str) -> Pasted {
    paste_parts(&[Part::Text(text.to_string())])
}

/// Paste parts in order: text, or a file (an absolute path) pasted as the
/// file itself, an attachment. The clipboard is restored once, at the end.
pub fn paste_parts(parts: &[Part]) -> Pasted {
    #[cfg(windows)]
    return crate::windows::paste(parts);
    #[cfg(target_os = "macos")]
    return crate::macos::paste(parts);
    #[cfg(not(any(windows, target_os = "macos")))]
    linux::paste(parts)
}

/// A key pressed on its own (a spoken command, or sending a prompt).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Escape,
}

/// Press `key` in the focused window. False when it can't be sent.
pub fn press(key: Key) -> bool {
    #[cfg(windows)]
    return crate::windows::press_key(key);
    #[cfg(target_os = "macos")]
    return crate::macos::press_key(key);
    #[cfg(not(any(windows, target_os = "macos")))]
    linux::press_key(key)
}

/// Text you may have selected or copied, most likely first (the learn key's
/// input). Linux reads the selection directly; macOS and Windows copy it,
/// then put the clipboard back.
pub fn selected_text() -> Vec<String> {
    #[cfg(windows)]
    return crate::windows::selected_text();
    #[cfg(target_os = "macos")]
    return crate::macos::selected_text();
    #[cfg(not(any(windows, target_os = "macos")))]
    linux::selected_text()
}

/// The clipboard's text (None if there's none or it can't be read).
pub fn clipboard_get() -> Option<String> {
    #[cfg(windows)]
    return crate::windows::clipboard_get();
    #[cfg(target_os = "macos")]
    return crate::macos::clipboard_get();
    #[cfg(not(any(windows, target_os = "macos")))]
    linux::clipboard_get()
}

/// Put text on the clipboard.
pub fn clipboard_set(text: &str) -> bool {
    #[cfg(windows)]
    return crate::windows::clipboard_set(text);
    #[cfg(target_os = "macos")]
    return crate::macos::clipboard_set(text);
    #[cfg(not(any(windows, target_os = "macos")))]
    linux::clipboard_set(text)
}

/// VS Code-family editors: their chat panels (Claude Code's in Cursor) ignore
/// a synthetic Ctrl+V, so they get Shift+Insert.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn is_editor(class: &str) -> bool {
    ["cursor", "code", "code-oss", "codium", "vscodium", "windsurf"].contains(&class.to_lowercase().as_str())
}

/// Terminal window classes on Linux (Wayland app ids and X11 classes), matched
/// whole so an app that merely contains "term" or "warp" isn't one.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
static TERMINAL_CLASS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)^(?:[\w-]+\.)*(?:ghostty|kitty|alacritty|foot|footclient|wezterm|wezterm-gui|konsole|tilix|terminator|xterm|urxvt|rxvt|st|st-256color|kgx|ptyxis|blackbox|terminology|(?:[\w]+-)?terminal(?:-server)?)$|^org\.gnome\.console$|^dev\.warp\.warp$",
    )
    .unwrap()
});

/// Apps Hyprland tags "terminal" whose text box takes Ctrl+V: Ghostex's
/// message box ignores Ctrl+Shift+V (its terminal pane is the other way round,
/// but the message box is where you talk to it). Matched anywhere in the
/// class: "ghostex", "Ghostex", "com.ghostex.app"...
const NOT_TERMINALS: [&str; 1] = ["ghostex"];

/// A terminal, by its class or Hyprland's "terminal" tag (dynamic tags carry
/// a trailing "*").
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn is_terminal(class: &str, tags: &[String]) -> bool {
    let lower = class.to_lowercase();
    if NOT_TERMINALS.iter().any(|a| lower.contains(a)) {
        return false;
    }
    TERMINAL_CLASS.is_match(class) || tags.iter().any(|t| t.trim_end_matches('*') == "terminal")
}

/// wtype's arguments for the paste keys on Wayland: Ctrl+Shift+V in
/// terminals, Shift+Insert in editors, Ctrl+V elsewhere. Not Shift+Insert in
/// terminals: Ghostty, kitty, Alacritty and foot paste the primary selection
/// with it unless their config says otherwise, so the dictation was lost.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
pub(crate) fn wayland_keys(class: &str, tags: &[String]) -> &'static [&'static str] {
    // An editor's own key first, even if a window rule tags it a terminal:
    // Ctrl+Shift+V opens VS Code's Markdown preview.
    if is_editor(class) {
        &["-M", "shift", "-k", "Insert", "-m", "shift"]
    } else if is_terminal(class, tags) {
        &["-M", "ctrl", "-M", "shift", "-k", "v", "-m", "shift", "-m", "ctrl"]
    } else {
        &["-M", "ctrl", "-k", "v", "-m", "ctrl"]
    }
}

/// xdotool's paste key on X11: Ctrl+Shift+V in terminals.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
pub(crate) fn x11_key(class: &str, tags: &[String]) -> &'static str {
    if is_editor(class) {
        "shift+Insert"
    } else if is_terminal(class, tags) {
        "ctrl+shift+v"
    } else {
        "ctrl+v"
    }
}

/// Which of the clipboard's types (`wl-paste --list-types`) to keep and put
/// back: a picture's; copied files' (a file manager's, which offers them as
/// text too: kept as text, they'd paste as their paths); else plain text (a
/// browser offers its HTML first, which would come back as markup); else the
/// first.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
pub(crate) fn kept_type(types: &str) -> Option<&str> {
    let types: Vec<&str> = types.lines().map(str::trim).filter(|t| !t.is_empty()).collect();
    let has = |want: &str| types.iter().find(|t| t.eq_ignore_ascii_case(want)).copied();
    types.iter().find(|t| t.starts_with("image/")).copied()
        .or_else(|| has("x-special/gnome-copied-files"))
        // A file manager's (a browser's link comes with its HTML).
        .or_else(|| has("text/uri-list").filter(|_| has("text/html").is_none()))
        .or_else(|| {
            ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "TEXT", "STRING"]
                .iter()
                .find_map(|want| types.iter().find(|t| t.eq_ignore_ascii_case(want)).copied())
        })
        .or_else(|| types.first().copied())
}

#[cfg(not(any(windows, target_os = "macos")))]
mod linux {
    //! wl-clipboard + wtype on Wayland, xclip (or xsel) + xdotool on X11.

    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    use localflow_core::Part;

    use super::{Key, Pasted, kept_type, wayland_keys, x11_key};
    use crate::project::file_uri;
    use crate::target::hyprland_window;
    use crate::{command, output, run, which};

    fn wayland() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some() && which("wl-copy").is_some()
    }

    /// Run `cmd` with `input` on stdin. The clipboard tools stay behind to
    /// serve the clipboard, so their output isn't waited for.
    fn feed(cmd: &mut Command, input: &[u8]) -> bool {
        let Ok(mut child) = cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
            return false;
        };
        let wrote = child.stdin.take().is_some_and(|mut s| s.write_all(input).is_ok());
        child.wait().is_ok_and(|s| s.success()) && wrote
    }

    fn quiet(cmd: &mut Command) -> bool {
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    }

    fn bytes(cmd: &mut Command) -> Vec<u8> {
        run(cmd, Duration::from_secs(2)).filter(|o| o.status.success()).map(|o| o.stdout).unwrap_or_default()
    }

    fn sleep(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    /// A new file only you can read, with `data` (a stale one is replaced).
    fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::remove_file(path);
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?.write_all(data)
    }

    /// While a restore is to come, the clipboard it puts back is kept here
    /// ("clipboard", its type in "clipboard.type") with what the paste left
    /// on the clipboard ("clipboard.pasted"). A dictation pasted before the
    /// restore puts back yours, not the dictation before it.
    fn pending_file() -> PathBuf {
        crate::paths::run_dir().join("clipboard")
    }

    /// Which paste the pending files belong to ("clipboard.token"): the
    /// restore of a paste whose files a newer paste took over neither runs
    /// (the newer one's might be between its copy and its keys, with the same
    /// text) nor removes them. Each paste's token is new.
    fn new_token() -> String {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        format!("{}-{nanos}", std::process::id())
    }

    /// A paste that took over the pending files: if it ends before its own
    /// restore is set up (a failed paste), they're removed, so your old
    /// clipboard isn't left in a file.
    struct Claim {
        token: Option<String>,
    }

    impl Claim {
        fn take(token: &str) -> Claim {
            let ok = write_private(&pending_file().with_extension("token"), token.as_bytes()).is_ok();
            Claim { token: ok.then(|| token.to_string()) }
        }

        fn none() -> Claim {
            Claim { token: None }
        }

        /// Its restore is set up: the restore removes the files.
        fn handed_on(mut self) {
            self.token = None;
        }
    }

    impl Drop for Claim {
        fn drop(&mut self) {
            let file = pending_file();
            if self.token.as_deref().is_some_and(|t| std::fs::read(file.with_extension("token")).ok().as_deref() == Some(t.as_bytes())) {
                for ext in ["", "type", "pasted", "token"] {
                    let _ = std::fs::remove_file(if ext.is_empty() { file.clone() } else { file.with_extension(ext) });
                }
            }
        }
    }

    /// (clipboard, type) a restore still to come will put back, if `now` (the
    /// clipboard) is what that paste left there, and it's recent.
    fn pending_old(now: &[u8]) -> Option<(Vec<u8>, String)> {
        let file = pending_file();
        let pasted = file.with_extension("pasted");
        let age = std::fs::metadata(&pasted).and_then(|m| m.modified()).ok()?.elapsed().ok()?;
        if age > Duration::from_secs(10) || std::fs::read(&pasted).ok()? != now {
            return None;
        }
        Some((std::fs::read(&file).ok()?, std::fs::read_to_string(file.with_extension("type")).ok()?))
    }

    /// Put the old clipboard back in a second, from a process of its own, so
    /// it happens even if this one exits first; only if the clipboard (read
    /// with `get`, a command line of fixed words) still holds `pasted`, so
    /// your copy, or a newer paste, isn't overwritten.
    fn restore_later(old: &[u8], old_type: &str, pasted: &[u8], token: &str, get: &str, copy: &[&str]) {
        if old.is_empty() {
            return;
        }
        let pending = pending_file();
        // Without the pending files (no private run folder), the restore
        // still runs, with no token to check: a newer paste can't take it
        // over, but the clipboard check below still holds.
        let tracked = crate::paths::make_run_dir().is_ok()
            && write_private(&pending, old)
                .and_then(|_| write_private(&pending.with_extension("type"), old_type.as_bytes()))
                .and_then(|_| write_private(&pending.with_extension("pasted"), pasted))
                .and_then(|_| write_private(&pending.with_extension("token"), token.as_bytes()))
                .is_ok();
        let token = if tracked { token } else { "" };
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let file = std::env::temp_dir().join(format!("localflow-clipboard-{}-{nanos}", std::process::id()));
        let pasted_file = file.with_extension("pasted");
        if write_private(&file, old).and_then(|_| write_private(&pasted_file, pasted)).is_err() {
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::remove_file(&pasted_file);
            return;
        }
        // Only while no newer paste took the pending files over (their
        // token; none when they couldn't be written), and only if the
        // clipboard still holds what was pasted: compared as text, with a "."
        // so trailing newlines count (no cmp: diffutils isn't always
        // installed). Then the pending files go, restored or not.
        // Under the lock a paste holds (paste_lock; flock, where it's
        // installed), so it can't land between a newer paste's copy and its
        // keys. The copy doesn't keep it (wl-copy stays running).
        let script = r#"sleep 1
old=$1 pasted=$2 pending=$3 token=$4 get=$5 lock=$6
shift 6
set -f
if [ -n "$lock" ] && (: >>"$lock") 2>/dev/null; then
    exec 9>>"$lock"
    flock 9 2>/dev/null
fi
if [ -z "$token" ] || [ "$(cat "$pending.token" 2>/dev/null)" = "$token" ]; then
    if [ "$($get 9>&-; echo .)" = "$(cat "$pasted"; echo .)" ]; then
        "$@" <"$old" 9>&-
    fi
    [ -z "$token" ] || rm -f "$pending" "$pending.type" "$pending.pasted" "$pending.token"
fi
rm -f "$old" "$pasted""#;
        let mut cmd = command("sh");
        let lock = if tracked { pending.with_extension("lock") } else { PathBuf::new() };
        cmd.arg("-c").arg(script).arg("sh").arg(&file).arg(&pasted_file).arg(&pending).arg(token).arg(get).arg(&lock).args(copy);
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let _ = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }

    /// Held while a paste sets the clipboard and presses its keys; a
    /// restore takes it too (flock on the same file): neither lands in the
    /// other. None without the run folder.
    fn paste_lock() -> Option<std::fs::File> {
        let dir = crate::paths::make_run_dir().ok()?;
        let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("clipboard.lock")).ok()?;
        file.lock().ok()?;
        Some(file)
    }

    pub fn paste(parts: &[Part]) -> Pasted {
        let _lock = paste_lock();
        if wayland() {
            return paste_wayland(parts);
        }
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            // Without wl-clipboard, X11's keys (xdotool) only reach XWayland
            // programs, so the text would seem pasted and be lost. Leave it on
            // the clipboard (what the pill then says).
            crate::paths::warn("wl-copy isn't installed (wl-clipboard, with wtype): the text is on the clipboard");
            let text: String = parts.iter().map(|p| match p { Part::Text(t) | Part::File(t) => t.as_str() }).collect();
            let copied = std::env::var_os("DISPLAY").is_some()
                && which("xclip").is_some()
                && feed(command("xclip").args(["-selection", "clipboard"]), text.as_bytes());
            return if copied { Pasted::OnClipboard } else { Pasted::No };
        }
        if std::env::var_os("DISPLAY").is_some() { paste_x11(parts) } else { Pasted::No }
    }

    /// The focused window as Hyprland describes it (empty elsewhere).
    fn active_hyprland_window() -> crate::target::Window {
        if which("hyprctl").is_none() {
            return crate::target::Window::default();
        }
        hyprland_window(&output(command("hyprctl").args(["activewindow", "-j"]), Duration::from_secs(2)))
    }

    /// Send X11 keys (xdotool) rather than Wayland ones: the window runs under
    /// XWayland and xdotool can reach it.
    fn x11_keys_for(window: &crate::target::Window) -> bool {
        window.xwayland && std::env::var_os("DISPLAY").is_some() && which("xdotool").is_some()
    }

    /// An XWayland window xdotool can't reach: wtype's keys would arrive as
    /// other keys (Ctrl+V typed digits in Ghostex), so none are sent. `then`
    /// says what happens instead, for the log.
    fn unreachable_x11(window: &crate::target::Window, then: &str) -> bool {
        if !window.xwayland || x11_keys_for(window) {
            return false;
        }
        let why = if which("xdotool").is_none() { "xdotool isn't installed" } else { "DISPLAY isn't set" };
        crate::paths::warn(format_args!("{} runs under XWayland and {why}: {then} (install xdotool to paste there)", window.app));
        true
    }

    fn paste_wayland(parts: &[Part]) -> Pasted {
        let types = output(command("wl-paste").arg("--list-types"), Duration::from_secs(2));
        // A password manager's secret (KDE's marker) isn't kept: not written
        // to a file, not put back.
        let secret = types.lines().any(|t| t.trim() == "x-kde-passwordManagerHint");
        let mut old_type = if secret { String::new() } else { kept_type(&types).unwrap_or_default().to_string() };
        let mut old = if old_type.is_empty() { vec![] } else { bytes(command("wl-paste").args(["--no-newline", "--type", &old_type])) };
        let token = new_token();
        // What of ours the clipboard holds, and the command that reads it
        // back (for the restore's check): the dictation before, whose restore
        // this paste takes over, then each part pasted.
        let mut ours: Option<(Vec<u8>, String)> = None;
        let claim = match pending_old(&old) {
            Some((pending, pending_type)) => {
                ours = Some((old.clone(), format!("wl-paste --no-newline --type {old_type}")));
                (old, old_type) = (pending, pending_type);
                Claim::take(&token)
            }
            None => Claim::none(),
        };
        let window = active_hyprland_window();
        // An XWayland window gets X11 keys: wtype's keymap doesn't reach it,
        // so its Ctrl+V arrives as another key and nothing is pasted.
        let x11 = x11_keys_for(&window);
        let keys = wayland_keys(&window.app, &window.tags);
        let x_key = x11_key(&window.app, &window.tags);
        if unreachable_x11(&window, "the text is on the clipboard") {
            // All of it, as one text: a part at a time, only the first would stay.
            let text: String = parts.iter().map(|p| match p { Part::Text(t) | Part::File(t) => t.as_str() }).collect();
            return if feed(&mut command("wl-copy"), text.as_bytes()) { Pasted::OnClipboard } else { Pasted::No };
        }
        if !window.app.is_empty() {
            crate::paths::info(format_args!(
                "pasting into {:?}{}{} with {}",
                window.app,
                if window.xwayland { " (XWayland)" } else { "" },
                if window.tags.is_empty() { String::new() } else { format!(" tagged {}", window.tags.join(",")) },
                if x11 { format!("xdotool {x_key}") } else { format!("wtype {}", keys.join(" ")) },
            ));
        }
        let restore = |ours: &Option<(Vec<u8>, String)>| {
            if let Some((pasted, get)) = ours {
                restore_later(&old, &old_type, pasted, &token, get, &["wl-copy", "--type", &old_type]);
            }
        };
        for (i, part) in parts.iter().enumerate() {
            let (data, get) = match part {
                Part::File(path) => (format!("{}\r\n", file_uri(path.as_ref())).into_bytes(), "wl-paste --no-newline --type text/uri-list"),
                Part::Text(text) => (text.as_bytes().to_vec(), "wl-paste --no-newline"),
            };
            let set = match part {
                Part::File(_) => feed(command("wl-copy").args(["--type", "text/uri-list"]), &data),
                Part::Text(_) => feed(&mut command("wl-copy"), &data),
            };
            if !set {
                // The keys would paste what was there before. If that's
                // ours, yours still goes back.
                restore(&ours);
                claim.handed_on();
                return if i == 0 { Pasted::No } else { Pasted::Partly };
            }
            ours = Some((data, get.to_string()));
            sleep(50);
            let sent = if x11 {
                quiet(command("xdotool").args(["key", "--clearmodifiers", x_key]))
            } else {
                quiet(command("wtype").args(keys))
            };
            if !sent {
                return Pasted::OnClipboard;
            }
            if i + 1 < parts.len() {
                sleep(300); // let the app read the clipboard before it changes
            }
        }
        restore(&ours);
        claim.handed_on();
        Pasted::Yes
    }

    fn paste_x11(parts: &[Part]) -> Pasted {
        let (copy, get, copy_file): (&[&str], &str, &[&str]) = if which("xclip").is_some() {
            (&["xclip", "-selection", "clipboard", "-in"], "xclip -selection clipboard -out",
             &["xclip", "-selection", "clipboard", "-t", "text/uri-list", "-in"])
        } else if which("xsel").is_some() {
            // xsel can't label the type: file references go in as text
            (&["xsel", "--clipboard", "--input"], "xsel --clipboard --output", &[])
        } else {
            return Pasted::No;
        };
        let words: Vec<&str> = get.split(' ').collect();
        let mut old = bytes(command(words[0]).args(&words[1..]));
        let token = new_token();
        // What of ours the clipboard holds, and the command that reads it
        // back, as in paste_wayland.
        let mut ours: Option<(Vec<u8>, &str)> = None;
        let claim = match pending_old(&old) {
            Some((pending, _)) => {
                ours = Some((std::mem::replace(&mut old, pending), get));
                Claim::take(&token)
            }
            None => Claim::none(),
        };
        let restore = |ours: &Option<(Vec<u8>, &str)>| {
            if let Some((pasted, pasted_get)) = ours {
                restore_later(&old, "", pasted, &token, pasted_get, copy);
            }
        };
        let class = output(command("xdotool").args(["getactivewindow", "getwindowclassname"]), Duration::from_secs(2));
        let key = x11_key(class.trim(), &[]);
        for (i, part) in parts.iter().enumerate() {
            let (data, set) = match part {
                Part::File(path) if !copy_file.is_empty() => {
                    let data = format!("{}\r\n", file_uri(path.as_ref())).into_bytes();
                    let set = feed(command(copy_file[0]).args(&copy_file[1..]), &data);
                    ((data, "xclip -selection clipboard -t text/uri-list -out"), set)
                }
                Part::File(text) | Part::Text(text) => {
                    let set = feed(command(copy[0]).args(&copy[1..]), text.as_bytes());
                    ((text.as_bytes().to_vec(), get), set)
                }
            };
            if !set {
                // The keys would paste what was there before. If that's
                // ours, yours still goes back.
                restore(&ours);
                claim.handed_on();
                return if i == 0 { Pasted::No } else { Pasted::Partly };
            }
            ours = Some(data);
            sleep(50);
            if !quiet(command("xdotool").args(["key", "--clearmodifiers", key])) {
                return Pasted::OnClipboard;
            }
            if i + 1 < parts.len() {
                sleep(300);
            }
        }
        restore(&ours);
        claim.handed_on();
        Pasted::Yes
    }

    pub fn press_key(key: Key) -> bool {
        let name = match key {
            Key::Enter => "Return",
            Key::Escape => "Escape",
        };
        let window = if std::env::var_os("WAYLAND_DISPLAY").is_some() { active_hyprland_window() } else { Default::default() };
        if x11_keys_for(&window) {
            quiet(command("xdotool").args(["key", "--clearmodifiers", name]))
        } else if unreachable_x11(&window, "the key wasn't pressed") {
            false
        } else if std::env::var_os("WAYLAND_DISPLAY").is_some() && which("wtype").is_some() {
            quiet(command("wtype").args(["-k", name]))
        } else if std::env::var_os("DISPLAY").is_some() {
            quiet(command("xdotool").args(["key", "--clearmodifiers", name]))
        } else {
            false
        }
    }

    fn text(cmd: &mut Command) -> String {
        String::from_utf8_lossy(&bytes(cmd)).into_owned()
    }

    pub fn selected_text() -> Vec<String> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() && which("wl-paste").is_some() {
            return vec![text(command("wl-paste").args(["--primary", "--no-newline"])), text(command("wl-paste").arg("--no-newline"))];
        }
        if which("xclip").is_some() {
            return ["primary", "clipboard"].map(|s| text(command("xclip").args(["-o", "-selection", s]))).to_vec();
        }
        ["-p", "-b"].map(|flag| text(command("xsel").args(["-o", flag]))).to_vec()
    }

    pub fn clipboard_get() -> Option<String> {
        if wayland() {
            return run(command("wl-paste").arg("--no-newline"), Duration::from_secs(2))
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        }
        let get: &[&str] = if which("xclip").is_some() { &["xclip", "-selection", "clipboard", "-out"] } else { &["xsel", "--clipboard", "--output"] };
        run(command(get[0]).args(&get[1..]), Duration::from_secs(2))
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    }

    pub fn clipboard_set(text: &str) -> bool {
        if wayland() {
            return feed(&mut command("wl-copy"), text.as_bytes());
        }
        if which("xclip").is_some() {
            return feed(command("xclip").args(["-selection", "clipboard", "-in"]), text.as_bytes());
        }
        feed(command("xsel").args(["--clipboard", "--input"]), text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_keys_by_window() {
        let tags = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let ctrl_shift_v = ["-M", "ctrl", "-M", "shift", "-k", "v", "-m", "shift", "-m", "ctrl"];
        assert_eq!(wayland_keys("brave-browser", &[]), ["-M", "ctrl", "-k", "v", "-m", "ctrl"]);
        assert_eq!(wayland_keys("com.mitchellh.ghostty", &tags(&["terminal*"])), ctrl_shift_v);
        // Without Omarchy's tag (another compositor setup), by the class.
        assert_eq!(wayland_keys("com.mitchellh.ghostty", &[]), ctrl_shift_v);
        assert_eq!(wayland_keys("kitty", &[]), ctrl_shift_v);
        assert_eq!(wayland_keys("whatever", &tags(&["terminal"])), ctrl_shift_v);
        assert_eq!(wayland_keys("Cursor", &[])[3], "Insert");
        assert_eq!(wayland_keys("cursor-notes", &tags(&["terminals-not"]))[3], "v");
        assert_eq!(x11_key("com.mitchellh.ghostty", &[]), "ctrl+shift+v");
        // Editors keep their key even when tagged a terminal.
        assert_eq!(wayland_keys("code", &tags(&["terminal*"]))[3], "Insert");
        // Terminals by their whole class, not a word inside another app's.
        for t in ["Alacritty", "foot", "org.wezfurlong.wezterm", "org.gnome.Terminal", "gnome-terminal-server",
                  "xfce4-terminal", "org.kde.konsole", "org.gnome.Console", "org.gnome.Ptyxis", "dev.warp.Warp",
                  "XTerm", "URxvt", "st-256color", "com.gexperts.Tilix"] {
            assert_eq!(x11_key(t, &[]), "ctrl+shift+v", "{t}");
        }
        for app in ["app.drey.Warp", "Thermald-gui", "determination", "org.gnome.TextEditor", "steam"] {
            assert_eq!(wayland_keys(app, &[])[3], "v", "{app}");
        }
        assert_eq!(x11_key("Alacritty", &[]), "ctrl+shift+v");
        assert_eq!(x11_key("Code", &[]), "shift+Insert");
        assert_eq!(x11_key("firefox", &[]), "ctrl+v");
        // An XWayland terminal Hyprland tags, under a class we don't know.
        assert_eq!(x11_key("my-term-app", &tags(&["terminal*"])), "ctrl+shift+v");
        assert_eq!(x11_key("Code", &tags(&["terminal*"])), "shift+Insert");
        // Ghostex is tagged a terminal, but its message box pastes with Ctrl+V.
        assert_eq!(x11_key("ghostex", &tags(&["terminal*"])), "ctrl+v");
        assert_eq!(wayland_keys("ghostex", &tags(&["terminal*"]))[3], "v");
        // Under whatever class it reports.
        for class in ["Ghostex", "com.ghostex.app", "ghostex-desktop"] {
            assert_eq!(wayland_keys(class, &tags(&["terminal*"]))[3], "v", "{class}");
            assert_eq!(x11_key(class, &tags(&["terminal*"])), "ctrl+v", "{class}");
        }
    }

    #[test]
    fn clipboard_type_kept() {
        // Firefox: HTML first, then plain text.
        let firefox = "text/html\ntext/_moz_htmlcontext\ntext/plain;charset=utf-8\ntext/plain\nUTF8_STRING\n";
        assert_eq!(kept_type(firefox), Some("text/plain;charset=utf-8"));
        assert_eq!(kept_type("text/html\nTEXT\nSTRING\n"), Some("TEXT"));
        assert_eq!(kept_type("text/html\nimage/png\ntext/plain\n"), Some("image/png"));
        assert_eq!(kept_type("x-special/gnome-copied-files\ntext/uri-list\n"), Some("x-special/gnome-copied-files"));
        // Dolphin's and Nautilus's copied files stay files, not their paths as text.
        assert_eq!(kept_type("text/uri-list\ntext/plain;charset=utf-8\ntext/plain\n"), Some("text/uri-list"));
        assert_eq!(kept_type("text/plain\nx-special/gnome-copied-files\ntext/uri-list\n"), Some("x-special/gnome-copied-files"));
        // A link copied in a browser stays text.
        assert_eq!(kept_type("text/html\ntext/uri-list\ntext/plain\n"), Some("text/plain"));
        assert_eq!(kept_type(""), None);
    }
}
