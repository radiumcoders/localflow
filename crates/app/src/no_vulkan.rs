//! Windows, Vulkan build: whisper.cpp's GPU code needs vulkan-1.dll, which
//! comes with the graphics driver. It's delay-loaded (build.rs), so localflow
//! also starts on a computer without one (a VM, a server), and transcribes on
//! the CPU there: when the DLL can't be loaded, this hook gives ggml a
//! vkGetInstanceProcAddr whose vkEnumerateInstanceVersion fails, which ggml
//! takes as "no Vulkan". The cleanup engine's library has the same hook
//! (crates/llm/native/no_vulkan.c).

use std::ffi::{CStr, c_char, c_void};

const DLI_FAIL_LOAD_LIB: u32 = 3;
const DLI_FAIL_GET_PROC: u32 = 4;
const VK_ERROR_INITIALIZATION_FAILED: i32 = -3;

/// delayimp.h's DelayLoadInfo.
#[repr(C)]
#[allow(dead_code)]
pub struct DelayLoadInfo {
    cb: u32,
    pidd: *const c_void,
    ppfn: *mut *const c_void,
    dll: *const c_char,
    by_name: i32,
    /// The function's name when `by_name`, else its ordinal.
    proc_name: *const c_char,
    hmod: *mut c_void,
    pfn: *const c_void,
    last_error: u32,
}

type Hook = unsafe extern "system" fn(u32, *const DelayLoadInfo) -> *const c_void;

/// Read by the delay-load helper (delayimp.lib) when loading vulkan-1.dll, or
/// a function from it, fails.
#[used]
#[unsafe(no_mangle)]
pub static __pfnDliFailureHook2: Hook = no_vulkan;

unsafe extern "system" fn enumerate_instance_version(_version: *mut u32) -> i32 {
    VK_ERROR_INITIALIZATION_FAILED
}

unsafe extern "system" fn get_instance_proc_addr(_instance: *const c_void, name: *const c_char) -> *const c_void {
    if !name.is_null() && unsafe { CStr::from_ptr(name) }.to_bytes() == b"vkEnumerateInstanceVersion" {
        return enumerate_instance_version as *const c_void;
    }
    std::ptr::null()
}

/// Any other Vulkan function ggml imports directly (only called once Vulkan
/// has started, which it doesn't here): one that fails, rather than a crash
/// if that changes. Safe for any signature on x64: the caller cleans up.
unsafe extern "system" fn no_vulkan_call() -> i32 {
    VK_ERROR_INITIALIZATION_FAILED
}

unsafe extern "system" fn no_vulkan(notify: u32, info: *const DelayLoadInfo) -> *const c_void {
    let Some(info) = (unsafe { info.as_ref() }) else { return std::ptr::null() };
    if info.dll.is_null() || !unsafe { CStr::from_ptr(info.dll) }.to_bytes().eq_ignore_ascii_case(b"vulkan-1.dll") {
        return std::ptr::null();
    }
    match notify {
        // Any module that lacks Vulkan's functions: each lookup then fails
        // and comes back here as DLI_FAIL_GET_PROC.
        DLI_FAIL_LOAD_LIB => {
            let exe = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) };
            exe as *const c_void
        }
        DLI_FAIL_GET_PROC if info.by_name != 0 && !info.proc_name.is_null() => {
            match unsafe { CStr::from_ptr(info.proc_name) }.to_bytes() {
                b"vkGetInstanceProcAddr" => get_instance_proc_addr as *const c_void,
                name if name.starts_with(b"vk") => no_vulkan_call as *const c_void,
                _ => std::ptr::null(),
            }
        }
        _ => std::ptr::null(),
    }
}
