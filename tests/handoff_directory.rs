mod common;

use std::collections::HashMap;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{is_root, wait_until, TempDir};
use luwe_terminal::directory::{
    capture_location, open_locked_directory, LocationReference, LockedDirectory, VolumeId,
};
use luwe_terminal::{
    local_handoff_request, CallerId, HandoffError, HandoffRequest, LocationAdapter, LocationType,
    LoginId, OriginContext, PathLocationAdapter, ProcessState, RequestId, ShellCommand,
    TerminalService,
};

const MARKER_SCRIPT: &str = "printf 'MARKER:'; cat marker 2>/dev/null; printf '\\nPWD:%s\\nUID:%s\\n' \"$(pwd -P)\" \"$(id -u)\"; sleep 30";

struct FixtureAdapter {
    locked: Mutex<HashMap<String, LockedDirectory>>,
    volume_ok: Mutex<HashMap<VolumeId, bool>>,
}

impl FixtureAdapter {
    fn new() -> Self {
        Self {
            locked: Mutex::new(HashMap::new()),
            volume_ok: Mutex::new(HashMap::new()),
        }
    }

    fn pin(&self, reference: &LocationReference) -> Result<(), HandoffError> {
        let locked = open_locked_directory(reference)?;
        self.locked
            .lock()
            .expect("lock fixture")
            .insert(reference.source_token.clone(), locked);
        Ok(())
    }

    fn pin_other(
        &self,
        reference: &LocationReference,
        other: &LocationReference,
    ) -> Result<(), HandoffError> {
        let locked = open_locked_directory(other)?;
        self.locked
            .lock()
            .expect("lock fixture")
            .insert(reference.source_token.clone(), locked);
        Ok(())
    }

    fn set_volume(&self, volume: VolumeId, ok: bool) {
        self.volume_ok
            .lock()
            .expect("lock fixture")
            .insert(volume, ok);
    }
}

impl LocationAdapter for FixtureAdapter {
    fn open_locked(&self, location: &LocationReference) -> Result<LockedDirectory, HandoffError> {
        let guard = self.locked.lock().expect("lock fixture");
        let Some(pinned) = guard.get(&location.source_token) else {
            return Err(HandoffError::LocationUnverified);
        };
        // SAFETY: pinned.fd is a valid descriptor held by this adapter.
        let dup = unsafe { libc::fcntl(pinned.fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if dup < 0 {
            return Err(HandoffError::LocationUnverified);
        }
        // SAFETY: dup is a newly duplicated descriptor.
        let fd = unsafe { OwnedFd::from_raw_fd(dup) };
        Ok(LockedDirectory {
            fd,
            path: pinned.path.clone(),
            object: pinned.object,
            mount: pinned.mount,
            volume: pinned.volume,
        })
    }

    fn volume_is_current(&self, location: &LocationReference) -> bool {
        self.volume_ok
            .lock()
            .expect("lock fixture")
            .get(&location.volume)
            .copied()
            .unwrap_or(true)
    }
}

fn fixture_handoff(
    login: &LoginId,
    request_id: &str,
    path: &std::path::Path,
    display_value: Option<String>,
) -> HandoffRequest {
    local_handoff_request(
        login.clone(),
        CallerId::new("files"),
        RequestId::new(request_id),
        path,
        display_value,
    )
    .expect("capture local directory")
}

fn fixture_service(shell: ShellCommand) -> (TerminalService, Arc<FixtureAdapter>) {
    let adapter = Arc::new(FixtureAdapter::new());
    let proxy = Arc::clone(&adapter);
    struct ArcAdapter(Arc<FixtureAdapter>);
    impl LocationAdapter for ArcAdapter {
        fn open_locked(
            &self,
            location: &LocationReference,
        ) -> Result<LockedDirectory, HandoffError> {
            self.0.open_locked(location)
        }
        fn volume_is_current(&self, location: &LocationReference) -> bool {
            self.0.volume_is_current(location)
        }
    }
    let mut service = TerminalService::new(Box::new(ArcAdapter(proxy)));
    service.set_shell(shell);
    (service, adapter)
}

fn marker_script_shell() -> ShellCommand {
    ShellCommand::new("/bin/sh", ["-c", MARKER_SCRIPT])
}

fn closure_output(
    service: &TerminalService,
    window_id: luwe_terminal::WindowId,
    tab_id: luwe_terminal::TabId,
) -> String {
    closure_lines(service, window_id, tab_id).join("\n")
}

fn closure_lines(
    service: &TerminalService,
    window_id: luwe_terminal::WindowId,
    tab_id: luwe_terminal::TabId,
) -> Vec<String> {
    let window = service.window(window_id).expect("window");
    let tab = window.tab(tab_id).expect("tab");
    let mut lines = tab.scrollback_lines();
    lines.extend(tab.visible_lines());
    lines
}

#[test]
fn handoff_starts_the_child_in_the_verified_directory() {
    let root = TempDir::new("handoff-positive");
    let selected = root.join("芦苇 资料");
    let other = root.join("other");
    std::fs::create_dir_all(&selected).expect("selected");
    std::fs::create_dir_all(&other).expect("other");
    std::fs::write(selected.join("marker"), "marker-selected").expect("marker");
    std::fs::write(other.join("marker"), "marker-other").expect("marker other");

    let (mut service, adapter) = fixture_service(marker_script_shell());
    let login = LoginId::new("login-a");
    let window_id = service.open_window(login.clone());
    adapter.set_volume(
        capture_location(&selected, "x").expect("capture").volume,
        true,
    );
    // Launcher tab in another directory stays where it was.
    let existing_tab = service
        .open_shell(window_id, Some(other.clone()))
        .expect("existing tab");

    let request = fixture_handoff(&login, "req-1", &selected, None);
    adapter.pin(&request.location).expect("pin");
    let receipt = service.dispatch_handoff(request).expect("handoff succeeds");
    assert!(receipt.child_pid > 0);
    assert_eq!(
        receipt.directory.path,
        std::fs::canonicalize(&selected).expect("canonical")
    );
    assert_eq!(service.window(window_id).expect("window").tab_count(), 2);

    let handoff_tab = receipt.tab_id;
    assert!(wait_until(Duration::from_secs(5), || {
        closure_output(&service, window_id, handoff_tab).contains("MARKER:marker-selected")
    }));
    let selected_path: String = std::fs::canonicalize(&selected)
        .expect("canonical selected")
        .to_string_lossy()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    let expected_pwd = format!("PWD:{selected_path}");
    assert!(wait_until(Duration::from_secs(5), || {
        let joined = closure_lines(&service, window_id, handoff_tab).concat();
        let compact: String = joined.chars().filter(|ch| !ch.is_whitespace()).collect();
        compact.contains(&expected_pwd)
    }));
    let expected_uid = unsafe { libc::geteuid() };
    assert!(
        closure_output(&service, window_id, handoff_tab).contains(&format!("UID:{expected_uid}")),
        "the child must keep the original OS uid"
    );
    let existing_output = closure_output(&service, window_id, existing_tab);
    assert!(wait_until(Duration::from_secs(5), || {
        existing_output.contains("MARKER:marker-other")
    }));
    let existing_cwd = service
        .window_mut(window_id)
        .expect("window")
        .tab_mut(existing_tab)
        .expect("existing")
        .current_directory()
        .expect("cwd");
    assert_eq!(
        existing_cwd,
        std::fs::canonicalize(&other).expect("canonical other")
    );
}

#[test]
fn display_value_is_feedback_only_and_never_drives_execution() {
    let root = TempDir::new("handoff-display");
    let selected = root.join("real");
    std::fs::create_dir_all(&selected).expect("selected");
    std::fs::write(selected.join("marker"), "real-marker").expect("marker");

    let (mut service, adapter) = fixture_service(marker_script_shell());
    let login = LoginId::new("login-display");
    let window_id = service.open_window(login.clone());
    let request = fixture_handoff(
        &login,
        "req-display",
        &selected,
        Some("/definitely/not/the/target".to_string()),
    );
    adapter.pin(&request.location).expect("pin");
    let receipt = service.dispatch_handoff(request).expect("handoff");
    assert!(wait_until(Duration::from_secs(5), || {
        closure_output(&service, window_id, receipt.tab_id).contains("MARKER:real-marker")
    }));
    let shown_cwd = service
        .window_mut(window_id)
        .expect("window")
        .tab_mut(receipt.tab_id)
        .expect("tab")
        .current_directory()
        .expect("cwd");
    assert_eq!(
        shown_cwd,
        std::fs::canonicalize(&selected).expect("canonical")
    );
}

#[test]
fn replaced_path_starts_no_child_and_recovers_only_with_a_new_request() {
    let root = TempDir::new("handoff-replace");
    let selected = root.join("target");
    let moved = root.join("target-moved");
    std::fs::create_dir_all(&selected).expect("selected");
    std::fs::write(selected.join("marker"), "original-object").expect("marker");

    let (mut service, adapter) = fixture_service(marker_script_shell());
    let login = LoginId::new("login-replace");
    let window_id = service.open_window(login.clone());
    let request = fixture_handoff(&login, "req-replace", &selected, None);
    adapter.pin(&request.location).expect("pin");

    std::fs::rename(&selected, &moved).expect("move original");
    std::fs::create_dir(&selected).expect("replacement");
    std::fs::write(selected.join("marker"), "replacement-object").expect("marker");

    let failure = service
        .dispatch_handoff(request)
        .expect_err("replacement must fail");
    assert_eq!(failure.reason, HandoffError::DirectoryChanged);
    assert_eq!(service.window(window_id).expect("window").tab_count(), 0);

    // Restore the original object and explicitly select it again with a new request.
    std::fs::remove_dir_all(&selected).expect("remove replacement");
    std::fs::rename(&moved, &selected).expect("restore original");
    let request = fixture_handoff(&login, "req-replace-2", &selected, None);
    adapter.pin(&request.location).expect("pin again");
    let receipt = service.dispatch_handoff(request).expect("restored handoff");
    assert!(wait_until(Duration::from_secs(5), || {
        closure_output(&service, window_id, receipt.tab_id).contains("MARKER:original-object")
    }));
}

#[test]
fn unmounted_volume_starts_no_child_and_recovers_when_mounted_again() {
    let root = TempDir::new("handoff-volume");
    let selected = root.join("volume-dir");
    let other = root.join("other");
    std::fs::create_dir_all(&selected).expect("selected");
    std::fs::create_dir_all(&other).expect("other");
    std::fs::write(selected.join("marker"), "volume-marker").expect("marker");
    std::fs::write(other.join("marker"), "other-marker").expect("marker other");

    let (mut service, adapter) = fixture_service(marker_script_shell());
    let login = LoginId::new("login-volume");
    let window_id = service.open_window(login.clone());
    let existing = service
        .open_shell(window_id, Some(other.clone()))
        .expect("existing");
    let request = fixture_handoff(&login, "req-volume", &selected, None);
    let volume = request.location.volume;
    adapter.pin(&request.location).expect("pin");
    adapter.set_volume(volume, false);

    let failure = service
        .dispatch_handoff(request)
        .expect_err("unmounted volume must fail");
    assert_eq!(failure.reason, HandoffError::VolumeUnmounted);
    assert_eq!(service.window(window_id).expect("window").tab_count(), 1);
    let existing_cwd = service
        .window_mut(window_id)
        .expect("window")
        .tab_mut(existing)
        .expect("existing")
        .current_directory()
        .expect("cwd");
    assert_eq!(
        existing_cwd,
        std::fs::canonicalize(&other).expect("canonical")
    );

    adapter.set_volume(volume, true);
    let request = fixture_handoff(&login, "req-volume-2", &selected, None);
    adapter.pin(&request.location).expect("pin again");
    let receipt = service
        .dispatch_handoff(request)
        .expect("handoff after remount");
    assert!(wait_until(Duration::from_secs(5), || {
        closure_output(&service, window_id, receipt.tab_id).contains("MARKER:volume-marker")
    }));
}

#[test]
fn revoked_traversal_permission_starts_no_child() {
    if is_root() {
        return;
    }
    use std::os::unix::fs::PermissionsExt;

    let root = TempDir::new("handoff-permission");
    let selected = root.join("locked");
    std::fs::create_dir_all(&selected).expect("selected");
    std::fs::write(selected.join("marker"), "permission-marker").expect("marker");

    let (mut service, adapter) = fixture_service(marker_script_shell());
    let login = LoginId::new("login-permission");
    let window_id = service.open_window(login.clone());
    let request = fixture_handoff(&login, "req-permission", &selected, None);
    adapter.pin(&request.location).expect("pin");

    std::fs::set_permissions(&selected, std::fs::Permissions::from_mode(0o000)).expect("revoke");
    let failure = service
        .dispatch_handoff(request)
        .expect_err("revoked traversal must fail");
    assert_eq!(failure.reason, HandoffError::PermissionDenied);
    assert_eq!(service.window(window_id).expect("window").tab_count(), 0);

    std::fs::set_permissions(&selected, std::fs::Permissions::from_mode(0o755)).expect("restore");
    let request = fixture_handoff(&login, "req-permission-2", &selected, None);
    adapter.pin(&request.location).expect("pin again");
    let receipt = service
        .dispatch_handoff(request)
        .expect("handoff after restore");
    assert!(wait_until(Duration::from_secs(5), || {
        closure_output(&service, window_id, receipt.tab_id).contains("MARKER:permission-marker")
    }));
}

#[test]
fn non_local_location_types_are_rejected_without_home_fallback() {
    let root = TempDir::new("handoff-type");
    let selected = root.join("dir");
    std::fs::create_dir_all(&selected).expect("selected");

    let (mut service, adapter) = fixture_service(marker_script_shell());
    let login = LoginId::new("login-type");
    let window_id = service.open_window(login.clone());

    for (index, location_type) in [
        LocationType::RemoteUri,
        LocationType::DocumentGrant,
        LocationType::Unknown,
    ]
    .into_iter()
    .enumerate()
    {
        let mut request = fixture_handoff(&login, &format!("req-type-{index}"), &selected, None);
        request.location_type = location_type;
        adapter.pin(&request.location).expect("pin");
        let failure = service
            .dispatch_handoff(request)
            .expect_err("non-local location must fail");
        assert_eq!(failure.reason, HandoffError::UnsupportedLocationType);
    }
    assert_eq!(service.window(window_id).expect("window").tab_count(), 0);
    // A rejected handoff leaves no fallback tab anywhere, including the home directory.
    assert!(service.window(window_id).expect("window").is_empty());
}

#[test]
fn handoff_stays_inside_the_originating_login() {
    let root = TempDir::new("handoff-login");
    let selected = root.join("dir");
    std::fs::create_dir_all(&selected).expect("selected");
    std::fs::write(selected.join("marker"), "login-marker").expect("marker");

    let (mut service, adapter) = fixture_service(marker_script_shell());
    let login_a = LoginId::new("login-a");
    let login_b = LoginId::new("login-b");
    let window_a = service.open_window(login_a.clone());
    let window_b = service.open_window(login_b.clone());
    service
        .open_shell(window_b, Some(selected.clone()))
        .expect("b shell");

    let request = fixture_handoff(&login_a, "req-login-a", &selected, None);
    adapter.pin(&request.location).expect("pin");
    let receipt = service.dispatch_handoff(request).expect("handoff a");
    assert_eq!(service.window(window_a).expect("a").tab_count(), 1);
    assert_eq!(service.window(window_b).expect("b").tab_count(), 1);
    assert_eq!(receipt.login, login_a);

    // A request for a login with no terminal window is refused, not routed to B.
    let login_c = LoginId::new("login-c");
    let mut request_c = fixture_handoff(&login_c, "req-login-c", &selected, None);
    request_c.origin = OriginContext {
        login: login_c.clone(),
        caller: CallerId::new("files"),
    };
    adapter.pin(&request_c.location).expect("pin c");
    let failure = service
        .dispatch_handoff(request_c)
        .expect_err("no window for login c");
    assert_eq!(failure.reason, HandoffError::CannotOpenInSession);
    assert_eq!(service.window(window_b).expect("b").tab_count(), 1);
}

#[test]
fn duplicate_request_replays_its_receipt_and_conflicting_parameters_are_refused() {
    let root = TempDir::new("handoff-dedupe");
    let first = root.join("first");
    let second = root.join("second");
    std::fs::create_dir_all(&first).expect("first");
    std::fs::create_dir_all(&second).expect("second");
    std::fs::write(first.join("marker"), "first-marker").expect("marker");
    std::fs::write(second.join("marker"), "second-marker").expect("marker");

    let (mut service, adapter) = fixture_service(marker_script_shell());
    let login = LoginId::new("login-dedupe");
    let window_id = service.open_window(login.clone());

    let request = fixture_handoff(&login, "req-dedupe", &first, None);
    adapter.pin(&request.location).expect("pin");
    let receipt = service.dispatch_handoff(request).expect("first dispatch");

    let request = fixture_handoff(&login, "req-dedupe", &first, None);
    adapter.pin(&request.location).expect("pin");
    let replay = service.dispatch_handoff(request).expect("replay");
    assert_eq!(replay, receipt);
    assert_eq!(service.window(window_id).expect("window").tab_count(), 1);

    let request = fixture_handoff(&login, "req-dedupe", &second, None);
    adapter.pin(&request.location).expect("pin");
    let failure = service
        .dispatch_handoff(request)
        .expect_err("different parameters conflict");
    assert_eq!(failure.reason, HandoffError::RequestConflict);
    assert_eq!(service.window(window_id).expect("window").tab_count(), 1);
}

#[test]
fn child_exit_after_start_is_reported_by_the_original_tab() {
    let root = TempDir::new("handoff-exit");
    let selected = root.join("dir");
    let other = root.join("other");
    std::fs::create_dir_all(&selected).expect("selected");
    std::fs::create_dir_all(&other).expect("other");
    std::fs::write(selected.join("marker"), "exit-marker").expect("marker");

    let mut service = TerminalService::new(Box::new(PathLocationAdapter));
    service.set_shell(ShellCommand::new(
        "/bin/sh",
        [
            "-c",
            "if [ -f marker ]; then cat marker; sleep 0.2; exit 9; else sleep 30; fi",
        ],
    ));
    let login = LoginId::new("login-exit");
    let window_id = service.open_window(login.clone());
    let other_tab = service
        .open_shell(window_id, Some(other.clone()))
        .expect("other");

    let request = local_handoff_request(
        login.clone(),
        CallerId::new("files"),
        RequestId::new("req-exit"),
        &selected,
        None,
    )
    .expect("request");
    let receipt = service.dispatch_handoff(request).expect("handoff");
    assert!(wait_until(Duration::from_secs(5), || {
        matches!(
            service
                .window_mut(window_id)
                .expect("window")
                .tab_mut(receipt.tab_id)
                .expect("tab")
                .process_state(),
            ProcessState::Exited(luwe_terminal::ExitStatus::Exited(9))
        )
    }));
    let other_state = service
        .window_mut(window_id)
        .expect("window")
        .tab_mut(other_tab)
        .expect("other")
        .process_state();
    assert!(matches!(other_state, ProcessState::Running { .. }));
}

#[test]
fn a_pinned_handle_for_another_object_is_rejected() {
    let root = TempDir::new("handoff-wrong-object");
    let selected = root.join("selected");
    let other = root.join("other");
    std::fs::create_dir_all(&selected).expect("selected");
    std::fs::create_dir_all(&other).expect("other");

    let (mut service, adapter) = fixture_service(marker_script_shell());
    let login = LoginId::new("login-wrong-object");
    let window_id = service.open_window(login.clone());
    let request = fixture_handoff(&login, "req-wrong-object", &selected, None);
    let other_location = capture_location(&other, "other").expect("capture other");
    adapter
        .pin_other(&request.location, &other_location)
        .expect("pin wrong object");

    let failure = service
        .dispatch_handoff(request)
        .expect_err("a handle for another object must not start a child");
    assert_eq!(failure.reason, HandoffError::DirectoryChanged);
    assert_eq!(service.window(window_id).expect("window").tab_count(), 0);
}
