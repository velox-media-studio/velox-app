use std::time::Duration;

/// CPU time used by the calling thread, so that a busy machine which leaves the
/// thread waiting for a core does not count against a performance bound. Only
/// meaningful for work that runs entirely on the calling thread.
#[cfg(unix)]
pub fn thread_cpu_time() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a valid, writable timespec for the duration of the call.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(rc, 0, "clock_gettime failed");
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

#[cfg(windows)]
pub fn thread_cpu_time() -> Duration {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn GetThreadTimes(
            thread: *mut c_void,
            creation: *mut [u32; 2],
            exit: *mut [u32; 2],
            kernel: *mut [u32; 2],
            user: *mut [u32; 2],
        ) -> i32;
    }

    let [mut creation, mut exit, mut kernel, mut user] = [[0u32; 2]; 4];
    // SAFETY: the pseudo handle is always valid for the current thread, and the
    // four pointers each refer to a writable FILETIME (two 32-bit words).
    let ok = unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    assert_ne!(ok, 0, "GetThreadTimes failed");
    // FILETIME counts 100 ns units, low word first.
    let ticks = |[low, high]: [u32; 2]| u64::from(high) << 32 | u64::from(low);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}
