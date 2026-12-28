use anyhow::{Result, ensure};

// Both one-shot diagnostics and persistent sessions have the same hard limits.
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

/// Limit parallel CPU consumption before SwiftShader starts its worker pool.
/// Busy workers all charge the same cumulative RLIMIT_CPU, even between draws.
/// The scheduler has already selected an allowed CPU for this helper. New
/// threads inherit its affinity. The browser and other helpers are unaffected.
pub fn restrict_software_session_affinity() {
    let cpu = unsafe { libc::sched_getcpu() };
    if cpu < 0 || cpu as usize >= libc::CPU_SETSIZE as usize {
        return;
    }
    // Scheduling is best effort. If a host disallows pinning or the selected
    // CPU goes offline, the inherited affinity and all hard limits still apply.
    unsafe {
        let mut mask: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_SET(cpu as usize, &mut mask);
        libc::sched_setaffinity(0, std::mem::size_of_val(&mask), &mask);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn software_session_affinity_is_inherited_only_by_its_workers() {
        fn affinity() -> libc::cpu_set_t {
            unsafe {
                let mut mask = std::mem::zeroed();
                assert_eq!(libc::sched_getaffinity(0, std::mem::size_of_val(&mask), &mut mask), 0);
                mask
            }
        }

        let caller = affinity();
        std::thread::spawn(|| {
            let allowed = affinity();
            super::restrict_software_session_affinity();
            let helper = affinity();
            let worker = std::thread::spawn(affinity).join().unwrap();
            unsafe {
                assert_eq!(libc::CPU_COUNT(&helper), 1);
                let cpu = libc::sched_getcpu();
                assert!(cpu >= 0 && libc::CPU_ISSET(cpu as usize, &allowed));
                assert!(libc::CPU_EQUAL(&helper, &worker));
            }
        })
        .join()
        .unwrap();
        assert!(unsafe { libc::CPU_EQUAL(&caller, &affinity()) });
    }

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
