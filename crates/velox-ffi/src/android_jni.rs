//! Minimal Android JNI glue bundled into `libvelox_ffi.so`.
//!
//! Queries the process `JavaVM*` from `JNIEnv::GetJavaVM` (avoiding a duplicate
//! `JNI_OnLoad` symbol with `uniffi-bindgen-kotlin-jni`), registers it with
//! `libmpv.so`'s `av_jni_set_java_vm` for MediaCodec / AudioTrack / Android
//! GPU context support, and creates/deletes JNI global references for
//! `android.view.Surface` passed to libmpv's `wid` option.

use std::ffi::{c_char, c_int, c_void};
use std::ptr;

const RTLD_NOW: c_int = 0x2;
const RTLD_NOLOAD: c_int = 0x4;

type GetJavaVmFn = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int;
type NewGlobalRefFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
type DeleteGlobalRefFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
type AvJniSetJavaVmFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;

unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// Registers the process `JavaVM*` with `libmpv.so`'s `av_jni_set_java_vm`.
/// Returns `0` on success or a negative code if the VM or symbol is unavailable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_io_github_veloxmediastudio_velox_player_MpvNativeHelper_initMpvJvm(
    env: *mut c_void,
    _class: *mut c_void,
) -> c_int {
    if env.is_null() {
        return -1;
    }
    let vtable = unsafe { *(env as *const *const *const c_void) };
    if vtable.is_null() {
        return -1;
    }
    // Index 219 in JNINativeInterface_: GetJavaVM
    let get_vm_ptr = unsafe { *vtable.add(219) };
    if get_vm_ptr.is_null() {
        return -1;
    }
    let get_java_vm: GetJavaVmFn = unsafe { std::mem::transmute(get_vm_ptr) };
    let mut vm: *mut c_void = ptr::null_mut();
    if unsafe { get_java_vm(env, &mut vm) } != 0 || vm.is_null() {
        return -1;
    }
    let lib_name = c"libmpv.so".as_ptr();
    let mut handle = unsafe { dlopen(lib_name, RTLD_NOW | RTLD_NOLOAD) };
    if handle.is_null() {
        handle = unsafe { dlopen(lib_name, RTLD_NOW) };
    }
    if handle.is_null() {
        return -2;
    }
    let sym = unsafe { dlsym(handle, c"av_jni_set_java_vm".as_ptr()) };
    if sym.is_null() {
        return -3;
    }
    let set_vm: AvJniSetJavaVmFn = unsafe { std::mem::transmute(sym) };
    unsafe { set_vm(vm, ptr::null_mut()) }
}

/// Creates a JNI global reference to `obj` (e.g., an `android.view.Surface`)
/// and returns its pointer value suitable for libmpv's `wid` int64 option.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_io_github_veloxmediastudio_velox_player_MpvNativeHelper_newGlobalRef(
    env: *mut c_void,
    _class: *mut c_void,
    obj: *mut c_void,
) -> i64 {
    if env.is_null() || obj.is_null() {
        return 0;
    }
    let vtable = unsafe { *(env as *const *const *const c_void) };
    if vtable.is_null() {
        return 0;
    }
    // Index 21 in JNINativeInterface_: NewGlobalRef
    let fn_ptr = unsafe { *vtable.add(21) };
    if fn_ptr.is_null() {
        return 0;
    }
    let new_global_ref: NewGlobalRefFn = unsafe { std::mem::transmute(fn_ptr) };
    let gref = unsafe { new_global_ref(env, obj) };
    gref as usize as i64
}

/// Releases a JNI global reference previously returned by `newGlobalRef`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_io_github_veloxmediastudio_velox_player_MpvNativeHelper_deleteGlobalRef(
    env: *mut c_void,
    _class: *mut c_void,
    global_ref: i64,
) {
    if env.is_null() || global_ref == 0 {
        return;
    }
    let vtable = unsafe { *(env as *const *const *const c_void) };
    if vtable.is_null() {
        return;
    }
    // Index 22 in JNINativeInterface_: DeleteGlobalRef
    let fn_ptr = unsafe { *vtable.add(22) };
    if fn_ptr.is_null() {
        return;
    }
    let delete_global_ref: DeleteGlobalRefFn = unsafe { std::mem::transmute(fn_ptr) };
    unsafe { delete_global_ref(env, global_ref as usize as *mut c_void) };
}
