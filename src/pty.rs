use std::ffi::{CString, OsStr, OsString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::directory::{self, DirectoryFacts, MountIdentity, ObjectIdentity};
use crate::error::{PtyError, VerifyFailure};
use crate::screen::TerminalScreen;

pub const DEFAULT_ROWS: u16 = 24;
pub const DEFAULT_COLS: u16 = 80;
pub const DEFAULT_SCROLLBACK_ROWS: usize = 1000;

const STAGE_VERIFY: u8 = 1;
const STAGE_FCHDIR: u8 = 2;
const STAGE_EXEC: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitStatus {
    Exited(i32),
    Signaled(i32),
}

impl std::fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exited(code) => write!(f, "exit status {code}"),
            Self::Signaled(signal) => write!(f, "terminated by signal {signal}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseSummary {
    pub pid: Option<u32>,
    pub signaled: bool,
    pub reaped: bool,
    pub exit: Option<ExitStatus>,
}

/// A directory verified at the launch point.
pub struct VerifiedDirectory {
    pub fd: OwnedFd,
    pub facts: DirectoryFacts,
}

impl std::fmt::Debug for VerifiedDirectory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifiedDirectory")
            .field("facts", &self.facts)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum WorkingDirectory {
    Inherit,
    Path(PathBuf),
    Verified(VerifiedDirectory),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellCommand {
    pub program: OsString,
    pub args: Vec<OsString>,
}

impl ShellCommand {
    pub fn user_shell() -> Self {
        let program = std::env::var_os("SHELL")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| OsString::from("/bin/sh"));
        Self {
            program,
            args: Vec::new(),
        }
    }

    pub fn new<I, S>(program: impl Into<OsString>, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }
}

pub struct SpawnRequest {
    pub command: ShellCommand,
    pub working_directory: WorkingDirectory,
    pub rows: u16,
    pub cols: u16,
    pub env: Vec<(OsString, OsString)>,
    pub output_tap: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
}

impl SpawnRequest {
    pub fn new(command: ShellCommand, working_directory: WorkingDirectory) -> Self {
        Self {
            command,
            working_directory,
            rows: DEFAULT_ROWS,
            cols: DEFAULT_COLS,
            env: Vec::new(),
            output_tap: None,
        }
    }
}

enum PreparedDirectory {
    None,
    Path(OwnedFd),
    Verified {
        fd: OwnedFd,
        path: CString,
        object: ObjectIdentity,
        mount: MountIdentity,
    },
}

struct ChildExec {
    program: *const libc::c_char,
    argv: *const *const libc::c_char,
    envp: *const *const libc::c_char,
    slave_fd: RawFd,
    master_fd: RawFd,
    err_read: RawFd,
    err_write: RawFd,
    dir_fd: Option<RawFd>,
    dir_path: Option<*const libc::c_char>,
    object: Option<ObjectIdentity>,
    mount: Option<MountIdentity>,
}

pub struct PtyChild {
    pid: libc::pid_t,
    master: Arc<Mutex<Option<OwnedFd>>>,
    wake_write: OwnedFd,
    reader: Option<JoinHandle<()>>,
    screen: Arc<Mutex<TerminalScreen>>,
    stop: Arc<AtomicBool>,
    eof: Arc<AtomicBool>,
    exit: Option<ExitStatus>,
    rows: u16,
    cols: u16,
}

impl PtyChild {
    pub fn pid(&self) -> u32 {
        self.pid as u32
    }

    pub fn screen(&self) -> Arc<Mutex<TerminalScreen>> {
        Arc::clone(&self.screen)
    }

    pub fn eof(&self) -> bool {
        self.eof.load(Ordering::Relaxed)
    }

    pub fn size(&self) -> (u16, u16) {
        (self.rows, self.cols)
    }

    pub fn exit_status(&self) -> Option<ExitStatus> {
        self.exit.clone()
    }

    pub fn foreground_pgrp(&self) -> Option<i32> {
        let guard = lock_master(&self.master);
        let fd = guard.as_ref()?;
        // SAFETY: fd is a valid pseudo-terminal master descriptor.
        let pgrp = unsafe { libc::tcgetpgrp(fd.as_raw_fd()) };
        if pgrp > 0 {
            Some(pgrp)
        } else {
            None
        }
    }

    pub fn write_input(&self, bytes: &[u8]) -> Result<(), PtyError> {
        let guard = lock_master(&self.master);
        let Some(fd) = guard.as_ref() else {
            return Err(PtyError::Closed);
        };
        write_all_fd(fd.as_raw_fd(), bytes, Duration::from_secs(2))
    }

    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<(), PtyError> {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let guard = lock_master(&self.master);
        let Some(fd) = guard.as_ref() else {
            return Err(PtyError::Closed);
        };
        let size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: fd is a valid pseudo-terminal descriptor and size is a valid winsize.
        let rc = unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCSWINSZ, &size) };
        if rc != 0 {
            return Err(PtyError::Io {
                errno: last_errno(),
            });
        }
        self.rows = rows;
        self.cols = cols;
        Ok(())
    }

    pub fn try_wait(&mut self) -> Option<ExitStatus> {
        if let Some(status) = self.exit.clone() {
            return Some(status);
        }
        let mut raw = 0;
        // SAFETY: waitpid with WNOHANG has no preconditions beyond a valid pid.
        let rc = unsafe { libc::waitpid(self.pid, &mut raw, libc::WNOHANG) };
        if rc == self.pid {
            let status = if libc::WIFEXITED(raw) {
                ExitStatus::Exited(libc::WEXITSTATUS(raw))
            } else if libc::WIFSIGNALED(raw) {
                ExitStatus::Signaled(libc::WTERMSIG(raw))
            } else {
                ExitStatus::Exited(-1)
            };
            self.exit = Some(status.clone());
            Some(status)
        } else {
            None
        }
    }

    pub fn wait_timeout(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.try_wait() {
                return Some(status);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Close the PTY and only the supervised child, then report what was observed.
    ///
    /// Processes that already left this child's supervision are not claimed as
    /// terminated; the summary records only the child we signaled and reaped.
    pub fn close_confirmed(&mut self) -> CloseSummary {
        if let Some(exit) = self.exit.clone() {
            self.stop_reader_and_close_master();
            return CloseSummary {
                pid: Some(self.pid as u32),
                signaled: false,
                reaped: true,
                exit: Some(exit),
            };
        }

        self.stop_reader_and_close_master();
        let mut signaled = false;
        if self.try_wait().is_none() {
            // SAFETY: the pid was created by this process and has not been reaped yet.
            signaled = unsafe { libc::kill(self.pid, libc::SIGHUP) == 0 };
            if self.wait_timeout(Duration::from_millis(200)).is_none() {
                // SAFETY: same supervised child pid.
                unsafe {
                    libc::kill(self.pid, libc::SIGTERM);
                }
                if self.wait_timeout(Duration::from_millis(300)).is_none() {
                    // SAFETY: same supervised child pid.
                    unsafe {
                        libc::kill(self.pid, libc::SIGKILL);
                    }
                    let _ = self.wait_timeout(Duration::from_millis(500));
                }
            }
        }
        CloseSummary {
            pid: Some(self.pid as u32),
            signaled,
            reaped: self.exit.is_some(),
            exit: self.exit.clone(),
        }
    }

    fn stop_reader_and_close_master(&mut self) {
        if let Some(handle) = self.reader.take() {
            self.stop.store(true, Ordering::SeqCst);
            let byte = [1u8];
            // SAFETY: wake_write is a valid descriptor owned by this struct.
            unsafe {
                libc::write(self.wake_write.as_raw_fd(), byte.as_ptr().cast(), 1);
            }
            let _ = handle.join();
        }
        let mut guard = lock_master(&self.master);
        guard.take();
    }
}

impl Drop for PtyChild {
    fn drop(&mut self) {
        let _ = self.close_confirmed();
    }
}

pub fn spawn(request: SpawnRequest) -> Result<PtyChild, PtyError> {
    let rows = request.rows.max(1);
    let cols = request.cols.max(1);

    let pwd = match &request.working_directory {
        WorkingDirectory::Inherit => None,
        WorkingDirectory::Path(path) => Some(path.clone()),
        WorkingDirectory::Verified(verified) => Some(verified.facts.path.clone()),
    };
    let mut env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    upsert_env(&mut env, "TERM", OsStr::new("xterm-256color"));
    if let Some(pwd) = &pwd {
        upsert_env(&mut env, "PWD", pwd.as_os_str());
    }
    for (key, value) in &request.env {
        upsert_env(&mut env, key, value);
    }

    let program = resolve_program(&request.command.program, &env)?;
    let program_c =
        CString::new(program.as_os_str().as_bytes()).map_err(|_| PtyError::ExecFailed {
            errno: libc::EINVAL,
        })?;

    let mut argv_strings = Vec::with_capacity(request.command.args.len() + 1);
    argv_strings.push(program_c.clone());
    for arg in &request.command.args {
        argv_strings.push(CString::new(arg.as_os_str().as_bytes()).map_err(|_| {
            PtyError::ExecFailed {
                errno: libc::EINVAL,
            }
        })?);
    }
    let mut argv_ptrs: Vec<*const libc::c_char> =
        argv_strings.iter().map(|item| item.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());

    let mut env_strings = Vec::with_capacity(env.len());
    for (key, value) in &env {
        let mut bytes = key.as_os_str().as_bytes().to_vec();
        bytes.push(b'=');
        bytes.extend_from_slice(value.as_os_str().as_bytes());
        env_strings.push(CString::new(bytes).map_err(|_| PtyError::ExecFailed {
            errno: libc::EINVAL,
        })?);
    }
    let mut env_ptrs: Vec<*const libc::c_char> =
        env_strings.iter().map(|item| item.as_ptr()).collect();
    env_ptrs.push(std::ptr::null());

    let prepared_dir = match request.working_directory {
        WorkingDirectory::Inherit => PreparedDirectory::None,
        WorkingDirectory::Path(path) => {
            let fd = directory::open_directory_fd(&path)
                .map_err(|errno| PtyError::FchdirFailed { errno })?;
            PreparedDirectory::Path(fd)
        }
        WorkingDirectory::Verified(verified) => {
            let path = CString::new(verified.facts.path.as_os_str().as_bytes()).map_err(|_| {
                PtyError::VerifyFailed {
                    reason: VerifyFailure::PathChanged,
                }
            })?;
            PreparedDirectory::Verified {
                fd: verified.fd,
                path,
                object: verified.facts.object,
                mount: verified.facts.mount,
            }
        }
    };

    let (master, slave) = open_pty()?;
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: master is a valid pseudo-terminal descriptor and size is valid.
    unsafe {
        libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size);
    }

    let mut err_fds = [0i32; 2];
    // SAFETY: on Linux pipe2 writes two descriptors into the provided array.
    if unsafe { libc::pipe2(err_fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(PtyError::OpenFailed {
            errno: last_errno(),
        });
    }
    let err_read = unsafe { OwnedFd::from_raw_fd(err_fds[0]) };
    let err_write = unsafe { OwnedFd::from_raw_fd(err_fds[1]) };

    let mut wake_fds = [0i32; 2];
    // SAFETY: same as above; O_NONBLOCK keeps the wake write non-blocking.
    if unsafe { libc::pipe2(wake_fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return Err(PtyError::OpenFailed {
            errno: last_errno(),
        });
    }
    let wake_read = unsafe { OwnedFd::from_raw_fd(wake_fds[0]) };
    let wake_write = unsafe { OwnedFd::from_raw_fd(wake_fds[1]) };

    let (dir_fd, dir_path, object, mount) = match &prepared_dir {
        PreparedDirectory::None => (None, None, None, None),
        PreparedDirectory::Path(fd) => (Some(fd.as_raw_fd()), None, None, None),
        PreparedDirectory::Verified {
            fd,
            path,
            object,
            mount,
        } => (
            Some(fd.as_raw_fd()),
            Some(path.as_ptr()),
            Some(*object),
            Some(*mount),
        ),
    };

    let child_exec = ChildExec {
        program: program_c.as_ptr(),
        argv: argv_ptrs.as_ptr(),
        envp: env_ptrs.as_ptr(),
        slave_fd: slave.as_raw_fd(),
        master_fd: master.as_raw_fd(),
        err_read: err_read.as_raw_fd(),
        err_write: err_write.as_raw_fd(),
        dir_fd,
        dir_path,
        object,
        mount,
    };

    // SAFETY: fork is safe here; the child branch only performs async-signal-safe
    // raw syscalls and never allocates before execve.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(PtyError::OpenFailed {
            errno: last_errno(),
        });
    }
    if pid == 0 {
        // SAFETY: in the child, run_child never returns.
        unsafe {
            run_child(child_exec);
        }
    }

    // Parent: release the child-side descriptors before reading the exec status.
    drop(slave);
    drop(err_write);
    drop(prepared_dir);

    let mut buf = [0u8; 8];
    let mut filled = 0usize;
    let err_fd = err_read.as_raw_fd();
    loop {
        let remaining = 8 - filled;
        // SAFETY: err_fd is a valid pipe read descriptor and buf has capacity.
        let n = unsafe { libc::read(err_fd, buf[filled..].as_mut_ptr().cast(), remaining) };
        if n == 0 {
            break;
        }
        if n < 0 {
            let errno = last_errno();
            if errno == libc::EINTR {
                continue;
            }
            break;
        }
        filled += n as usize;
        if filled == 8 {
            break;
        }
    }
    drop(err_read);

    if filled == 8 {
        reap_blocking(pid);
        return Err(decode_child_error(&buf));
    }
    if filled != 0 {
        reap_blocking(pid);
        return Err(PtyError::Io {
            errno: libc::EPROTO,
        });
    }

    let flags = unsafe { libc::fcntl(master.as_raw_fd(), libc::F_GETFL) };
    if flags >= 0 {
        // SAFETY: master is a valid descriptor and flags came from F_GETFL.
        unsafe {
            libc::fcntl(master.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
    let read_raw = unsafe { libc::fcntl(master.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if read_raw < 0 {
        let errno = last_errno();
        reap_blocking(pid);
        return Err(PtyError::OpenFailed { errno });
    }
    let read_fd = unsafe { OwnedFd::from_raw_fd(read_raw) };

    let master = Arc::new(Mutex::new(Some(master)));
    let screen = Arc::new(Mutex::new(TerminalScreen::new(
        rows as usize,
        cols as usize,
        DEFAULT_SCROLLBACK_ROWS,
    )));
    let stop = Arc::new(AtomicBool::new(false));
    let eof = Arc::new(AtomicBool::new(false));

    let reader_master = Arc::clone(&master);
    let reader_screen = Arc::clone(&screen);
    let reader_stop = Arc::clone(&stop);
    let reader_eof = Arc::clone(&eof);
    let output_tap = request.output_tap;
    let reader = match std::thread::Builder::new()
        .name(format!("luwe-pty-{pid}"))
        .spawn(move || {
            reader_loop(
                read_fd,
                reader_master,
                reader_screen,
                wake_read,
                reader_stop,
                reader_eof,
                output_tap,
            );
        }) {
        Ok(handle) => handle,
        Err(error) => {
            let errno = error.raw_os_error().unwrap_or(libc::EIO);
            // SAFETY: pid is our unreaped child and has not been exec'd yet.
            unsafe {
                libc::kill(pid, libc::SIGHUP);
                libc::kill(pid, libc::SIGKILL);
            }
            reap_blocking(pid);
            lock_master(&master).take();
            return Err(PtyError::Io { errno });
        }
    };

    Ok(PtyChild {
        pid,
        master,
        wake_write,
        reader: Some(reader),
        screen,
        stop,
        eof,
        exit: None,
        rows,
        cols,
    })
}

fn open_pty() -> Result<(OwnedFd, OwnedFd), PtyError> {
    // SAFETY: posix_openpt has no preconditions.
    let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if master < 0 {
        return Err(PtyError::OpenFailed {
            errno: last_errno(),
        });
    }
    let master = unsafe { OwnedFd::from_raw_fd(master) };
    // SAFETY: master is a valid PTY master descriptor.
    if unsafe { libc::grantpt(master.as_raw_fd()) } != 0 {
        return Err(PtyError::OpenFailed {
            errno: last_errno(),
        });
    }
    // SAFETY: same as above.
    if unsafe { libc::unlockpt(master.as_raw_fd()) } != 0 {
        return Err(PtyError::OpenFailed {
            errno: last_errno(),
        });
    }
    let mut name = [0 as libc::c_char; 256];
    // SAFETY: name is a writable buffer of 256 bytes.
    let rc = unsafe { libc::ptsname_r(master.as_raw_fd(), name.as_mut_ptr(), name.len()) };
    if rc != 0 {
        return Err(PtyError::OpenFailed { errno: rc });
    }
    // SAFETY: ptsname_r returned a NUL-terminated path in name.
    let slave = unsafe {
        libc::open(
            name.as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        )
    };
    if slave < 0 {
        return Err(PtyError::OpenFailed {
            errno: last_errno(),
        });
    }
    let slave = unsafe { OwnedFd::from_raw_fd(slave) };
    Ok((master, slave))
}

unsafe fn run_child(exec: ChildExec) -> ! {
    libc::close(exec.err_read);

    // Reset inherited signal state so the child sees normal terminal signals.
    let mut action: libc::sigaction = std::mem::zeroed();
    action.sa_sigaction = libc::SIG_DFL;
    libc::sigemptyset(&mut action.sa_mask);
    for signal in [
        libc::SIGPIPE,
        libc::SIGINT,
        libc::SIGQUIT,
        libc::SIGTERM,
        libc::SIGHUP,
        libc::SIGCHLD,
    ] {
        libc::sigaction(signal, &action, std::ptr::null_mut());
    }
    let mut mask: libc::sigset_t = std::mem::zeroed();
    libc::sigemptyset(&mut mask);
    libc::sigprocmask(libc::SIG_SETMASK, &mask, std::ptr::null_mut());

    libc::setsid();
    libc::ioctl(exec.slave_fd, libc::TIOCSCTTY, 0);
    libc::dup2(exec.slave_fd, 0);
    libc::dup2(exec.slave_fd, 1);
    libc::dup2(exec.slave_fd, 2);
    if exec.slave_fd > 2 {
        libc::close(exec.slave_fd);
    }
    libc::close(exec.master_fd);

    // Keep the error pipe and pinned directory fd open until execve, but close
    // every other inherited descriptor on exec.
    if libc::close_range(3, u32::MAX, libc::CLOSE_RANGE_CLOEXEC as libc::c_int) != 0 {
        for fd in 3..1024 {
            if fd == exec.err_write || Some(fd) == exec.dir_fd {
                continue;
            }
            libc::close(fd);
        }
    }

    if let Some(dir_fd) = exec.dir_fd {
        if let (Some(path), Some(object), Some(mount)) = (exec.dir_path, exec.object, exec.mount) {
            if let Err(reason) = directory::check_fd_identity_raw(dir_fd, &object, &mount) {
                child_fail(exec.err_write, STAGE_VERIFY, verify_code(reason));
            }
            if let Err(reason) = directory::check_path_identity_raw(path, &object, &mount) {
                child_fail(exec.err_write, STAGE_VERIFY, verify_code(reason));
            }
            if let Err(reason) = directory::check_traversal_raw(dir_fd) {
                child_fail(exec.err_write, STAGE_VERIFY, verify_code(reason));
            }
            if libc::fchdir(dir_fd) != 0 {
                child_fail(exec.err_write, STAGE_FCHDIR, *libc::__errno_location());
            }
            // This is the last directory check before execve; after it the
            // child only calls execve and never re-resolves the path.
            if let Err(reason) = directory::check_path_identity_raw(path, &object, &mount) {
                child_fail(exec.err_write, STAGE_VERIFY, verify_code(reason));
            }
            libc::close(dir_fd);
        } else if libc::fchdir(dir_fd) != 0 {
            child_fail(exec.err_write, STAGE_FCHDIR, *libc::__errno_location());
        }
    }

    libc::execve(exec.program, exec.argv, exec.envp);
    child_fail(exec.err_write, STAGE_EXEC, *libc::__errno_location());
}

unsafe fn child_fail(err_fd: RawFd, stage: u8, errno: i32) -> ! {
    let mut buf = [0u8; 8];
    buf[0] = stage;
    buf[4..8].copy_from_slice(&errno.to_le_bytes());
    let _ = libc::write(err_fd, buf.as_ptr().cast(), buf.len());
    libc::_exit(127);
}

fn verify_code(reason: VerifyFailure) -> i32 {
    match reason {
        VerifyFailure::ObjectChanged => 1,
        VerifyFailure::PathChanged => 2,
        VerifyFailure::VolumeUnmounted => 3,
        VerifyFailure::PermissionDenied => 4,
    }
}

fn decode_child_error(buf: &[u8; 8]) -> PtyError {
    let stage = buf[0];
    let code = i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    match stage {
        STAGE_VERIFY => {
            let reason = match code {
                1 => VerifyFailure::ObjectChanged,
                2 => VerifyFailure::PathChanged,
                3 => VerifyFailure::VolumeUnmounted,
                4 => VerifyFailure::PermissionDenied,
                _ => VerifyFailure::ObjectChanged,
            };
            PtyError::VerifyFailed { reason }
        }
        STAGE_FCHDIR => PtyError::FchdirFailed { errno: code },
        STAGE_EXEC => PtyError::ExecFailed { errno: code },
        _ => PtyError::Io { errno: code },
    }
}

fn reap_blocking(pid: libc::pid_t) {
    let mut status = 0;
    loop {
        // SAFETY: pid is the child created by this process and not yet reaped.
        let rc = unsafe { libc::waitpid(pid, &mut status, 0) };
        if rc < 0 && last_errno() == libc::EINTR {
            continue;
        }
        break;
    }
}

fn reader_loop(
    read_fd: OwnedFd,
    master: Arc<Mutex<Option<OwnedFd>>>,
    screen: Arc<Mutex<TerminalScreen>>,
    wake_read: OwnedFd,
    stop: Arc<AtomicBool>,
    eof: Arc<AtomicBool>,
    output_tap: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
) {
    let mut buf = [0u8; 8192];
    let mut poll_fds = [
        libc::pollfd {
            fd: read_fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake_read.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        poll_fds[0].revents = 0;
        poll_fds[1].revents = 0;
        // SAFETY: poll_fds is a valid array of two pollfd values.
        let rc = unsafe { libc::poll(poll_fds.as_mut_ptr(), 2, 200) };
        if rc < 0 {
            if last_errno() == libc::EINTR {
                continue;
            }
            break;
        }
        if rc == 0 {
            continue;
        }
        if poll_fds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            break;
        }
        if poll_fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) == 0 {
            continue;
        }
        // SAFETY: poll_fds[0].fd is the valid PTY read descriptor and buf is writable.
        let n = unsafe { libc::read(poll_fds[0].fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            if let Some(tap) = &output_tap {
                let _ = tap.send(buf[..n as usize].to_vec());
            }
            let responses = {
                let mut guard = match screen.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                guard.feed(&buf[..n as usize]);
                guard.take_responses()
            };
            if !responses.is_empty() {
                let guard = lock_master(&master);
                if let Some(fd) = guard.as_ref() {
                    let _ = write_all_fd(fd.as_raw_fd(), &responses, Duration::from_millis(200));
                }
            }
        } else if n == 0 {
            eof.store(true, Ordering::Relaxed);
            break;
        } else {
            let errno = last_errno();
            if errno == libc::EINTR || errno == libc::EAGAIN || errno == libc::EWOULDBLOCK {
                continue;
            }
            eof.store(true, Ordering::Relaxed);
            break;
        }
    }
    eof.store(true, Ordering::Relaxed);
}

fn write_all_fd(fd: RawFd, mut bytes: &[u8], timeout: Duration) -> Result<(), PtyError> {
    let deadline = Instant::now() + timeout;
    while !bytes.is_empty() {
        let now = Instant::now();
        if now >= deadline {
            return Err(PtyError::Timeout);
        }
        let remaining_ms = (deadline - now).as_millis().min(i32::MAX as u128) as i32;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: pfd is a valid single pollfd value.
        let rc = unsafe { libc::poll(&mut pfd, 1, remaining_ms) };
        if rc < 0 {
            let errno = last_errno();
            if errno == libc::EINTR {
                continue;
            }
            return Err(PtyError::Io { errno });
        }
        if rc == 0 {
            return Err(PtyError::Timeout);
        }
        if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(PtyError::Closed);
        }
        // SAFETY: fd is a valid descriptor and bytes points to initialized memory.
        let n = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
        if n > 0 {
            bytes = &bytes[n as usize..];
        } else if n == 0 {
            return Err(PtyError::Closed);
        } else {
            let errno = last_errno();
            if errno == libc::EINTR || errno == libc::EAGAIN || errno == libc::EWOULDBLOCK {
                continue;
            }
            return Err(PtyError::Io { errno });
        }
    }
    Ok(())
}

fn resolve_program(program: &OsStr, env: &[(OsString, OsString)]) -> Result<PathBuf, PtyError> {
    let bytes = program.as_bytes();
    if bytes.is_empty() {
        return Err(PtyError::ExecFailed {
            errno: libc::ENOENT,
        });
    }
    if bytes.contains(&b'/') {
        let path = PathBuf::from(program);
        if path.is_absolute() {
            return Ok(path);
        }
        let cwd = std::env::current_dir().map_err(|error| PtyError::ExecFailed {
            errno: error.raw_os_error().unwrap_or(libc::ENOENT),
        })?;
        return Ok(cwd.join(path));
    }
    let search_path = env
        .iter()
        .find(|(key, _)| key.as_os_str().as_bytes() == b"PATH")
        .map(|(_, value)| value.clone())
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_else(|| OsString::from("/usr/local/bin:/usr/bin:/bin"));
    for directory in std::env::split_paths(&search_path) {
        let candidate = directory.join(program);
        if is_executable(&candidate) {
            return Ok(candidate);
        }
    }
    Err(PtyError::ExecFailed {
        errno: libc::ENOENT,
    })
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(metadata) => metadata.is_file() && metadata.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

fn upsert_env(env: &mut Vec<(OsString, OsString)>, key: impl AsRef<OsStr>, value: &OsStr) {
    let key = key.as_ref();
    if let Some(existing) = env
        .iter_mut()
        .find(|(existing_key, _)| existing_key.as_os_str() == key)
    {
        existing.1 = value.to_os_string();
    } else {
        env.push((key.to_os_string(), value.to_os_string()));
    }
}

fn lock_master(master: &Mutex<Option<OwnedFd>>) -> std::sync::MutexGuard<'_, Option<OwnedFd>> {
    match master.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn last_errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_shell_defaults_to_an_executable_path() {
        let shell = ShellCommand::user_shell();
        assert!(!shell.program.is_empty());
    }

    #[test]
    fn program_lookup_resolves_bare_names_from_path() {
        let env = vec![(OsString::from("PATH"), OsString::from("/usr/bin:/bin"))];
        let resolved = resolve_program(OsStr::new("sh"), &env).expect("sh resolves");
        assert!(resolved.is_absolute());
        assert!(resolved.ends_with("sh"));
    }

    #[test]
    fn missing_program_is_reported_as_exec_failure() {
        let env = vec![(OsString::from("PATH"), OsString::from("/nonexistent"))];
        let error = resolve_program(OsStr::new("definitely-not-a-program"), &env)
            .expect_err("missing program must fail");
        assert_eq!(
            error,
            PtyError::ExecFailed {
                errno: libc::ENOENT
            }
        );
    }
}
