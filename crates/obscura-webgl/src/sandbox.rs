use anyhow::{ensure, Result};

// Install after trusted driver initialization, before processing shaders. TSYNC
// also confines the worker threads the driver has already created.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
pub fn restrict_syscalls() -> Result<()> {
    install(&[])
}

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
pub fn restrict_radv_syscalls() -> Result<()> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    // Driver initialization is complete. No descriptors can be opened or
    // duplicated once the filter is installed. Only accept live render fds.
    let mut render = Vec::new();
    for entry in std::fs::read_dir("/proc/self/fd")? {
        let entry = entry?;
        let Ok(fd) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(info) = std::fs::metadata(entry.path()) else {
            continue;
        };
        if fd > 2
            && info.file_type().is_char_device()
            && libc::major(info.rdev()) == 226
            && (128..192).contains(&libc::minor(info.rdev()))
        {
            render.push(fd);
        }
    }
    ensure!(
        (1..=8).contains(&render.len()),
        "invalid RADV render descriptors"
    );
    install(&render)
}

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn install(render: &[u32]) -> Result<()> {
    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xc000003e;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xc00000b7;
    const ALLOW: u32 = libc::SECCOMP_RET_ALLOW;
    const DENY: u32 = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;
    let stmt = |code, k| libc::sock_filter {
        code,
        jt: 0,
        jf: 0,
        k,
    };
    let jump = |k, jt, jf| libc::sock_filter {
        code: 0x15,
        jt,
        jf,
        k,
    };
    let mut filter = vec![
        stmt(0x20, 4), // seccomp_data.arch
        jump(ARCH, 1, 0),
        stmt(0x06, libc::SECCOMP_RET_KILL_PROCESS),
        stmt(0x20, 0), // seccomp_data.nr
    ];
    for syscall in [
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_writev,
        libc::SYS_close,
        libc::SYS_fstat,
        libc::SYS_lseek,
        libc::SYS_mmap,
        libc::SYS_mprotect,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_brk,
        libc::SYS_clock_gettime,
        libc::SYS_clock_nanosleep,
        libc::SYS_nanosleep,
        libc::SYS_futex,
        libc::SYS_sched_yield,
        libc::SYS_sched_getaffinity,
        libc::SYS_sched_setaffinity,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_getrandom,
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,
        libc::SYS_set_robust_list,
        libc::SYS_rseq,
        libc::SYS_exit,
        libc::SYS_exit_group,
        libc::SYS_restart_syscall,
    ] {
        filter.extend([jump(syscall as u32, 0, 1), stmt(0x06, ALLOW)]);
    }
    if !render.is_empty() {
        // Only memory management, command submission and synchronization
        // on already-open AMD render nodes. No display or sharing ioctls.
        let mut gpu = vec![stmt(0x20, 16)]; // fd
        for (i, &fd) in render.iter().enumerate() {
            gpu.push(jump(fd, (render.len() - i) as u8, 0));
        }
        gpu.extend([stmt(0x06, DENY), stmt(0x20, 24)]); // request
        for request in [
            0x40086409, // GEM_CLOSE
            0xc0206440, // AMDGPU_GEM_CREATE
            0xc0086441, // AMDGPU_GEM_MMAP
            0xc0106442, // AMDGPU_CTX
            0xc0186444, // AMDGPU_CS
            0x40206445, // AMDGPU_INFO
            0xc0406448, // AMDGPU_GEM_VA
            0xc00864bf, // SYNCOBJ_CREATE
            0xc00864c0, // SYNCOBJ_DESTROY
            0xc02864c3, // SYNCOBJ_WAIT
            0xc01064c4, // SYNCOBJ_RESET
            0xc02064cc, // SYNCOBJ_TRANSFER
        ] {
            gpu.extend([jump(request, 0, 1), stmt(0x06, ALLOW)]);
        }
        gpu.push(stmt(0x06, DENY));
        filter.push(jump(libc::SYS_ioctl as u32, 0, gpu.len() as u8));
        filter.extend(gpu);
    }
    // clone3 uses a pointed-to struct that classic seccomp cannot inspect.
    // ENOSYS makes glibc use clone, whose thread flags we can validate.
    filter.extend([
        jump(libc::SYS_clone3 as u32, 0, 1),
        stmt(0x06, libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32),
        jump(libc::SYS_clone as u32, 1, 0),
        stmt(0x06, DENY),
        stmt(0x20, 20), // high word of args[0]
        jump(0, 1, 0),
        stmt(0x06, DENY),
        stmt(0x20, 16), // low word of args[0]
    ]);
    let required = libc::CLONE_VM | libc::CLONE_SIGHAND | libc::CLONE_THREAD;
    let permitted = required
        | libc::CLONE_FS
        | libc::CLONE_FILES
        | libc::CLONE_SYSVSEM
        | libc::CLONE_SETTLS
        | libc::CLONE_PARENT_SETTID
        | libc::CLONE_CHILD_CLEARTID
        | libc::CLONE_CHILD_SETTID;
    filter.extend([
        stmt(0x54, !(permitted as u32)),
        jump(0, 1, 0),
        stmt(0x06, DENY),
        stmt(0x20, 16),
        stmt(0x54, required as u32),
        jump(required as u32, 1, 0),
        stmt(0x06, DENY),
        stmt(0x06, ALLOW),
    ]);
    let program = libc::sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_mut_ptr(),
    };
    ensure!(
        unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } == 0,
        "set no-new-privileges: {}",
        std::io::Error::last_os_error()
    );
    let result = unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            libc::SECCOMP_FILTER_FLAG_TSYNC,
            &program,
        )
    };
    ensure!(
        result == 0,
        "install graphics syscall filter (result {result}): {}",
        std::io::Error::last_os_error()
    );
    Ok(())
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub fn restrict_syscalls() -> Result<()> {
    anyhow::bail!("graphics syscall filter is unavailable on this architecture")
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub fn restrict_radv_syscalls() -> Result<()> {
    anyhow::bail!("graphics syscall filter is unavailable on this architecture")
}

#[cfg(test)]
mod tests {
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    #[test]
    fn gpu_filter_limits_requests_and_descriptors() {
        super::install(&[99, 100]).unwrap();
        for (fd, request, error) in [
            (99, 0x40086409, libc::EBADF),
            (100, 0x40086409, libc::EBADF),
            (98, 0x40086409, libc::EPERM),
            (99, 0, libc::EPERM),
        ] {
            assert_eq!(unsafe { libc::ioctl(fd, request, 0) }, -1);
            assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(error));
        }
        assert_eq!(
            std::fs::File::open("/dev/null").unwrap_err().raw_os_error(),
            Some(libc::EPERM)
        );
    }

    #[test]
    fn restricts_file_network_and_execution_access_but_allows_threads() {
        let (ready, wait) = std::sync::mpsc::channel();
        let existing = std::thread::spawn(move || {
            wait.recv().unwrap();
            std::fs::File::open("/etc/passwd")
                .err()
                .and_then(|error| error.raw_os_error())
        });
        super::restrict_syscalls().unwrap();
        ready.send(()).unwrap();
        assert_eq!(existing.join().unwrap(), Some(libc::EPERM));
        assert_eq!(
            std::fs::File::open("/etc/passwd")
                .err()
                .and_then(|error| error.raw_os_error()),
            Some(libc::EPERM)
        );
        let socket = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
        assert_eq!(socket, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EPERM)
        );
        let exec = unsafe {
            libc::execve(
                c"/nonexistent-obscura-program".as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        assert_eq!(exec, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EPERM)
        );
        let clone = unsafe { libc::syscall(libc::SYS_clone, 0, 0, 0, 0, 0) };
        assert_eq!(clone, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EPERM)
        );
        assert_eq!(std::thread::spawn(|| 42).join().unwrap(), 42);
    }
}
