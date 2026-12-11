// Windows, Vulkan build: vulkan-1.dll is delay-loaded (CMakeLists.txt), so
// the library also loads on a computer without a Vulkan driver (a VM, a
// server). There, this hook stands in for the missing loader: ggml's
// vkGetInstanceProcAddr gets a stub whose vkEnumerateInstanceVersion fails,
// which ggml takes as "no Vulkan" and runs on the CPU. The same hook as
// crates/app/src/no_vulkan.rs, for this library's own delay-load helper.

#include <windows.h>
#include <delayimp.h>

#define VK_ERROR_INITIALIZATION_FAILED (-3)

typedef void (*vk_void_function)(void);

static int __stdcall no_enumerate_instance_version(unsigned * version) {
    (void) version;
    return VK_ERROR_INITIALIZATION_FAILED;
}

static vk_void_function __stdcall no_get_instance_proc_addr(void * instance, const char * name) {
    (void) instance;
    if (name && lstrcmpA(name, "vkEnumerateInstanceVersion") == 0) {
        return (vk_void_function) no_enumerate_instance_version;
    }
    return NULL;
}

// Any other Vulkan function ggml imports directly (only called once Vulkan
// has started, which it doesn't here): one that fails, rather than a crash
// if that changes. Safe for any signature on x64: the caller cleans up.
static int __stdcall no_vulkan_call(void) {
    return VK_ERROR_INITIALIZATION_FAILED;
}

static FARPROC WINAPI no_vulkan(unsigned notify, PDelayLoadInfo info) {
    if (lstrcmpiA(info->szDll, "vulkan-1.dll") != 0) {
        return NULL;
    }
    if (notify == dliFailLoadLib) {
        // Any module that lacks Vulkan's functions: each lookup then fails
        // and comes back here as dliFailGetProc.
        return (FARPROC) GetModuleHandleW(NULL);
    }
    if (notify == dliFailGetProc && info->dlp.fImportByName && info->dlp.szProcName) {
        if (lstrcmpA(info->dlp.szProcName, "vkGetInstanceProcAddr") == 0) {
            return (FARPROC) no_get_instance_proc_addr;
        }
        if (info->dlp.szProcName[0] == 'v' && info->dlp.szProcName[1] == 'k') {
            return (FARPROC) no_vulkan_call;
        }
    }
    return NULL;
}

const PfnDliHook __pfnDliFailureHook2 = no_vulkan;
