// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Mitigates the upstream WebKitGTK + NVIDIA proprietary driver segfault
/// (`SkiaGPUWorker` crashing in `libnvidia-eglcore.so`) on Linux. Must run on
/// the single main thread before GTK/WebKit initializes. Respects explicit user
/// overrides if the variables are already set in the environment.
#[cfg(target_os = "linux")]
fn apply_linux_webkit_workarounds() {
    use std::path::Path;
    let has_nvidia = Path::new("/proc/driver/nvidia/version").exists()
        || Path::new("/sys/module/nvidia").exists();
    if !has_nvidia {
        return;
    }
    // SAFETY: Called at the start of `main()` before any background threads are
    // spawned, so mutating the process environment is race-free.
    unsafe {
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
        if std::env::var_os("WEBKIT_SKIA_ENABLE_CPU_RENDERING").is_none() {
            std::env::set_var("WEBKIT_SKIA_ENABLE_CPU_RENDERING", "1");
        }
    }
}

/// Raises the soft `RLIMIT_NOFILE` ceiling (up to 16384, capped by `rlim_max`)
/// on Unix so multi-session Nabla workloads (pi children, terminals, SQLite,
/// MCP sockets, WebKit subprocesses) do not exhaust Linux's default 1024-FD soft
/// limit.
#[cfg(unix)]
fn raise_nofile_limit() {
    const TARGET_SOFT: libc::rlim_t = 16_384;
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: Standard POSIX `getrlimit`/`setrlimit` on a stack-allocated struct.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) == 0 && lim.rlim_cur < TARGET_SOFT {
            lim.rlim_cur = if lim.rlim_max == libc::RLIM_INFINITY {
                TARGET_SOFT
            } else {
                lim.rlim_max.min(TARGET_SOFT)
            };
            let _ = libc::setrlimit(libc::RLIMIT_NOFILE, &lim);
        }
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some(nabla_lib::MCP_STDIO_BRIDGE_FLAG) {
        std::process::exit(nabla_lib::run_mcp_stdio_bridge());
    }
    #[cfg(unix)]
    raise_nofile_limit();
    #[cfg(target_os = "linux")]
    apply_linux_webkit_workarounds();
    nabla_lib::run()
}
