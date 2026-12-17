//! The four functions of Vulkan's loader the speech engine is linked against, passed on to the loader of
//! this computer, which is looked for when the first of them is called.
//!
//! Linked as usual, the engine would make the whole app need `vulkan-1.dll` (or `libvulkan.so.1`), and
//! where a computer has none the app would not even start. With these the linker needs no library for
//! them, and only the process that hears ([`super::engine`]) ever opens it, after [`available`] said so.

use std::ffi::{CStr, c_char, c_void};
use std::mem::transmute;
use std::sync::OnceLock;

/// What a Vulkan function is until it is cast to what it is.
type Function = Option<unsafe extern "system" fn()>;
type GetProc = unsafe extern "system" fn(*mut c_void, *const c_char) -> Function;
type GetFeatures = unsafe extern "system" fn(*mut c_void, *mut c_void);
type CopyBuffer = unsafe extern "system" fn(*mut c_void, u64, u64, u32, *const c_void);
type InstanceVersion = unsafe extern "system" fn(*mut u32) -> i32;

/// Vulkan 1.2, which the engine needs at least.
const LEAST: u32 = (1 << 22) | (2 << 12);

#[cfg(windows)]
mod system {
    use std::ffi::{CStr, c_char, c_void};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> super::Function;
    }

    /// Only from the system's own folder, where a graphics driver puts it.
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;

    pub(super) fn open() -> *mut c_void {
        let name: Vec<u16> = "vulkan-1.dll\0".encode_utf16().collect();
        // SAFETY: the name is NUL-terminated and lives through the call.
        unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) }
    }

    pub(super) fn find(library: *mut c_void, name: &CStr) -> super::Function {
        // SAFETY: the library is open and stays so; the name is NUL-terminated.
        unsafe { GetProcAddress(library, name.as_ptr()) }
    }
}

#[cfg(not(windows))]
mod system {
    use std::ffi::{CStr, c_char, c_int, c_void};

    unsafe extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    const RTLD_NOW: c_int = 2;

    pub(super) fn open() -> *mut c_void {
        // SAFETY: the name is NUL-terminated.
        unsafe { dlopen(c"libvulkan.so.1".as_ptr(), RTLD_NOW) }
    }

    pub(super) fn find(library: *mut c_void, name: &CStr) -> super::Function {
        // SAFETY: the library is open and stays so; a symbol of it is a function pointer, or null for none.
        unsafe { std::mem::transmute::<*mut c_void, super::Function>(dlsym(library, name.as_ptr())) }
    }
}

/// The loader's functions, once it was opened.
struct Loader {
    get_proc: GetProc,
    get_device_proc: GetProc,
    get_features: GetFeatures,
    copy_buffer: CopyBuffer,
    version: u32,
}

/// The loader of this computer; `None` where there is none, or one that lacks what the engine calls.
fn loader() -> Option<&'static Loader> {
    static LOADER: OnceLock<Option<Loader>> = OnceLock::new();
    LOADER
        .get_or_init(|| {
            let library = system::open();
            if library.is_null() {
                return None;
            }
            let find = |name: &CStr| system::find(library, name);
            let version = find(c"vkEnumerateInstanceVersion").map_or(0, |function| {
                let mut version = 0;
                // SAFETY: the signature Vulkan gives this function, which is called before any instance.
                let result =
                    unsafe { transmute::<unsafe extern "system" fn(), InstanceVersion>(function)(&raw mut version) };
                if result == 0 { version } else { 0 }
            });
            // SAFETY: each is cast to the signature Vulkan's specification gives it.
            unsafe {
                Some(Loader {
                    get_proc: transmute::<unsafe extern "system" fn(), GetProc>(find(c"vkGetInstanceProcAddr")?),
                    get_device_proc: transmute::<unsafe extern "system" fn(), GetProc>(find(c"vkGetDeviceProcAddr")?),
                    get_features: transmute::<unsafe extern "system" fn(), GetFeatures>(find(
                        c"vkGetPhysicalDeviceFeatures2",
                    )?),
                    copy_buffer: transmute::<unsafe extern "system" fn(), CopyBuffer>(find(c"vkCmdCopyBuffer")?),
                    version,
                })
            }
        })
        .as_ref()
}

/// Whether this computer has a Vulkan the engine can use. Ask before the engine touches a graphics card.
pub(super) fn available() -> bool {
    loader().is_some_and(|loader| loader.version >= LEAST)
}

/// # Safety
/// As Vulkan's specification says of `vkGetInstanceProcAddr`.
#[unsafe(no_mangle)]
unsafe extern "system" fn vkGetInstanceProcAddr(instance: *mut c_void, name: *const c_char) -> Function {
    // SAFETY: passed on as it came.
    loader().and_then(|loader| unsafe { (loader.get_proc)(instance, name) })
}

/// # Safety
/// As Vulkan's specification says of `vkGetDeviceProcAddr`.
#[unsafe(no_mangle)]
unsafe extern "system" fn vkGetDeviceProcAddr(device: *mut c_void, name: *const c_char) -> Function {
    // SAFETY: passed on as it came.
    loader().and_then(|loader| unsafe { (loader.get_device_proc)(device, name) })
}

/// # Safety
/// As Vulkan's specification says of `vkGetPhysicalDeviceFeatures2`.
#[unsafe(no_mangle)]
unsafe extern "system" fn vkGetPhysicalDeviceFeatures2(device: *mut c_void, features: *mut c_void) {
    if let Some(loader) = loader() {
        // SAFETY: passed on as it came.
        unsafe { (loader.get_features)(device, features) }
    }
}

/// # Safety
/// As Vulkan's specification says of `vkCmdCopyBuffer`.
#[unsafe(no_mangle)]
unsafe extern "system" fn vkCmdCopyBuffer(buffer: *mut c_void, from: u64, to: u64, count: u32, regions: *const c_void) {
    if let Some(loader) = loader() {
        // SAFETY: passed on as it came.
        unsafe { (loader.copy_buffer)(buffer, from, to, count, regions) }
    }
}
