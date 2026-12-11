//! Windows: the focused window, the clipboard and paste keys, and the
//! keyboard hook.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use localflow_core::Part;
use windows_sys::Win32::Foundation::{CloseHandle, GlobalFree, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, keybd_event};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, KBDLLHOOKSTRUCT, MSG, SetWindowsHookExW, TranslateMessage,
};

use crate::handoff;
use crate::hotkey::HotkeyEvent;
use crate::paste::Pasted;
use crate::target::Window;

const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_ESCAPE: u32 = 0x1B;
const VK_SPACE: u32 = 0x20;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

// --- The focused window ------------------------------------------------------

pub fn focused_window() -> Window {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return Window::default();
        }
        let mut title = vec![0u16; GetWindowTextLengthW(hwnd).max(0) as usize + 1];
        let n = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let mut app = String::new();
        let process = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
        if !process.is_null() {
            let (mut buf, mut size) = (vec![0u16; 1024], 1024u32);
            if QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut size) != 0 {
                let exe = PathBuf::from(String::from_utf16_lossy(&buf[..size as usize]));
                app = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            }
            CloseHandle(process);
        }
        Window { app, title: String::from_utf16_lossy(&title[..n]), pid: Some(pid), tags: vec![], xwayland: false }
    }
}

/// Every process: its id, its parent's, and its program file ("claude.exe").
pub fn processes() -> Vec<(u32, u32, String)> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    let mut out = vec![];
    // SAFETY: a snapshot handle, walked with a correctly sized entry, then closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            out.push((entry.th32ProcessID, entry.th32ParentProcessID, String::from_utf16_lossy(&entry.szExeFile[..len])));
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    out
}

/// The foreground window's handle ("0" when no window has focus).
pub fn foreground() -> Option<String> {
    Some((unsafe { GetForegroundWindow() } as usize).to_string())
}

// --- Clipboard and keys --------------------------------------------------------

fn open_clipboard() -> bool {
    for _ in 0..20 {
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

pub fn clipboard_get() -> Option<String> {
    if !open_clipboard() {
        return None;
    }
    unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT);
        let text = if handle.is_null() {
            None
        } else {
            let p = GlobalLock(handle) as *const u16;
            let text = (!p.is_null()).then(|| {
                let len = (0..).take_while(|&i| *p.add(i) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
            });
            GlobalUnlock(handle);
            text
        };
        CloseClipboard();
        text
    }
}

/// `data` in global memory, as the clipboard takes it (null if it can't be had).
fn global(data: &[u8]) -> HGLOBAL {
    unsafe {
        let mem = GlobalAlloc(0x0002, data.len()); // GMEM_MOVEABLE
        if mem.is_null() {
            return mem;
        }
        let p = GlobalLock(mem) as *mut u8;
        if p.is_null() {
            GlobalFree(mem);
            return std::ptr::null_mut();
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        GlobalUnlock(mem);
        mem
    }
}

fn set_data(format: u32, data: &[u8]) -> bool {
    let mem = global(data);
    if mem.is_null() {
        return false;
    }
    unsafe {
        if !open_clipboard() {
            GlobalFree(mem);
            return false;
        }
        EmptyClipboard();
        let ok = !SetClipboardData(format, mem).is_null(); // the clipboard owns `mem` now
        if !ok {
            GlobalFree(mem);
        }
        CloseClipboard();
        ok
    }
}

/// Text on the clipboard, with Windows' line endings.
pub fn clipboard_set(text: &str) -> bool {
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    set_data(CF_UNICODETEXT, &wide(&text).iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>())
}

/// Files on the clipboard, as Explorer's Copy puts them (CF_HDROP).
fn set_files(paths: &[&Path]) -> bool {
    let names: String = paths.iter().map(|p| format!("{}\0", p.display())).collect::<String>() + "\0";
    // DROPFILES: offset of the names, a point, fNC, fWide; then the names in UTF-16.
    let mut data = 20u32.to_le_bytes().to_vec();
    data.extend([0u8; 12]);
    data.extend(1u32.to_le_bytes());
    data.extend(names.encode_utf16().flat_map(|c| c.to_le_bytes()));
    set_data(CF_HDROP, &data)
}

/// The clipboard as it was: each format with its bytes (text, HTML, a
/// picture as CF_DIB, copied files...), to put back after a paste.
type Saved = Vec<(u32, Vec<u8>)>;

/// The most a saved clipboard keeps (formats past it are left out).
const SAVE_LIMIT: usize = 64 << 20;

/// The formats put back after a paste: text, copied files, pictures, HTML
/// and rich text. Not every format: an app that copies lazily (Excel) makes
/// each format only when it's read, and reading them all could take seconds.
/// Handle formats (CF_BITMAP and the like) aren't memory to copy anyway, and
/// Windows makes CF_BITMAP again from CF_DIB.
fn kept_format(format: u32) -> bool {
    // CF_DIB, CF_UNICODETEXT, CF_HDROP, CF_LOCALE, CF_DIBV5
    if matches!(format, 8 | 13 | 15 | 16 | 17) {
        return true;
    }
    if format < 0xC000 {
        return false;
    }
    let mut name = [0u16; 64];
    let n = unsafe { GetClipboardFormatNameW(format, name.as_mut_ptr(), name.len() as i32) }.max(0) as usize;
    matches!(
        String::from_utf16_lossy(&name[..n]).as_str(),
        "PNG" | "HTML Format" | "Rich Text Format" | "Shell IDList Array" | "FileNameW" | "Preferred DropEffect"
    )
}

/// How long saving the clipboard's other formats may take: a hung app that
/// copied lazily can't hold up the paste. Its text is saved first, whatever
/// the time (Office makes HTML and RTF before it, and those can be slow).
const SAVE_TIME: Duration = Duration::from_millis(500);

/// Formats a password manager adds to a secret it copies, to keep it out of
/// clipboard history and viewers.
const SECRET_MARKERS: [&str; 3] =
    ["ExcludeClipboardContentFromMonitorProcessing", "CanIncludeInClipboardHistory", "Clipboard Viewer Ignore"];

/// The clipboard holds a secret (the clipboard is open).
fn secret() -> bool {
    SECRET_MARKERS.iter().any(|name| unsafe {
        let format = windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW(wide(name).as_ptr());
        format != 0 && IsClipboardFormatAvailable(format) != 0
    })
}

/// Everything on the clipboard held in memory (None if it can't be opened).
/// Nothing for a secret: it isn't kept, written to disk or put back (with
/// its markers lost, it would land in clipboard history); the password
/// manager that copied it clears it anyway.
fn clipboard_save() -> Option<Saved> {
    if !open_clipboard() {
        return None;
    }
    if secret() {
        unsafe { CloseClipboard() };
        return Some(vec![]);
    }
    let (mut saved, mut total) = (vec![], 0);
    let mut keep = |format: u32| unsafe {
        let handle = GetClipboardData(format);
        let size = if handle.is_null() { 0 } else { GlobalSize(handle) };
        if size > 0 && total + size <= SAVE_LIMIT {
            let p = GlobalLock(handle) as *const u8;
            if !p.is_null() {
                saved.push((format, std::slice::from_raw_parts(p, size).to_vec()));
                total += size;
                GlobalUnlock(handle);
            }
        }
    };
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 {
            keep(CF_UNICODETEXT);
        }
        let start = std::time::Instant::now();
        let mut format = EnumClipboardFormats(0);
        while format != 0 && start.elapsed() < SAVE_TIME {
            if format != CF_UNICODETEXT && kept_format(format) {
                keep(format);
            }
            format = EnumClipboardFormats(format);
        }
        CloseClipboard();
    }
    Some(saved)
}

/// Put a saved clipboard back (an empty one is left alone: what was pasted
/// stays, to paste again).
fn clipboard_restore(saved: &Saved) -> bool {
    if saved.is_empty() || !open_clipboard() {
        return false;
    }
    unsafe {
        EmptyClipboard();
        for (format, data) in saved {
            let mem = global(data);
            if !mem.is_null() && SetClipboardData(*format, mem).is_null() {
                GlobalFree(mem);
            }
        }
        CloseClipboard();
    }
    true
}

/// A saved clipboard as bytes, for the run folder's file (handoff.rs):
/// each format's number, length and bytes.
fn encode(saved: &Saved) -> Vec<u8> {
    let mut out = vec![];
    for (format, data) in saved {
        out.extend(format.to_le_bytes());
        out.extend((data.len() as u64).to_le_bytes());
        out.extend(data);
    }
    out
}

fn decode(mut bytes: &[u8]) -> Option<Saved> {
    let mut saved = vec![];
    while !bytes.is_empty() {
        let format = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?);
        let len = usize::try_from(u64::from_le_bytes(bytes.get(4..12)?.try_into().ok()?)).ok()?;
        let data = bytes.get(12..12usize.checked_add(len)?)?;
        saved.push((format, data.to_vec()));
        bytes = &bytes[12 + len..];
    }
    Some(saved)
}

/// What's on the clipboard, to tell later whether it changed: its text, or
/// (none: files, a picture) its sequence number. Compared as text, a
/// clipboard manager or a remote desktop that takes the same text over
/// doesn't count as a change.
fn left() -> Vec<u8> {
    match clipboard_get() {
        Some(text) => text.into_bytes(),
        None => format!("\0{}", sequence()).into_bytes(),
    }
}

fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// Press a key with `modifiers` held.
fn press(vk: u8, modifiers: &[u16]) {
    unsafe {
        for &m in modifiers {
            keybd_event(m as u8, 0, 0, 0);
        }
        keybd_event(vk, 0, 0, 0);
        keybd_event(vk, 0, 2, 0); // KEYEVENTF_KEYUP
        for &m in modifiers.iter().rev() {
            keybd_event(m as u8, 0, 2, 0);
        }
    }
}

pub fn press_key(key: crate::paste::Key) -> bool {
    press(match key {
        crate::paste::Key::Enter => 0x0D, // VK_RETURN
        crate::paste::Key::Escape => VK_ESCAPE as u8,
    }, &[]);
    true
}

fn held(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(i32::from(vk)) as u16 & 0x8000 != 0 }
}

/// Wait (up to 2 s) for Ctrl, Shift and Alt to be let go: a tap to stop
/// finishes a short dictation while the hotkey's keys are still down, and
/// Ctrl+V with Shift held is another shortcut in many programs.
fn wait_for_modifiers() {
    for _ in 0..100 {
        if ![VK_CONTROL, VK_SHIFT, VK_MENU].iter().any(|&vk| held(vk)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Put the old clipboard back in a second, if the clipboard still holds what
/// the paste `left` and no newer paste took the restore over (`tracked`:
/// the run folder's files were written).
fn restore_later(old: Saved, left_then: Vec<u8>, token: String, tracked: bool) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        let _lock = handoff::lock();
        if !tracked || handoff::ours(&token) {
            if left() == left_then {
                clipboard_restore(&old);
            }
            if tracked {
                handoff::clear(&token);
            }
        }
    });
}

pub fn paste(parts: &[Part]) -> Pasted {
    let _lock = handoff::lock();
    let token = handoff::new_token();
    let before = sequence();
    // Yours: on the clipboard now, or, while an earlier paste's restore is
    // still to come and the clipboard holds what it left, what that one
    // would have put back.
    let mut took_over = false;
    let old = clipboard_save().map(|now| {
        let earlier = handoff::take_over(&left(), &token);
        took_over = earlier.is_some();
        earlier.and_then(|bytes| decode(&bytes)).unwrap_or(now)
    });
    wait_for_modifiers();
    let mut pasted = Pasted::Yes;
    for (i, part) in parts.iter().enumerate() {
        let set = match part {
            Part::File(path) => set_files(&[Path::new(path)]),
            Part::Text(text) => clipboard_set(text),
        };
        if !set {
            // Another program holds the clipboard: Ctrl+V would paste
            // whatever was there.
            pasted = if i == 0 { Pasted::No } else { Pasted::Partly };
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        press(b'V', &[VK_CONTROL]);
        if i + 1 < parts.len() {
            std::thread::sleep(Duration::from_millis(300)); // let the app read the clipboard before it changes
        }
    }
    // Yours goes back if the paste changed the clipboard (even a part, or
    // one emptied by a set that failed), or holds an earlier paste's.
    if let Some(old) = old.filter(|_| took_over || sequence() != before) {
        let left = left();
        let tracked = handoff::hand_over(&encode(&old), &left, &token);
        restore_later(old, left, token, tracked);
    }
    pasted
}

pub fn selected_text() -> Vec<String> {
    // Wait for the learn key's modifiers to be let go, or the copy is Ctrl+Alt+C.
    for _ in 0..100 {
        if ![VK_SHIFT, VK_CONTROL, VK_MENU, 0x5B, 0x5C].iter().any(|&vk| held(vk)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // In a terminal no copy key is safe: Ctrl+C with nothing selected stops
    // what's running (and clears Claude Code's prompt), and Windows Terminal
    // passes an unused Ctrl+Shift+C on as the same ^C. There, what you
    // copied yourself is what's read.
    if crate::target::is_terminal(&focused_window().app) {
        return vec![clipboard_get().unwrap_or_default().replace("\r\n", "\n")];
    }
    // A paste's restore can't land in the middle (it compares the text, so
    // it still applies once this puts the clipboard back).
    let _lock = handoff::lock();
    let saved = clipboard_save();
    let old = clipboard_get();
    let before = sequence();
    press(b'C', &[VK_CONTROL]);
    std::thread::sleep(Duration::from_millis(250));
    let new = clipboard_get();
    // Put back only if the copy changed it (with nothing selected, many apps
    // copy nothing).
    if let Some(saved) = saved.as_ref().filter(|_| sequence() != before) {
        clipboard_restore(saved);
    }
    [new, old].map(|t| t.unwrap_or_default().replace("\r\n", "\n")).to_vec()
}

// --- The hotkey ------------------------------------------------------------------

struct Hook {
    tx: Sender<HotkeyEvent>,
    recording: Arc<AtomicBool>,
    test_injected: bool,
}

static HOOK: Mutex<Option<Hook>> = Mutex::new(None);
static HELD: AtomicBool = AtomicBool::new(false);
static LEARN_HELD: AtomicBool = AtomicBool::new(false);

/// Our keys, or None to pass the key on.
fn on_key(kb: &KBDLLHOOKSTRUCT, down: bool, hook: &Hook) -> Option<HotkeyEvent> {
    let injected = kb.flags & 0x10 != 0 && !hook.test_injected; // LLKHF_INJECTED: tests send keys
    if injected {
        return None;
    }
    let send = |e: HotkeyEvent| {
        let _ = hook.tx.send(e);
    };
    if kb.vkCode == VK_SPACE {
        let (ctrl, shift, alt) = (held(VK_CONTROL), held(VK_SHIFT), held(VK_MENU));
        if down && (HELD.load(Ordering::SeqCst) || (ctrl && shift && !alt)) {
            if !HELD.swap(true, Ordering::SeqCst) {
                send(HotkeyEvent::Press);
            }
            return Some(HotkeyEvent::Press);
        }
        if !down && HELD.swap(false, Ordering::SeqCst) {
            send(HotkeyEvent::Release);
            return Some(HotkeyEvent::Release);
        }
        if down && (LEARN_HELD.load(Ordering::SeqCst) || (ctrl && alt && !shift)) {
            if !LEARN_HELD.swap(true, Ordering::SeqCst) {
                send(HotkeyEvent::Learn);
            }
            return Some(HotkeyEvent::Learn);
        }
        if !down && LEARN_HELD.swap(false, Ordering::SeqCst) {
            return Some(HotkeyEvent::Learn);
        }
    }
    if kb.vkCode == VK_ESCAPE && down && hook.recording.load(Ordering::SeqCst) {
        send(HotkeyEvent::Escape);
        return Some(HotkeyEvent::Escape);
    }
    None
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == 0 {
        let kb = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wparam as u32, 0x100 | 0x104); // WM_KEYDOWN, WM_SYSKEYDOWN
        let ours = HOOK.lock().ok().and_then(|h| h.as_ref().and_then(|h| on_key(kb, down, h)));
        if ours.is_some() {
            return 1; // swallowed
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

pub fn listen(tx: Sender<HotkeyEvent>, recording: Arc<AtomicBool>) -> Result<(), String> {
    let test_injected = std::env::var_os("DICTATE_TEST_INJECTED").is_some();
    *HOOK.lock().unwrap() = Some(Hook { tx: tx.clone(), recording, test_injected });
    unsafe {
        let hook = SetWindowsHookExW(13, Some(hook_proc), GetModuleHandleW(std::ptr::null()), 0); // WH_KEYBOARD_LL
        if hook.is_null() {
            return Err(format!("couldn't install the keyboard hook ({})", std::io::Error::last_os_error()));
        }
        let _ = tx.send(HotkeyEvent::Ready);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut() as HWND, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture (PNG) and text come back after a paste's text replaced them.
    /// On the real clipboard, so only in CI: on yours, formats it doesn't keep
    /// (an Excel copy's own) would be lost.
    #[test]
    fn clipboard_comes_back_whole() {
        if std::env::var_os("CI").is_none() {
            return;
        }
        let Some(yours) = clipboard_save() else { return }; // no clipboard here (a service)
        let picture = unsafe {
            windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW(wide("PNG").as_ptr())
        };
        let pixels: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
        let text: Vec<u8> = wide("copied").iter().flat_map(|c| c.to_le_bytes()).collect();
        let copied = clipboard_restore(&vec![(CF_UNICODETEXT, text), (picture, pixels.clone())]);
        let saved = clipboard_save().unwrap_or_default();
        let dictated = clipboard_set("dictated");
        let between = clipboard_get();
        clipboard_restore(&saved);
        let (back, back_text) = (clipboard_save().unwrap_or_default(), clipboard_get());
        clipboard_restore(&yours);
        assert!(copied && dictated);
        assert_eq!(between.as_deref(), Some("dictated"));
        assert_eq!(back_text.as_deref(), Some("copied"));
        // The memory's size may be rounded up: the picture's bytes come first.
        assert!(back.iter().any(|(f, d)| *f == picture && d.starts_with(&pixels)), "picture lost");
    }

    /// What the run folder's file holds (handoff.rs).
    #[test]
    fn saved_clipboard_round_trips() {
        let saved: Saved = vec![(13, b"t\0e\0".to_vec()), (0xC0F3, vec![]), (8, vec![1; 300])];
        assert_eq!(decode(&encode(&saved)), Some(saved.clone()));
        assert_eq!(decode(&encode(&saved)[..20]), None); // cut short
        assert_eq!(decode(&[]), Some(vec![]));
    }

    #[test]
    fn kept_formats() {
        for f in [8, 13, 15, 16, 17] {
            assert!(kept_format(f), "{f:#x}");
        }
        // CF_TEXT and CF_OEMTEXT come back from CF_UNICODETEXT; handles aren't memory.
        for f in [1, 2, 3, 7, 9, 14, 0x80, 0x200, 0x300] {
            assert!(!kept_format(f), "{f:#x}");
        }
    }
}
