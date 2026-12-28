//! Optional Linux Mesa RADV discovery. Only the operator can request a GPU.
//! Never forward host Vulkan environment variables or expose the primary node.
use anyhow::Result;
#[cfg(target_os = "linux")]
use anyhow::{ensure, Context};
#[cfg(target_os = "linux")]
use std::os::unix::fs::{FileTypeExt, MetadataExt};
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "linux")]
pub(super) struct Device {
    node: PathBuf,
    sys: PathBuf,
    manifest: &'static str,
}

#[cfg(not(target_os = "linux"))]
pub(super) struct Device;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn system_driver(path: &str) -> bool {
    matches!(
        path,
        "libvulkan_radeon.so"
            | "/lib64/libvulkan_radeon.so"
            | "/usr/lib/libvulkan_radeon.so"
            | "/usr/lib64/libvulkan_radeon.so"
            | "/usr/lib/x86_64-linux-gnu/libvulkan_radeon.so"
    )
}

#[cfg(target_os = "linux")]
impl Device {
    pub(super) fn discover() -> Result<Self> {
        let manifest = [
            "/usr/share/vulkan/icd.d/radeon_icd.x86_64.json",
            "/usr/share/vulkan/icd.d/radeon_icd.json",
        ]
        .into_iter()
        .find(|name| Path::new(name).is_file())
        .context("missing system RADV manifest")?;
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest)?)?;
        ensure!(
            json["ICD"]["library_path"]
                .as_str()
                .is_some_and(system_driver),
            "expected the system Radeon Vulkan library"
        );
        for minor in 128..192 {
            let node = PathBuf::from(format!("/dev/dri/renderD{minor}"));
            let Ok(info) = node.symlink_metadata() else {
                continue;
            };
            if !info.file_type().is_char_device() || info.rdev() != libc::makedev(226, minor) {
                continue;
            }
            let sys = PathBuf::from(format!("/sys/dev/char/226:{minor}/device"));
            if std::fs::read_to_string(sys.join("vendor")).is_ok_and(|v| v.trim() == "0x1002")
                && std::fs::read_link(sys.join("driver")).is_ok_and(|d| d.ends_with("amdgpu"))
            {
                return Ok(Self {
                    node,
                    sys,
                    manifest,
                });
            }
        }
        anyhow::bail!("no AMD render node")
    }

    pub(super) fn bind(&self, command: &mut Command) {
        command
            .arg("--dev-bind")
            .arg(&self.node)
            .arg(&self.node)
            .args([
                "--ro-bind",
                self.manifest,
                "/runtime/radv.json",
                "--setenv",
                "MESA_SHADER_CACHE_DISABLE",
                "true",
            ]);
        // libdrm identifies a PCI device through these files. Avoid exposing
        // the sysfs tree, PCI config space, resource mappings or control files.
        command
            .arg("--dir")
            .arg(self.sys.join("drm"))
            .args(["--symlink", "/sys/bus/pci"])
            .arg(self.sys.join("subsystem"));
        for name in [
            "uevent",
            "vendor",
            "device",
            "subsystem_vendor",
            "subsystem_device",
        ] {
            let path = self.sys.join(name);
            command.arg("--ro-bind").arg(&path).arg(&path);
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl Device {
    pub(super) fn discover() -> Result<Self> {
        anyhow::bail!("RADV is only supported on Linux")
    }

    pub(super) fn bind(&self, _command: &mut Command) {}
}

#[cfg(test)]
mod tests {
    #[test]
    fn driver_must_be_the_system_radeon_icd() {
        assert!(super::system_driver(
            "/usr/lib/x86_64-linux-gnu/libvulkan_radeon.so"
        ));
        for path in [
            "/tmp/libvulkan_radeon.so",
            "../libvulkan_radeon.so",
            "/usr/lib/libvulkan_lvp.so",
        ] {
            assert!(!super::system_driver(path));
        }
    }
}
