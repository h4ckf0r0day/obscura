use anyhow::{Result, ensure};

// Budgets for the one-shot qualification helper, not future browser contexts.
// AS includes driver mappings, JIT reservations and every worker thread's stack.
pub fn apply() -> Result<()> {
    for (resource, ceiling) in [
        (libc::RLIMIT_AS, 1024 * 1024 * 1024),
        (libc::RLIMIT_CPU, 5),
        (libc::RLIMIT_NOFILE, 128),
        (libc::RLIMIT_CORE, 0),
        (libc::RLIMIT_FSIZE, 64 * 1024 * 1024),
    ] {
        let mut current = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        ensure!(
            unsafe { libc::getrlimit(resource, &mut current) } == 0,
            "read resource limit {resource}: {}",
            std::io::Error::last_os_error()
        );
        let limit = libc::rlimit {
            rlim_cur: current.rlim_cur.min(ceiling),
            rlim_max: current.rlim_max.min(ceiling),
        };
        ensure!(
            unsafe { libc::setrlimit(resource, &limit) } == 0,
            "set resource limit {resource}: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn bounds_address_space_and_descriptor_allocation() {
        super::apply().unwrap();
        let length = 2usize * 1024 * 1024 * 1024;
        let allocation = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                length,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        let allocation_error = std::io::Error::last_os_error().raw_os_error();
        if allocation != libc::MAP_FAILED {
            unsafe {
                libc::munmap(allocation, length);
            }
        }
        assert_eq!(
            allocation,
            libc::MAP_FAILED,
            "oversized address reservation succeeded"
        );
        assert_eq!(allocation_error, Some(libc::ENOMEM));
        let duplicate = unsafe { libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 128) };
        let descriptor_error = std::io::Error::last_os_error().raw_os_error();
        if duplicate >= 0 {
            unsafe {
                libc::close(duplicate);
            }
        }
        assert_eq!(duplicate, -1, "descriptor above the budget was allocated");
        assert_eq!(descriptor_error, Some(libc::EINVAL));
    }

    #[test]
    fn preserves_stricter_limits_and_disables_core_dumps() {
        let strict = libc::rlimit {
            rlim_cur: 32,
            rlim_max: 32,
        };
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &strict) }, 0);
        super::apply().unwrap();
        let mut actual = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut actual) },
            0
        );
        assert_eq!((actual.rlim_cur, actual.rlim_max), (32, 32));
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut actual) },
            0
        );
        assert_eq!((actual.rlim_cur, actual.rlim_max), (0, 0));
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_CPU, &mut actual) }, 0);
        assert!(actual.rlim_cur <= 5 && actual.rlim_max <= 5);
    }
}
