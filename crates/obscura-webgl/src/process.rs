use anyhow::{Context, Result, bail, ensure};
#[path = "radv.rs"]
mod radv;
use std::io::{Cursor, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq)]
pub struct CommandError {
    pub command_index: usize,
    pub code: u32,
}

#[derive(Debug)]
pub struct BatchResult {
    /// In query order. A failed query has an empty vector; consult errors first.
    pub replies: Vec<Vec<u8>>,
    pub errors: Vec<CommandError>,
}

#[derive(Clone, Copy)]
pub struct WebGlAttributes {
    pub alpha: bool,
    pub depth: bool,
    pub stencil: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Software,
    Auto,
    Radv,
}

impl Backend {
    fn select(request: Option<&str>, require_hardware: bool) -> Result<Self> {
        match request {
            Some("auto") if require_hardware => Ok(Self::Radv),
            Some("auto") => Ok(Self::Auto),
            Some("radv") => Ok(Self::Radv),
            Some("software") | None if !require_hardware => Ok(Self::Software),
            Some("software") | None => bail!("software graphics backend"),
            Some(_) => bail!("unknown WebGL backend"),
        }
    }

    fn gpu_budget(self, timeout: Duration) -> Duration {
        // Reserve part of the original deadline for a fresh software helper.
        if self == Self::Auto { timeout - timeout / 3 } else { timeout }
    }
}

/// One sandboxed context, retained until dropped or a transport failure occurs.
pub struct Session {
    child: Option<OwnedChild>,
    hardware: bool,
    input: std::process::ChildStdin,
    output: std::process::ChildStdout,
    errors: std::process::ChildStderr,
    width: u32,
    height: u32,
}
impl Session {
    pub fn start(
        helper: &Path,
        runtime: &Path,
        width: u32,
        height: u32,
        timeout: Duration,
    ) -> Result<Self> {
        Self::start_profile(helper, runtime, [width, height], timeout, None, false, Backend::Software)
    }
    pub fn start_webgl(
        helper: &Path,
        runtime: &Path,
        width: u32,
        height: u32,
        timeout: Duration,
    ) -> Result<Self> {
        Self::start_webgl_with_attributes(helper, runtime, width, height, timeout, true, true)
    }
    pub fn start_webgl_with_attributes(
        helper: &Path,
        runtime: &Path,
        width: u32,
        height: u32,
        timeout: Duration,
        alpha: bool,
        depth: bool,
    ) -> Result<Self> {
        Self::start_webgl_with_options(
            helper, runtime, width, height, timeout,
            WebGlAttributes { alpha, depth, stencil: false },
        )
    }
    pub fn start_webgl_with_options(
        helper: &Path,
        runtime: &Path,
        width: u32,
        height: u32,
        timeout: Duration,
        attributes: WebGlAttributes,
    ) -> Result<Self> {
        Self::start_webgl_version(helper, runtime, width, height, timeout, attributes, false)
    }

    pub fn start_webgl_version(
        helper: &Path,
        runtime: &Path,
        width: u32,
        height: u32,
        timeout: Duration,
        attributes: WebGlAttributes,
        webgl2: bool,
    ) -> Result<Self> {
        Self::start_webgl_context(helper, runtime, [width, height], timeout, attributes, webgl2, false)
    }

    pub fn start_webgl_context(
        helper: &Path,
        runtime: &Path,
        size: [u32; 2],
        timeout: Duration,
        attributes: WebGlAttributes,
        webgl2: bool,
        require_hardware: bool,
    ) -> Result<Self> {
        let request = std::env::var("OBSCURA_WEBGL_BACKEND").ok();
        let flags = u32::from(attributes.alpha)
            | (u32::from(attributes.depth) << 1)
            | (u32::from(attributes.stencil) << 2);
        #[cfg(target_os = "macos")]
        if matches!(request.as_deref(), None | Some("auto") | Some("metal")) {
            let mut session = Self::start_profile(
                helper,
                runtime,
                size,
                timeout,
                Some(flags),
                webgl2,
                Backend::Software,
            )?;
            // On macOS, the direct helper runs ANGLE Metal on the system GPU
            // rather than SwiftShader unless software rendering is requested.
            session.hardware = true;
            return Ok(session);
        }
        let backend = Backend::select(request.as_deref(), require_hardware)?;
        Self::start_profile(helper, runtime, size, timeout, Some(flags), webgl2, backend)
    }
    fn start_profile(
        helper: &Path,
        runtime: &Path,
        [width, height]: [u32; 2],
        timeout: Duration,
        webgl: Option<u32>,
        webgl2: bool,
        backend: Backend,
    ) -> Result<Self> {
        ensure!(!timeout.is_zero(), "helper deadline must be positive");
        crate::protocol::Batch {
            width,
            height,
            commands: vec![],
        }
        .pixel_bytes()?;
        let helper = helper.canonicalize().context("resolve graphics helper")?;
        let runtime = runtime
            .canonicalize()
            .context("resolve graphics runtime")?;
        validate_runtime_dir(&runtime)?;
        let started = Instant::now();
        let launch = |gpu: Option<&radv::Device>| -> Result<Self> {
            let budget = if gpu.is_some() { backend.gpu_budget(timeout) } else { timeout };
            ensure!(started.elapsed() < budget, "graphics startup deadline elapsed");
            let mode = if gpu.is_some() { "--session-radv" } else { "--session" };
            let child = helper_command(&helper, &runtime, mode, gpu)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .process_group(0)
                .spawn()
                .context("start graphics session")?;
            let mut session = Self::from_child(child, width, height)?;
            let mut request = (if webgl2 { b"OGW2" } else if webgl.is_some() { b"OGW1" } else { b"OGS2" }).to_vec();
            request.extend(width.to_le_bytes());
            request.extend(height.to_le_bytes());
            if let Some(flags) = webgl {
                request.extend(flags.to_le_bytes());
            }
            session.exchange(&request, 0, budget.saturating_sub(started.elapsed()))?;
            session.hardware = gpu.is_some();
            Ok(session)
        };
        // A fresh software helper is safe only before the page obtains a
        // context. Never replay commands on another device after context loss.
        match backend {
            Backend::Radv => return launch(Some(&radv::Device::discover()?)),
            Backend::Auto => {
                if let Ok(session) = radv::Device::discover().and_then(|device| launch(Some(&device))) {
                    return Ok(session);
                }
            }
            Backend::Software => {}
        }
        launch(None)
    }

    /// True only after successful device and renderer validation in the helper.
    pub fn hardware_accelerated(&self) -> bool {
        self.hardware
    }

    pub fn resize(&mut self, width: u32, height: u32, timeout: Duration) -> Result<()> {
        self.execute(
            &crate::protocol::Batch {
                width: self.width,
                height: self.height,
                commands: vec![crate::protocol::Command::Resize { width, height }],
            },
            timeout,
        )?;
        Ok(())
    }

    fn from_child(child: Child, width: u32, height: u32) -> Result<Self> {
        let mut child = OwnedChild {
            child,
            reaped: false,
        };
        let input = child.child.stdin.take().context("missing session input")?;
        let output = child
            .child
            .stdout
            .take()
            .context("missing session output")?;
        let errors = child
            .child
            .stderr
            .take()
            .context("missing session errors")?;
        nonblocking(&input)?;
        nonblocking(&output)?;
        nonblocking(&errors)?;
        Ok(Self {
            child: Some(child),
            hardware: false,
            input,
            output,
            errors,
            width,
            height,
        })
    }

    pub fn execute(
        &mut self,
        batch: &crate::protocol::Batch,
        timeout: Duration,
    ) -> Result<Vec<Vec<u8>>> {
        let result = self.execute_with_status(batch, timeout)?;
        ensure!(
            result.errors.is_empty(),
            "graphics command errors: {:?}",
            result.errors
        );
        Ok(result.replies)
    }

    /// GL errors are reported without closing the session. Invalid private commands
    /// and transport failures remain fatal; callers must not consume failed query data.
    pub fn execute_with_status(
        &mut self,
        batch: &crate::protocol::Batch,
        timeout: Duration,
    ) -> Result<BatchResult> {
        ensure!(!timeout.is_zero(), "helper deadline must be positive");
        ensure!(
            (batch.width, batch.height) == (self.width, self.height),
            "session dimensions differ"
        );
        let bytes = batch.encode()?;
        let expected = batch.readback_bytes()?
            + batch
                .commands
                .iter()
                .filter(|command| command.reply_bytes(0).is_some())
                .count()
                * 4;
        let mut request = (bytes.len() as u32).to_le_bytes().to_vec();
        request.extend(bytes);
        let result = self
            .exchange(&request, expected + batch.commands.len() + 4, timeout)
            .and_then(|bytes| decode_images(batch, bytes));
        if result.is_err() {
            self.child.take();
        } else if result.as_ref().is_ok_and(|result| result.errors.is_empty()) {
            if let [crate::protocol::Command::Resize { width, height }] = batch.commands.as_slice()
            {
                self.width = *width;
                self.height = *height;
            }
        }
        result
    }

    fn exchange(&mut self, request: &[u8], expected: usize, timeout: Duration) -> Result<Vec<u8>> {
        ensure!(self.child.is_some(), "graphics session is closed");
        let start = Instant::now();
        let mut written = 0;
        let (mut reply, mut errors) = (Vec::new(), Vec::new());
        // The validated batch bounds this allocation, including reply framing.
        reply.try_reserve_exact(expected + 4)?;
        let (mut reply_size, mut error_size) = (0, 0);
        let mut errors_closed = false;
        loop {
            ensure!(
                start.elapsed() < timeout,
                "graphics session exceeded deadline"
            );
            let progress = (written, reply_size, error_size);
            if written < request.len() {
                match self.input.write(&request[written..]) {
                    Ok(0) => bail!("graphics session input closed"),
                    Ok(length) => written += length,
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::WouldBlock | ErrorKind::Interrupted
                        ) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            if !errors_closed {
                errors_closed = drain(&mut self.errors, &mut errors, &mut error_size, 64 * 1024)?;
            }
            let closed = drain(&mut self.output, &mut reply, &mut reply_size, expected + 4)?;
            if reply.len() >= 4 {
                let length = u32::from_le_bytes(reply[..4].try_into().unwrap()) as usize;
                ensure!(
                    length == expected,
                    "incorrect graphics session reply length"
                );
                if reply.len() == expected + 4 && written == request.len() {
                    return Ok(reply);
                }
            }
            ensure!(
                !closed,
                "graphics session closed before reply: {}",
                String::from_utf8_lossy(&errors)
            );
            if progress == (written, reply_size, error_size) {
                let mut fds = [
                    libc::pollfd {
                        fd: self.output.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: if errors_closed {
                            -1
                        } else {
                            self.errors.as_raw_fd()
                        },
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: if written < request.len() {
                            self.input.as_raw_fd()
                        } else {
                            -1
                        },
                        events: libc::POLLOUT,
                        revents: 0,
                    },
                ];
                let remaining = timeout
                    .saturating_sub(start.elapsed())
                    .as_millis()
                    .clamp(1, i32::MAX as u128) as i32;
                let result =
                    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, remaining) };
                if result < 0 {
                    let error = std::io::Error::last_os_error();
                    if error.kind() != ErrorKind::Interrupted {
                        return Err(error.into());
                    }
                }
            }
        }
    }
}

/// Execute a bounded batch on one isolated context. Readbacks are bottom-up RGBA8.
pub fn render(
    helper: &Path,
    runtime: &Path,
    batch: &crate::protocol::Batch,
    timeout: Duration,
) -> Result<Vec<Vec<u8>>> {
    batch.readback_bytes()?;
    let start = Instant::now();
    let mut session = Session::start(helper, runtime, batch.width, batch.height, timeout)?;
    session.execute(batch, timeout.saturating_sub(start.elapsed()))
}

fn decode_images(batch: &crate::protocol::Batch, mut bytes: Vec<u8>) -> Result<BatchResult> {
    ensure!(
        bytes.len() >= 8 && bytes.ends_with(b"DONE"),
        "graphics session omitted completion marker"
    );
    ensure!(
        u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize == bytes.len() - 4,
        "incorrect graphics session reply length"
    );
    ensure!(
        bytes.len() >= 8 + batch.commands.len(),
        "missing graphics command statuses"
    );
    let status_start = bytes.len() - 4 - batch.commands.len();
    let statuses = &bytes[status_start..bytes.len() - 4];
    let mut errors = Vec::new();
    for (command_index, status) in statuses.iter().copied().enumerate() {
        if status == 0 {
            continue;
        }
        let code = crate::protocol::GL_ERRORS
            .get(status as usize - 1)
            .context("invalid graphics command status")?;
        errors.push(CommandError {
            command_index,
            code: *code,
        });
    }
    let payload = &bytes[4..status_start];
    let mut input = Cursor::new(payload);
    let mut ranges = Vec::new();
    let pixel_bytes = batch.pixel_bytes()?;
    for (index, command) in batch.commands.iter().enumerate() {
        if let Some(expected) = command.reply_bytes(pixel_bytes) {
            let mut header = [0; 4];
            input
                .read_exact(&mut header)
                .context("missing graphics reply")?;
            let length = u32::from_le_bytes(header) as usize;
            ensure!(length == expected, "incorrect graphics reply size");
            let start = input.position() as usize;
            let end = start
                .checked_add(length)
                .context("graphics reply length overflow")?;
            ensure!(end <= payload.len(), "truncated graphics reply");
            ranges.push((statuses[index] == 0).then_some(start + 4..end + 4));
            input.set_position(end as u64);
        }
    }
    ensure!(
        input.position() as usize == payload.len(),
        "unexpected graphics reply bytes"
    );
    // A single readback can own the received frame instead of allocating another image.
    if ranges.len() == 1 {
        let reply = if let Some(range) = ranges.pop().unwrap() {
            let length = range.len();
            bytes.copy_within(range, 0);
            bytes.truncate(length);
            bytes
        } else {
            Vec::new()
        };
        return Ok(BatchResult {
            replies: vec![reply],
            errors,
        });
    }
    let mut images = Vec::new();
    images.try_reserve_exact(ranges.len())?;
    for range in ranges {
        let mut image = Vec::new();
        if let Some(range) = range {
            image.try_reserve_exact(range.len())?;
            image.extend_from_slice(&bytes[range]);
        }
        images.push(image);
    }
    Ok(BatchResult {
        replies: images,
        errors,
    })
}

/// Run the fixed native diagnostic with a deadline. Paths must come from the
/// operator's trusted installation, never from page content.
pub fn probe(helper: &Path, runtime: &Path, timeout: Duration) -> Result<serde_json::Value> {
    ensure!(!timeout.is_zero(), "helper deadline must be positive");
    let helper = helper.canonicalize().context("resolve graphics helper")?;
    let runtime = runtime.canonicalize().context("resolve graphics runtime")?;
    validate_runtime_dir(&runtime)?;
    let child = helper_command(&helper, &runtime, "--self-test", None)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .context("start graphics helper")?;
    let output = collect(child, timeout)?;
    ensure!(
        output.status.success(),
        "graphics helper exited {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let result =
        serde_json::from_slice(&output.stdout).context("invalid graphics helper response")?;
    validate_probe(&result)?;
    Ok(result)
}

fn validate_probe(result: &serde_json::Value) -> Result<()> {
    let renderer_ok = result["renderer"].as_str().is_some_and(|renderer| {
        #[cfg(target_os = "macos")]
        {
            renderer.contains("ANGLE")
                || renderer.contains("Metal")
                || renderer.contains("SwiftShader")
        }
        #[cfg(not(target_os = "macos"))]
        {
            renderer.contains("SwiftShader")
        }
    });
    ensure!(
        result["api"] == "OpenGL ES 2.0"
            && result["version"]
                .as_str()
                .is_some_and(|version| version.starts_with("OpenGL ES 2.0 (ANGLE "))
            && renderer_ok,
        "unexpected graphics backend identity"
    );
    #[cfg(target_os = "macos")]
    ensure!(
        result["software"].as_bool().is_some(),
        "graphics probe failed software"
    );
    #[cfg(not(target_os = "macos"))]
    ensure!(
        result["software"].as_bool() == Some(true),
        "graphics probe failed software"
    );
    for property in [
        "webgl_compatibility",
        "robust_initialization",
        "robust_access",
        "client_arrays_disabled",
        "invalid_shader_rejected",
    ] {
        ensure!(
            result[property].as_bool() == Some(true),
            "graphics probe failed {property}"
        );
    }
    ensure!(
        result["gl_error"].as_u64() == Some(0)
            && result["width"].as_u64() == Some(3)
            && result["height"].as_u64() == Some(2),
        "graphics probe returned an error or incorrect dimensions"
    );
    for (property, textured) in [("rgba_bottom_up", false), ("textured_rgba_bottom_up", true)] {
        let pixels = result[property]
            .as_array()
            .context("missing graphics probe pixels")?;
        ensure!(pixels.len() == 24, "incorrect graphics probe pixel count");
        for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            let expected = if textured {
                [63, 127, 191, 255]
            } else if index == 0 {
                [255, 0, 0, 255]
            } else {
                [17, 34, 51, 255]
            };
            ensure!(
                pixel
                    .iter()
                    .zip(expected)
                    .all(|(value, expected)| value.as_u64() == Some(expected)),
                "incorrect graphics probe pixels in {property}"
            );
        }
    }
    Ok(())
}

fn validate_runtime_dir(runtime: &Path) -> Result<()> {
    ensure!(runtime.is_dir(), "graphics runtime is not a directory");
    #[cfg(target_os = "macos")]
    let required: &[&str] = &["libEGL.dylib", "libGLESv2.dylib"];
    #[cfg(not(target_os = "macos"))]
    let required: &[&str] = &[
        "libEGL.so",
        "libGLESv2.so",
        "libvulkan.so.1",
        "libvk_swiftshader.so",
        "vk_swiftshader_icd.json",
    ];
    for name in required {
        ensure!(
            runtime.join(name).is_file(),
            "graphics runtime is missing {name}"
        );
    }
    Ok(())
}

fn use_direct_helper() -> bool {
    cfg!(target_os = "macos")
        || std::env::var("OBSCURA_WEBGL_DIRECT_HELPER").as_deref() == Ok("1")
}

fn helper_command(helper: &Path, runtime: &Path, mode: &str, gpu: Option<&radv::Device>) -> Command {
    if gpu.is_none() && use_direct_helper() {
        let mut command = Command::new(helper);
        command
            .arg(mode)
            .arg("--runtime-dir")
            .arg(runtime)
            .env_clear();
        command
    } else {
        let mut command = sandbox_for(helper, runtime, gpu);
        command
            .args([mode, "--runtime-dir", "/runtime"])
            .env_clear();
        command
    }
}

#[cfg(test)]
fn sandbox_command(helper: &Path, runtime: &Path) -> Command {
    sandbox_for(helper, runtime, None)
}

fn sandbox_for(helper: &Path, runtime: &Path, gpu: Option<&radv::Device>) -> Command {
    let mut command = Command::new("bwrap");
    command.args([
        "--unshare-all",
        "--die-with-parent",
        "--cap-drop",
        "ALL",
        "--clearenv",
    ]);
    for directory in ["/lib", "/lib64", "/usr/lib", "/usr/lib64"] {
        if Path::new(directory).is_dir() {
            command.args(["--ro-bind", directory, directory]);
        }
    }
    command.args([
        "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--dir", "/runtime",
    ]);
    for name in [
        "libEGL.so",
        "libGLESv2.so",
        "libvulkan.so.1",
        "libvk_swiftshader.so",
        "vk_swiftshader_icd.json",
    ] {
        command
            .arg("--ro-bind")
            .arg(runtime.join(name))
            .arg(Path::new("/runtime").join(name));
    }
    if let Some(device) = gpu {
        device.bind(&mut command);
    }
    command
        .arg("--ro-bind")
        .arg(helper)
        .arg("/helper")
        .args(["--chdir", "/", "--", "/helper"]);
    command
}

struct OwnedChild {
    child: Child,
    reaped: bool,
}

impl OwnedChild {
    fn kill_group(&self) {
        // The group ID is reserved by our unreaped child, so it cannot refer to
        // a subsequently reused process ID.
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !self.reaped {
            self.kill_group();
            let _ = self.child.wait();
        }
    }
}

fn nonblocking(pipe: &impl AsRawFd) -> Result<()> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

fn drain(
    pipe: &mut impl Read,
    bytes: &mut Vec<u8>,
    total: &mut usize,
    limit: usize,
) -> Result<bool> {
    let mut buffer = [0u8; 65536];
    match pipe.read(&mut buffer) {
        Ok(0) => Ok(true),
        Ok(length) => {
            *total += length;
            ensure!(*total <= limit, "graphics helper exceeded output limit");
            bytes.try_reserve(length)?;
            bytes.extend_from_slice(&buffer[..length]);
            Ok(false)
        }
        Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

fn collect(child: Child, timeout: Duration) -> Result<Output> {
    collect_io(child, timeout, &[], 64 * 1024)
}

fn collect_io(
    child: Child,
    timeout: Duration,
    request: &[u8],
    output_limit: usize,
) -> Result<Output> {
    let start = Instant::now();
    let mut child = OwnedChild {
        child,
        reaped: false,
    };
    let mut stdout = child.child.stdout.take().context("missing helper stdout")?;
    let mut stderr = child.child.stderr.take().context("missing helper stderr")?;
    nonblocking(&stdout)?;
    nonblocking(&stderr)?;
    let mut stdin = child.child.stdin.take();
    if let Some(pipe) = &stdin {
        nonblocking(pipe)?;
    }
    let mut written = 0;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let (mut out_done, mut err_done) = (false, false);
    let mut total = 0;
    let mut status = None;
    loop {
        if start.elapsed() >= timeout {
            bail!("graphics helper exceeded deadline");
        }
        let progress = (total, written);
        if let Some(pipe) = &mut stdin {
            if written < request.len() {
                match pipe.write(&request[written..]) {
                    Ok(0) => bail!("graphics helper stopped accepting commands"),
                    Ok(length) => written += length,
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::WouldBlock | ErrorKind::Interrupted
                        ) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            if written == request.len() {
                stdin.take();
            }
        }
        if !out_done {
            out_done = drain(&mut stdout, &mut out, &mut total, output_limit)?;
        }
        if !err_done {
            err_done = drain(&mut stderr, &mut err, &mut total, output_limit)?;
            ensure!(
                err.len() <= 64 * 1024,
                "graphics helper exceeded diagnostic output limit"
            );
        }
        if status.is_none() {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    child.child.id(),
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if result < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() != ErrorKind::Interrupted {
                    return Err(error.into());
                }
            } else if {
                #[cfg(target_os = "linux")]
                let pid = unsafe { info.si_pid() };
                #[cfg(not(target_os = "linux"))]
                let pid = info.si_pid;
                pid != 0
            } {
                child.kill_group();
                status = Some(child.child.wait()?);
                child.reaped = true;
            }
        }
        if out_done && err_done {
            if let Some(status) = status {
                return Ok(Output {
                    status,
                    stdout: out,
                    stderr: err,
                });
            }
        }
        if progress == (total, written) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_context_never_starts_a_fallback_or_splits_its_deadline() {
        let timeout = Duration::from_secs(3);
        let strict = Backend::select(Some("auto"), true).unwrap();
        assert_eq!(strict, Backend::Radv);
        assert_eq!(strict.gpu_budget(timeout), timeout);
        assert!(Backend::select(None, true).is_err());
        assert!(Backend::select(Some("software"), true).is_err());
        assert_eq!(Backend::select(None, false).unwrap(), Backend::Software);
        assert_eq!(Backend::select(Some("auto"), false).unwrap().gpu_budget(timeout),
                   Duration::from_secs(2));
    }

    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    fn child(script: &str) -> Child {
        Command::new("/bin/sh")
            .args(["-c", script])
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap()
    }

    #[test]
    fn single_readback_reuses_received_frame_storage() {
        let batch = crate::protocol::Batch {
            width: 2,
            height: 1,
            commands: vec![crate::protocol::Command::ReadPixels],
        };
        // Complete session frame: outer length, image length, two pixels, completion.
        let wire = b"\x11\0\0\0\x08\0\0\0\xff\0\0\xff\0\xff\0\xff\0DONE".to_vec();
        let storage = wire.as_ptr();
        let result = decode_images(&batch, wire).unwrap();
        assert!(result.errors.is_empty());
        let replies = result.replies;
        assert_eq!(replies, vec![vec![255, 0, 0, 255, 0, 255, 0, 255]]);
        assert_eq!(
            replies[0].as_ptr(),
            storage,
            "single readback allocated another pixel buffer"
        );
    }

    #[test]
    fn failed_query_status_discards_payload_without_discarding_other_replies() {
        use crate::protocol::{Batch, Command as Draw};
        let batch = Batch {
            width: 1,
            height: 1,
            commands: vec![Draw::Clear([0.; 4]), Draw::ReadPixels, Draw::GetError],
        };
        let mut wire = 23u32.to_le_bytes().to_vec();
        for value in [0xdeadbeefu32, 0x0506] {
            wire.extend(4u32.to_le_bytes());
            wire.extend(value.to_le_bytes());
        }
        wire.extend_from_slice(b"\0\x05\0DONE");
        let result = decode_images(&batch, wire).unwrap();
        assert_eq!(
            result.errors,
            vec![CommandError {
                command_index: 1,
                code: 0x0506
            }]
        );
        assert_eq!(
            result.replies,
            vec![vec![], 0x0506u32.to_le_bytes().to_vec()]
        );
    }

    #[test]
    fn session_reply_decoder_preserves_order_and_rejects_malformed_frames() {
        use crate::protocol::{Batch, Command as Draw};
        let batch = Batch {
            width: 2,
            height: 1,
            commands: vec![Draw::ShaderStatus(1), Draw::ReadPixels],
        };
        let wire =
            b"\x1a\0\0\0\x04\0\0\0\x01\0\0\0\x08\0\0\0\xff\0\0\xff\0\xff\0\xff\0\0DONE".to_vec();
        assert_eq!(
            decode_images(&batch, wire.clone()).unwrap().replies,
            vec![vec![1, 0, 0, 0], vec![255, 0, 0, 255, 0, 255, 0, 255]]
        );
        for length in 0..20 {
            let mut truncated = ((length + 6) as u32).to_le_bytes().to_vec();
            truncated.extend_from_slice(&wire[4..4 + length]);
            truncated.extend_from_slice(b"\0\0DONE");
            assert!(
                decode_images(&batch, truncated).is_err(),
                "payload length {length}"
            );
        }
        for offset in [0, 4, 12, 24, 25, 26] {
            let mut invalid = wire.clone();
            invalid[offset] = 0xff;
            assert!(decode_images(&batch, invalid).is_err(), "offset {offset}");
        }
        let mut trailing = wire[..24].to_vec();
        trailing.extend_from_slice(b"extra\0\0DONE");
        trailing[..4].copy_from_slice(&31u32.to_le_bytes());
        assert!(decode_images(&batch, trailing).is_err());
        let clear = Batch {
            width: 1,
            height: 1,
            commands: vec![Draw::Clear([0.; 4])],
        };
        assert!(
            decode_images(&clear, b"\x05\0\0\0\0DONE".to_vec())
                .unwrap()
                .replies
                .is_empty()
        );
        assert!(decode_images(&clear, wire).is_err());
    }

    #[test]
    fn session_timeout_reaps_helper_and_permanently_closes_session() {
        let child = Command::new("/bin/sleep")
            .arg("60")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let mut session = Session::from_child(child, 1, 1).unwrap();
        let batch = crate::protocol::Batch {
            width: 1,
            height: 1,
            commands: vec![crate::protocol::Command::ReadPixels],
        };
        let error = session
            .execute(&batch, Duration::from_millis(50))
            .unwrap_err();
        assert!(error.to_string().contains("deadline"), "{error:#}");
        assert!(
            session
                .execute(&batch, Duration::from_secs(2))
                .unwrap_err()
                .to_string()
                .contains("closed")
        );
        assert_eq!(
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    #[test]
    fn session_rejects_missing_completion_and_drop_reaps_helper() {
        let child = Command::new("/bin/sh")
            .args([
                "-c",
                "printf '\\005\\000\\000\\000\\000FAIL'; exec /bin/sleep 60",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let mut session = Session::from_child(child, 1, 1).unwrap();
        let batch = crate::protocol::Batch {
            width: 1,
            height: 1,
            commands: vec![crate::protocol::Command::Clear([0.; 4])],
        };
        assert!(
            session
                .execute(&batch, Duration::from_secs(2))
                .unwrap_err()
                .to_string()
                .contains("completion")
        );
        assert_eq!(
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
        let child = Command::new("/bin/sleep")
            .arg("60")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        drop(Session::from_child(child, 1, 1).unwrap());
        assert_eq!(
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    #[test]
    fn collects_both_pipes_and_exit_status() {
        let output = collect(
            child("printf result; printf diagnostic >&2; exit 7"),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(output.stdout, b"result");
        assert_eq!(output.stderr, b"diagnostic");
        assert_eq!(output.status.code(), Some(7));
    }

    #[test]
    fn deadline_kills_and_reaps_stalled_helper_and_next_run_succeeds() {
        let process = child("exec /bin/sleep 60");
        let pid = process.id() as i32;
        let start = Instant::now();
        let error = collect(process, Duration::from_millis(50)).unwrap_err();
        assert!(error.to_string().contains("deadline"), "{error:#}");
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
        assert!(
            collect(child("exit 0"), Duration::from_secs(2))
                .unwrap()
                .status
                .success()
        );
    }

    #[test]
    fn caps_output_from_a_continuously_writing_helper() {
        let error = collect(
            child("while :; do printf '01234567890123456789012345678901'; done"),
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(error.to_string().contains("output limit"), "{error:#}");
        let error = collect(
            child("while :; do printf '01234567890123456789012345678901' >&2; done"),
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(error.to_string().contains("output limit"), "{error:#}");
    }

    #[test]
    fn leader_exit_cleans_up_descendants_holding_output_pipes() {
        let start = Instant::now();
        let output = collect(
            child("/bin/sleep 60 & printf done; exit 0"),
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"done");
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    #[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
    fn probe_reports_failed_exit_and_invalid_protocol_separately() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let failed = probe(
            Path::new("/bin/false"),
            Path::new(&runtime),
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(failed.to_string().contains("exited"), "{failed:#}");
        let invalid = probe(
            Path::new("/bin/true"),
            Path::new(&runtime),
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(
            invalid
                .to_string()
                .contains("invalid graphics helper response"),
            "{invalid:#}"
        );
    }

    #[test]
    fn helper_signal_does_not_prevent_the_next_process_from_running() {
        use std::os::unix::process::ExitStatusExt;
        let output = collect(child("kill -KILL $$"), Duration::from_secs(2)).unwrap();
        assert_eq!(output.status.signal(), Some(libc::SIGKILL));
        assert!(
            collect(child("exit 0"), Duration::from_secs(2))
                .unwrap()
                .status
                .success()
        );
    }

    #[test]
    fn deadline_applies_while_helper_stops_reading_commands() {
        let process = Command::new("/bin/sh")
            .args(["-c", "printf ready; exec /bin/sleep 60"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let start = Instant::now();
        let error = collect_io(
            process,
            Duration::from_millis(50),
            &vec![1; 1024 * 1024],
            65536,
        )
        .unwrap_err();
        assert!(error.to_string().contains("deadline"), "{error:#}");
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    #[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
    fn sandbox_hides_host_files_environment_and_network_interfaces() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let process = sandbox_command(Path::new("/bin/sh"), Path::new(&runtime))
            .args(["-c", "test ! -e /root && test ! -e /etc/passwd && test ! -e /usr/bin && test ! -e /runtime/chrome && test -z \"$HOME\" || exit 9; while IFS= read -r line; do printf '%s\\n' \"$line\"; done < /proc/net/dev"])
            .env("HOME", "/root")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .process_group(0).spawn().unwrap();
        let output = collect(process, Duration::from_secs(5)).unwrap();
        assert!(
            output.status.success(),
            "{}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            if let Some((interface, _)) = line.split_once(':') {
                assert_eq!(interface.trim(), "lo");
            }
        }
    }

    #[test]
    fn rejects_incomplete_or_incorrect_rendering_results() {
        let valid = serde_json::json!({
            "api": "OpenGL ES 2.0", "version": "OpenGL ES 2.0 (ANGLE test)",
            "renderer": "ANGLE SwiftShader", "software": true,
            "webgl_compatibility": true, "robust_initialization": true,
            "robust_access": true, "client_arrays_disabled": true,
            "invalid_shader_rejected": true, "gl_error": 0, "width": 3, "height": 2,
            "rgba_bottom_up": [255,0,0,255,17,34,51,255,17,34,51,255,17,34,51,255,17,34,51,255,17,34,51,255],
            "textured_rgba_bottom_up": [63,127,191,255,63,127,191,255,63,127,191,255,63,127,191,255,63,127,191,255,63,127,191,255]
        });
        validate_probe(&valid).unwrap();
        assert!(validate_probe(&serde_json::json!({})).is_err());
        for field in valid.as_object().unwrap().keys() {
            let mut missing = valid.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(
                validate_probe(&missing).is_err(),
                "missing {field} was accepted"
            );
        }
        for (field, replacement) in [
            ("gl_error", serde_json::json!(1282)),
            ("robust_access", serde_json::json!(false)),
            ("software", serde_json::json!("true")),
            ("textured_rgba_bottom_up", serde_json::json!([])),
        ] {
            let mut wrong = valid.clone();
            wrong[field] = replacement;
            assert!(
                validate_probe(&wrong).is_err(),
                "incorrect {field} was accepted"
            );
        }
        let mut wrong_pixel = valid;
        wrong_pixel["rgba_bottom_up"][0] = serde_json::json!(0);
        assert!(validate_probe(&wrong_pixel).is_err());
    }

    #[test]
    fn missing_runtime_dir_fails_closed() {
        let missing = Path::new("/nonexistent-obscura-webgl-runtime-dir");
        assert!(validate_runtime_dir(missing).is_err());
        let empty = std::env::temp_dir().join(format!(
            "obscura-webgl-empty-rt-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&empty);
        std::fs::create_dir_all(&empty).unwrap();
        let err = validate_runtime_dir(&empty).unwrap_err();
        let _ = std::fs::remove_dir_all(&empty);
        assert!(
            err.to_string().contains("missing"),
            "expected missing library error, got: {err:#}"
        );
        let session_err = Session::start_webgl(
            Path::new("/bin/false"),
            missing,
            4,
            4,
            Duration::from_secs(2),
        )
        .err()
        .expect("missing runtime must fail closed");
        assert!(!session_err.to_string().is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn validate_probe_accepts_macos_angle_metal_identity() {
        let valid = serde_json::json!({
            "api": "OpenGL ES 2.0",
            "version": "OpenGL ES 2.0 (ANGLE 2.1.0)",
            "renderer": "ANGLE (Apple, ANGLE Metal Renderer: Apple M3, Unspecified Version)",
            "software": false,
            "webgl_compatibility": true,
            "robust_initialization": true,
            "robust_access": true,
            "client_arrays_disabled": true,
            "invalid_shader_rejected": true,
            "gl_error": 0,
            "width": 3,
            "height": 2,
            "rgba_bottom_up": [255,0,0,255,17,34,51,255,17,34,51,255,17,34,51,255,17,34,51,255,17,34,51,255],
            "textured_rgba_bottom_up": [63,127,191,255,63,127,191,255,63,127,191,255,63,127,191,255,63,127,191,255,63,127,191,255]
        });
        validate_probe(&valid).unwrap();
    }
}
