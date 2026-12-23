#![no_std]

use core::ffi::{c_char, c_int, c_long, CStr};

const SYS_OPENAT: c_long = if cfg!(target_arch = "x86_64") { 257 } else { 56 };
const AT_FDCWD: c_int = -100;
const ENOENT: c_int = 2;

#[link(name = "c")]
extern "C" {
    fn syscall(number: c_long, ...) -> c_long;
    fn getenv(name: *const c_char) -> *const c_char;
    fn __errno_location() -> *mut c_int;
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

unsafe fn hidden(path: *const c_char) -> bool {
    if path.is_null() {
        return false;
    }
    let path = CStr::from_ptr(path).to_bytes();
    if !path.starts_with(b"/dev/dri/") {
        return false;
    }
    let list = getenv(c"RIFF_HIDDEN_GPU".as_ptr());
    !list.is_null() && CStr::from_ptr(list).to_bytes().split(|b| *b == b':').any(|entry| entry == path)
}

unsafe fn open_at(dir: c_int, path: *const c_char, flags: c_int, mode: c_int) -> c_int {
    if hidden(path) {
        *__errno_location() = ENOENT;
        return -1;
    }
    syscall(SYS_OPENAT, dir, path, flags, mode) as c_int
}

#[no_mangle]
pub unsafe extern "C" fn open(path: *const c_char, flags: c_int, mode: c_int) -> c_int {
    open_at(AT_FDCWD, path, flags, mode)
}

#[no_mangle]
pub unsafe extern "C" fn open64(path: *const c_char, flags: c_int, mode: c_int) -> c_int {
    open_at(AT_FDCWD, path, flags, mode)
}

#[no_mangle]
pub unsafe extern "C" fn openat(dir: c_int, path: *const c_char, flags: c_int, mode: c_int) -> c_int {
    open_at(dir, path, flags, mode)
}

#[no_mangle]
pub unsafe extern "C" fn openat64(dir: c_int, path: *const c_char, flags: c_int, mode: c_int) -> c_int {
    open_at(dir, path, flags, mode)
}

#[no_mangle]
pub unsafe extern "C" fn __open_2(path: *const c_char, flags: c_int) -> c_int {
    open_at(AT_FDCWD, path, flags, 0)
}

#[no_mangle]
pub unsafe extern "C" fn __open64_2(path: *const c_char, flags: c_int) -> c_int {
    open_at(AT_FDCWD, path, flags, 0)
}
