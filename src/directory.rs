use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::error::{HandoffError, VerifyFailure};

const STATX_MASK: libc::c_uint = libc::STATX_BASIC_STATS | libc::STATX_MNT_ID;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObjectIdentity {
    pub dev_major: u32,
    pub dev_minor: u32,
    pub ino: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MountIdentity {
    pub mnt_id: u64,
    pub dev_major: u32,
    pub dev_minor: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VolumeId {
    pub mnt_id: u64,
    pub dev_major: u32,
    pub dev_minor: u32,
}

impl From<MountIdentity> for VolumeId {
    fn from(mount: MountIdentity) -> Self {
        Self {
            mnt_id: mount.mnt_id,
            dev_major: mount.dev_major,
            dev_minor: mount.dev_minor,
        }
    }
}

/// Semantic location fields locked when the user chose the directory.
///
/// The path is only a binding for the final check; the object and volume
/// identities carry the verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocationReference {
    pub path_binding: PathBuf,
    pub object: ObjectIdentity,
    pub mount: MountIdentity,
    pub volume: VolumeId,
    pub source_token: String,
}

/// A handle pinned to the directory object selected at click time.
pub struct LockedDirectory {
    pub fd: OwnedFd,
    pub path: PathBuf,
    pub object: ObjectIdentity,
    pub mount: MountIdentity,
    pub volume: VolumeId,
}

impl std::fmt::Debug for LockedDirectory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LockedDirectory")
            .field("path", &self.path)
            .field("object", &self.object)
            .field("mount", &self.mount)
            .field("volume", &self.volume)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryFacts {
    pub path: PathBuf,
    pub object: ObjectIdentity,
    pub mount: MountIdentity,
    pub volume: VolumeId,
}

struct StatInfo {
    object: ObjectIdentity,
    mount: MountIdentity,
    is_dir: bool,
}

fn identity_from_statx(stx: &libc::statx) -> StatInfo {
    StatInfo {
        object: ObjectIdentity {
            dev_major: stx.stx_dev_major,
            dev_minor: stx.stx_dev_minor,
            ino: stx.stx_ino,
        },
        mount: MountIdentity {
            mnt_id: stx.stx_mnt_id,
            dev_major: stx.stx_dev_major,
            dev_minor: stx.stx_dev_minor,
        },
        is_dir: (u32::from(stx.stx_mode) & libc::S_IFMT) == libc::S_IFDIR,
    }
}

fn cstring_path(path: &Path) -> Result<CString, HandoffError> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| HandoffError::LocationUnverified)
}

fn statx_path(path: &Path) -> Result<StatInfo, i32> {
    let c_path = cstring_path(path).map_err(|_| libc::EINVAL)?;
    let mut stx: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: c_path is a valid NUL-terminated path and stx is a valid writable buffer.
    let rc = unsafe { libc::statx(libc::AT_FDCWD, c_path.as_ptr(), 0, STATX_MASK, &mut stx) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO));
    }
    Ok(identity_from_statx(&stx))
}

fn statx_fd(fd: RawFd) -> Result<StatInfo, i32> {
    let empty = CString::new("").expect("empty C string");
    let mut stx: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: fd is a valid descriptor and stx is a valid writable buffer.
    let rc = unsafe {
        libc::statx(
            fd,
            empty.as_ptr(),
            libc::AT_EMPTY_PATH,
            STATX_MASK,
            &mut stx,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO));
    }
    Ok(identity_from_statx(&stx))
}

pub(crate) fn open_directory_fd(path: &Path) -> Result<OwnedFd, i32> {
    let c_path = cstring_path(path).map_err(|_| libc::EINVAL)?;
    // O_PATH pins the directory object without requiring read permission; only
    // traversal permission is needed to enter it later with fchdir.
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO));
    }
    // SAFETY: fd is a newly opened descriptor owned by this function.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn traversal_allowed(fd: RawFd) -> Result<(), i32> {
    let dot = CString::new(".").expect("dot C string");
    // SAFETY: fd is a valid descriptor and dot is a valid NUL-terminated path.
    let rc = unsafe { libc::faccessat(fd, dot.as_ptr(), libc::X_OK, libc::AT_EACCESS) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO));
    }
    Ok(())
}

/// Capture the current object, mount instance and path binding for a directory.
///
/// This models the point where Files locks the selected location.
pub fn capture_location(
    path: &Path,
    source_token: impl Into<String>,
) -> Result<LocationReference, HandoffError> {
    let canonical = std::fs::canonicalize(path).map_err(|_| HandoffError::LocationUnverified)?;
    let info = statx_path(&canonical).map_err(|errno| {
        if errno == libc::EACCES || errno == libc::EPERM {
            HandoffError::PermissionDenied
        } else {
            HandoffError::LocationUnverified
        }
    })?;
    if !info.is_dir {
        return Err(HandoffError::UnsupportedLocationType);
    }
    let fd = open_directory_fd(&canonical).map_err(|errno| {
        if errno == libc::EACCES || errno == libc::EPERM {
            HandoffError::PermissionDenied
        } else {
            HandoffError::LocationUnverified
        }
    })?;
    traversal_allowed(fd.as_raw_fd()).map_err(|errno| {
        if errno == libc::EACCES || errno == libc::EPERM {
            HandoffError::PermissionDenied
        } else {
            HandoffError::LocationUnverified
        }
    })?;
    Ok(LocationReference {
        path_binding: canonical,
        object: info.object,
        mount: info.mount,
        volume: info.mount.into(),
        source_token: source_token.into(),
    })
}

/// Open the directory object pinned by a location reference.
pub fn open_locked_directory(
    reference: &LocationReference,
) -> Result<LockedDirectory, HandoffError> {
    let fd = open_directory_fd(&reference.path_binding).map_err(|errno| {
        if errno == libc::EACCES || errno == libc::EPERM {
            HandoffError::PermissionDenied
        } else {
            HandoffError::LocationUnverified
        }
    })?;
    Ok(LockedDirectory {
        fd,
        path: reference.path_binding.clone(),
        object: reference.object,
        mount: reference.mount,
        volume: reference.volume,
    })
}

/// Return whether the locked volume instance is still present in the mount table.
pub fn default_volume_is_current(volume: &VolumeId, path: &Path) -> bool {
    if let Ok(mountinfo) = std::fs::read_to_string("/proc/self/mountinfo") {
        for line in mountinfo.lines() {
            let mut fields = line.split_whitespace();
            let Some(id) = fields.next() else { continue };
            let _parent = fields.next();
            let Some(dev) = fields.next() else { continue };
            let Ok(id) = id.parse::<u64>() else { continue };
            let Some((major, minor)) = dev.split_once(':') else {
                continue;
            };
            let (Ok(major), Ok(minor)) = (major.parse::<u32>(), minor.parse::<u32>()) else {
                continue;
            };
            if id == volume.mnt_id && major == volume.dev_major && minor == volume.dev_minor {
                return true;
            }
        }
        return false;
    }
    match statx_path(path) {
        Ok(info) => {
            info.mount.mnt_id == volume.mnt_id
                && info.mount.dev_major == volume.dev_major
                && info.mount.dev_minor == volume.dev_minor
        }
        Err(_) => false,
    }
}

/// Perform the final directory check immediately before execution.
///
/// The child runs the same checks with raw syscalls in `verify_before_exec_raw`;
/// this parent-side pass catches ordinary failures before a child is created.
/// Expected identity comes from the request reference, never from the adapter's
/// handle metadata alone.
pub fn verify_locked_directory(
    locked: &LockedDirectory,
    expected: &LocationReference,
    volume_is_current: bool,
) -> Result<DirectoryFacts, HandoffError> {
    if !volume_is_current {
        return Err(HandoffError::VolumeUnmounted);
    }
    if locked.object != expected.object || locked.path != expected.path_binding {
        return Err(HandoffError::DirectoryChanged);
    }
    if locked.mount != expected.mount || locked.volume != expected.volume {
        return Err(HandoffError::VolumeUnmounted);
    }

    let fd_info = statx_fd(locked.fd.as_raw_fd()).map_err(|_| HandoffError::LocationUnverified)?;
    if !fd_info.is_dir || fd_info.object != expected.object {
        return Err(HandoffError::DirectoryChanged);
    }
    if fd_info.mount != expected.mount {
        return Err(HandoffError::VolumeUnmounted);
    }

    let path_info = match statx_path(&locked.path) {
        Ok(info) => info,
        Err(errno) if errno == libc::EACCES || errno == libc::EPERM => {
            return Err(HandoffError::PermissionDenied);
        }
        Err(_) => return Err(HandoffError::DirectoryChanged),
    };
    if path_info.mount != expected.mount {
        return Err(HandoffError::VolumeUnmounted);
    }
    if !path_info.is_dir || path_info.object != expected.object {
        return Err(HandoffError::DirectoryChanged);
    }

    traversal_allowed(locked.fd.as_raw_fd()).map_err(|errno| {
        if errno == libc::EACCES || errno == libc::EPERM {
            HandoffError::PermissionDenied
        } else {
            HandoffError::LocationUnverified
        }
    })?;

    Ok(DirectoryFacts {
        path: expected.path_binding.clone(),
        object: expected.object,
        mount: expected.mount,
        volume: expected.volume,
    })
}

/// Raw fd identity check used in the forked child before `execve`.
///
/// Only async-signal-safe syscalls are used here because the parent may be
/// multi-threaded.
pub(crate) fn check_fd_identity_raw(
    fd: RawFd,
    object: &ObjectIdentity,
    mount: &MountIdentity,
) -> Result<(), VerifyFailure> {
    let empty = b"\0";
    let mut stx: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: fd is valid, the empty path is NUL-terminated and stx is writable.
    let rc = unsafe {
        libc::statx(
            fd,
            empty.as_ptr().cast::<libc::c_char>(),
            libc::AT_EMPTY_PATH,
            STATX_MASK,
            &mut stx,
        )
    };
    if rc != 0 {
        return Err(VerifyFailure::ObjectChanged);
    }
    let info = identity_from_statx(&stx);
    if !info.is_dir || info.object != *object {
        return Err(VerifyFailure::ObjectChanged);
    }
    if info.mount != *mount {
        return Err(VerifyFailure::VolumeUnmounted);
    }
    Ok(())
}

/// Raw path binding check used in the forked child before `execve`.
pub(crate) fn check_path_identity_raw(
    path: *const libc::c_char,
    object: &ObjectIdentity,
    mount: &MountIdentity,
) -> Result<(), VerifyFailure> {
    let mut stx: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: path is a valid NUL-terminated path and stx is writable.
    let rc = unsafe { libc::statx(libc::AT_FDCWD, path, 0, STATX_MASK, &mut stx) };
    if rc != 0 {
        let errno = std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO);
        if errno == libc::EACCES || errno == libc::EPERM {
            return Err(VerifyFailure::PermissionDenied);
        }
        return Err(VerifyFailure::PathChanged);
    }
    let info = identity_from_statx(&stx);
    if info.mount != *mount {
        return Err(VerifyFailure::VolumeUnmounted);
    }
    if !info.is_dir || info.object != *object {
        return Err(VerifyFailure::PathChanged);
    }
    Ok(())
}

/// Raw traversal permission check used in the forked child before `execve`.
pub(crate) fn check_traversal_raw(fd: RawFd) -> Result<(), VerifyFailure> {
    let dot = b".\0";
    // SAFETY: fd is valid and dot is a valid NUL-terminated path.
    let rc = unsafe {
        libc::faccessat(
            fd,
            dot.as_ptr().cast::<libc::c_char>(),
            libc::X_OK,
            libc::AT_EACCESS,
        )
    };
    if rc != 0 {
        return Err(VerifyFailure::PermissionDenied);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn temp_dir(label: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "luwe-terminal-dir-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).expect("create temp dir");
        base
    }

    fn is_root() -> bool {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() == 0 }
    }

    #[test]
    fn capture_and_verify_accept_the_selected_directory() {
        let dir = temp_dir("accept");
        let reference = capture_location(&dir, "token-1").expect("capture");
        let locked = open_locked_directory(&reference).expect("open locked");
        let facts = verify_locked_directory(&locked, &reference, true).expect("verify");
        assert_eq!(facts.object, reference.object);
        assert_eq!(facts.mount, reference.mount);
        assert_eq!(facts.path, std::fs::canonicalize(&dir).expect("canonical"));
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn path_replacement_rejects_the_original_reference() {
        let dir = temp_dir("replace");
        let reference = capture_location(&dir, "token-1").expect("capture");
        let locked = open_locked_directory(&reference).expect("open locked");

        let moved = dir.with_extension("moved");
        std::fs::rename(&dir, &moved).expect("move original");
        std::fs::create_dir(&dir).expect("create replacement");

        let error =
            verify_locked_directory(&locked, &reference, true).expect_err("replacement must fail");
        assert_eq!(error, HandoffError::DirectoryChanged);

        std::fs::remove_dir_all(&dir).expect("cleanup replacement");
        std::fs::remove_dir_all(moved).expect("cleanup original");
    }

    #[test]
    fn reopening_a_replaced_path_detects_the_object_change() {
        let dir = temp_dir("reopen");
        let reference = capture_location(&dir, "token-1").expect("capture");

        let moved = dir.with_extension("moved");
        std::fs::rename(&dir, &moved).expect("move original");
        std::fs::create_dir(&dir).expect("create replacement");

        let locked = open_locked_directory(&reference).expect("open replacement");
        let error =
            verify_locked_directory(&locked, &reference, true).expect_err("new object must fail");
        assert_eq!(error, HandoffError::DirectoryChanged);

        std::fs::remove_dir_all(&dir).expect("cleanup replacement");
        std::fs::remove_dir_all(moved).expect("cleanup original");
    }

    #[test]
    fn unmounted_volume_is_rejected_even_when_the_path_exists() {
        let dir = temp_dir("volume");
        let reference = capture_location(&dir, "token-1").expect("capture");
        let locked = open_locked_directory(&reference).expect("open locked");
        let error = verify_locked_directory(&locked, &reference, false)
            .expect_err("unmounted volume must fail");
        assert_eq!(error, HandoffError::VolumeUnmounted);
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn revoked_traversal_permission_is_rejected() {
        if is_root() {
            return;
        }
        let dir = temp_dir("permission");
        let reference = capture_location(&dir, "token-1").expect("capture");
        let locked = open_locked_directory(&reference).expect("open locked");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).expect("revoke");
        let error = verify_locked_directory(&locked, &reference, true)
            .expect_err("revoked permission must fail");
        assert_eq!(error, HandoffError::PermissionDenied);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("restore");
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn traverse_only_directory_is_accepted_without_read_permission() {
        if is_root() {
            return;
        }
        let dir = temp_dir("traverse-only");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o111)).expect("x only");
        let reference = capture_location(&dir, "token-1").expect("capture");
        let locked = open_locked_directory(&reference).expect("open locked");
        verify_locked_directory(&locked, &reference, true).expect("traverse-only is enough");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("restore");
        std::fs::remove_dir_all(dir).expect("cleanup");
    }
}
