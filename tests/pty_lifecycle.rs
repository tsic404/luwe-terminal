mod common;

use std::path::Path;
use std::time::Duration;

use common::{process_alive, wait_until, TempDir};
use luwe_terminal::{
    CloseDecision, LoginId, PasteCancelReason, PasteOutcome, ProcessState, ShellCommand, TabId,
    TerminalEvent, TerminalWindow,
};

const READ_LOOP: &str = "while IFS= read -r line; do printf 'GOT:%s\\n' \"$line\"; done";

fn read_loop_shell() -> ShellCommand {
    ShellCommand::new("/bin/sh", ["-c", READ_LOOP])
}

fn window_with_two_tabs(dir_a: &Path, dir_b: &Path) -> (TerminalWindow, TabId, TabId) {
    let mut window = TerminalWindow::new(
        luwe_terminal::WindowId(1),
        LoginId::new("login-test"),
        read_loop_shell(),
    );
    let tab_a = window.open_shell_tab(Some(dir_a.to_path_buf()));
    let tab_b = window.open_shell_tab(Some(dir_b.to_path_buf()));
    (window, tab_a, tab_b)
}

fn combined_output(window: &TerminalWindow, tab: TabId) -> String {
    let tab = window.tab(tab).expect("tab exists");
    let mut lines = tab.scrollback_lines();
    lines.extend(tab.visible_lines());
    lines.join("\n")
}

#[test]
fn tabs_keep_input_size_and_close_scopes_separate() {
    let root = TempDir::new("scopes");
    let dir_a = root.join("alpha");
    let dir_b = root.join("beta");
    std::fs::create_dir_all(&dir_a).expect("dir a");
    std::fs::create_dir_all(&dir_b).expect("dir b");

    let (mut window, tab_a, tab_b) = window_with_two_tabs(&dir_a, &dir_b);
    window.commit_to_active("to-b\n").expect("write to b");
    window.switch_tab(tab_a).expect("switch to a");
    window.commit_to_active("to-a\n").expect("write to a");

    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&window, tab_b).contains("GOT:to-b")
    }));
    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&window, tab_a).contains("GOT:to-a")
    }));
    assert!(!combined_output(&window, tab_a).contains("GOT:to-b"));
    assert!(!combined_output(&window, tab_b).contains("GOT:to-a"));

    window
        .tab_mut(tab_a)
        .expect("tab a")
        .resize(10, 40)
        .expect("resize a");
    assert_eq!(window.tab(tab_a).expect("tab a").size(), (10, 40));
    assert_eq!(window.tab(tab_b).expect("tab b").size(), (24, 80));

    // Cancelling a multi-line paste must leave the target child untouched.
    let outcome = window.paste("first\nsecond\n");
    let PasteOutcome::NeedsConfirmation(preview) = outcome else {
        panic!("multi-line paste must require preview confirmation");
    };
    assert_eq!(preview.target_tab, tab_a);
    assert_eq!(
        window.cancel_paste(preview.id),
        PasteOutcome::Cancelled {
            tab_id: Some(tab_a),
            reason: PasteCancelReason::UserCancelled,
        }
    );
    std::thread::sleep(Duration::from_millis(150));
    assert!(!combined_output(&window, tab_a).contains("GOT:first"));

    // Closing the busy tab asks first; cancelling keeps it running.
    let decision = window.request_close_tab(tab_a);
    let CloseDecision::NeedsConfirmation {
        tab_id, title, cwd, ..
    } = decision
    else {
        panic!("busy tab must ask for confirmation");
    };
    assert_eq!(tab_id, tab_a);
    assert!(!title.is_empty());
    assert_eq!(cwd.as_deref(), Some(dir_a.as_path()));
    window.cancel_close_tab(tab_a).expect("cancel close");
    window.switch_tab(tab_a).expect("switch back");
    window.commit_to_active("still-here\n").expect("write to a");
    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&window, tab_a).contains("GOT:still-here")
    }));

    // Confirming closes only tab A; tab B keeps serving input.
    let pid_a = window.tab(tab_a).and_then(|tab| tab.pid()).expect("pid a");
    let summary = window.confirm_close_tab(tab_a).expect("confirm close");
    assert!(summary.reaped);
    assert!(wait_until(Duration::from_secs(2), || !process_alive(pid_a)));
    assert_eq!(window.tab_count(), 1);
    window.switch_tab(tab_b).expect("switch to b");
    window
        .commit_to_active("after-close\n")
        .expect("write to b");
    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&window, tab_b).contains("GOT:after-close")
    }));
}

#[test]
fn ime_preedit_stays_within_its_tab() {
    let root = TempDir::new("ime");
    let dir_a = root.join("a");
    let dir_b = root.join("b");
    std::fs::create_dir_all(&dir_a).expect("dir a");
    std::fs::create_dir_all(&dir_b).expect("dir b");

    let mut window = TerminalWindow::new(
        luwe_terminal::WindowId(1),
        LoginId::new("login-ime"),
        read_loop_shell(),
    );
    let tab_a = window.open_shell_tab(Some(dir_a));
    let tab_b = window.open_shell_tab(Some(dir_b));

    window.switch_tab(tab_a).expect("switch to a");
    window.set_active_preedit("候").expect("preedit in a");
    assert_eq!(window.tab(tab_a).expect("a").preedit(), "候");

    window.switch_tab(tab_b).expect("switch to b");
    assert!(window.tab(tab_a).expect("a").preedit().is_empty());
    window.commit_to_active("合成\n").expect("commit in b");

    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&window, tab_b).contains("GOT:合成")
    }));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!combined_output(&window, tab_a).contains("合成"));
    assert!(!combined_output(&window, tab_a).contains("候"));
    assert!(!combined_output(&window, tab_b).contains("候"));
}

#[test]
fn heavy_output_in_one_tab_does_not_block_another_tab() {
    let root = TempDir::new("heavy-output");
    let dir_a = root.join("a");
    let dir_b = root.join("b");
    std::fs::create_dir_all(&dir_a).expect("dir a");
    std::fs::create_dir_all(&dir_b).expect("dir b");

    let mut window = TerminalWindow::new(
        luwe_terminal::WindowId(1),
        LoginId::new("login-heavy"),
        ShellCommand::new("/bin/sh", Vec::<String>::new()),
    );
    let tab_a = window.open_shell_tab(Some(dir_a));
    let tab_b = window.open_shell_tab(Some(dir_b));

    window.switch_tab(tab_a).expect("switch to a");
    window
        .commit_to_active(
            "i=0; while [ $i -lt 6000 ]; do printf 'line-%d\\r\\n' \"$i\"; i=$((i+1)); done\n",
        )
        .expect("start noisy output on a");
    assert!(wait_until(Duration::from_secs(10), || {
        combined_output(&window, tab_a).contains("line-5999")
    }));
    assert!(window.tab(tab_a).expect("a").scrollback_len() <= 1000);

    window.switch_tab(tab_b).expect("switch to b");
    window
        .commit_to_active("printf 'QUIET%s\\n' '-OK'\n")
        .expect("write to b");
    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&window, tab_b).contains("QUIET-OK")
    }));
    assert!(!combined_output(&window, tab_a).contains("QUIET-OK"));
}

#[test]
fn a_failed_launcher_tab_explains_itself_without_affecting_others() {
    let root = TempDir::new("failed-start");
    let good = root.join("good");
    std::fs::create_dir_all(&good).expect("good dir");
    let missing = root.join("missing");

    let mut window = TerminalWindow::new(
        luwe_terminal::WindowId(1),
        LoginId::new("login-failed"),
        read_loop_shell(),
    );
    let good_tab = window.open_shell_tab(Some(good));
    let failed_tab = window.open_shell_tab(Some(missing));

    let state = window
        .tab_mut(failed_tab)
        .expect("failed tab")
        .process_state();
    assert!(matches!(state, ProcessState::FailedToStart { .. }));
    assert!(window.tab(failed_tab).expect("failed tab").pid().is_none());
    assert!(!window.tab_mut(failed_tab).expect("failed tab").is_running());
    let failed_text = combined_output(&window, failed_tab);
    assert!(
        failed_text.contains("terminal start failed"),
        "failed tab must explain itself: {failed_text:?}"
    );
    assert!(matches!(
        window.request_close_tab(failed_tab),
        CloseDecision::Closed { .. }
    ));

    window.switch_tab(good_tab).expect("switch to good");
    window
        .commit_to_active("still-works\n")
        .expect("write good");
    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&window, good_tab).contains("GOT:still-works")
    }));
}

#[test]
fn sensitive_paste_never_redirects_after_cancel_switch_or_exit() {
    let root = TempDir::new("paste");
    let dir_a = root.join("a");
    let dir_b = root.join("b");
    std::fs::create_dir_all(&dir_a).expect("dir a");
    std::fs::create_dir_all(&dir_b).expect("dir b");

    let (mut window, tab_a, tab_b) = window_with_two_tabs(&dir_a, &dir_b);

    // Direct single-line paste reaches the active tab immediately.
    let outcome = window.paste("direct");
    assert_eq!(outcome, PasteOutcome::Pasted { tab_id: tab_b });
    window.commit_to_active("\n").expect("newline");
    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&window, tab_b).contains("GOT:direct")
    }));
    assert!(!combined_output(&window, tab_a).contains("GOT:direct"));

    // Confirm only after switching: the preview belonged to A and must cancel.
    let outcome = window.paste("pending\nline\n");
    let PasteOutcome::NeedsConfirmation(switched_preview) = outcome else {
        panic!("expected preview");
    };
    assert_eq!(switched_preview.target_tab, tab_b);
    window.switch_tab(tab_a).expect("switch to a");
    let outcome = window.confirm_paste(switched_preview.id);
    match outcome {
        PasteOutcome::Cancelled { tab_id, reason } => {
            assert!(matches!(
                reason,
                PasteCancelReason::PreviewGone | PasteCancelReason::TargetChanged
            ));
            assert!(tab_id.is_none() || tab_id == Some(tab_b));
        }
        other => panic!("unexpected confirm outcome: {other:?}"),
    }
    assert!(!combined_output(&window, tab_a).contains("GOT:pending"));
    assert!(!combined_output(&window, tab_b).contains("GOT:pending"));

    // A preview whose target exits is cancelled without writing.
    let mut exiting = TerminalWindow::new(
        luwe_terminal::WindowId(3),
        LoginId::new("login-exit"),
        ShellCommand::new("/bin/sh", ["-c", "sleep 0.4"]),
    );
    let temp_tab = exiting.open_shell_tab(Some(dir_a.clone()));
    let outcome = exiting.paste("late\npaste\n");
    let PasteOutcome::NeedsConfirmation(exit_preview) = outcome else {
        panic!("expected preview");
    };
    assert!(wait_until(Duration::from_secs(5), || {
        !exiting.tab_mut(temp_tab).expect("tab").is_running()
    }));
    let outcome = exiting.confirm_paste(exit_preview.id);
    assert!(matches!(
        outcome,
        PasteOutcome::Cancelled {
            tab_id: Some(id),
            reason: PasteCancelReason::TargetNotRunning,
        } if id == temp_tab
    ));

    // Confirmed paste still lands only in the previewed, currently active tab.
    window.switch_tab(tab_b).expect("switch to b");
    let outcome = window.paste("confirmed\npaste\n");
    let PasteOutcome::NeedsConfirmation(preview) = outcome else {
        panic!("expected preview");
    };
    assert_eq!(preview.target_tab, tab_b);
    assert_eq!(
        window.confirm_paste(preview.id),
        PasteOutcome::Pasted { tab_id: tab_b }
    );
    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&window, tab_b).contains("GOT:confirmed")
    }));
    assert!(!combined_output(&window, tab_a).contains("GOT:confirmed"));
}

#[test]
fn closing_the_last_tab_does_not_log_out_the_login() {
    let root = TempDir::new("last-tab");
    let dir = root.path().to_path_buf();
    let login = LoginId::new("login-last");
    let mut service =
        luwe_terminal::TerminalService::new(Box::new(luwe_terminal::PathLocationAdapter));
    let window_id = service.open_window(login.clone());
    let tab = service
        .open_shell(window_id, Some(dir))
        .expect("open shell");
    let _ = tab;

    let window = service.window_mut(window_id).expect("window");
    let decision = window.request_close_tab(TabId(1));
    assert!(matches!(decision, CloseDecision::NeedsConfirmation { .. }));
    window.confirm_close_tab(TabId(1)).expect("confirm close");
    assert!(window.is_empty());
    assert_eq!(window.login(), &login);

    // The login still owns its terminal service entry; closing the tab only
    // emptied the window.
    let window = service
        .window_for_login(&login)
        .expect("login still present");
    assert_eq!(window.id(), window_id);
    assert!(window.is_empty());
}

#[test]
fn a_child_exit_is_reported_on_its_own_tab() {
    let root = TempDir::new("exit");
    let dir = root.path().to_path_buf();
    let mut window = TerminalWindow::new(
        luwe_terminal::WindowId(1),
        LoginId::new("login-exit-report"),
        read_loop_shell(),
    );
    let steady = window.open_shell_tab(Some(dir.clone()));
    let short = {
        let mut window_short = TerminalWindow::new(
            luwe_terminal::WindowId(2),
            LoginId::new("login-short"),
            ShellCommand::new("/bin/sh", ["-c", "exit 7"]),
        );
        window_short.open_shell_tab(Some(dir))
    };
    let _ = (steady, short);

    let mut short_window = TerminalWindow::new(
        luwe_terminal::WindowId(3),
        LoginId::new("login-short-2"),
        ShellCommand::new("/bin/sh", ["-c", "exit 7"]),
    );
    let short_tab = short_window.open_shell_tab(None);
    assert!(wait_until(Duration::from_secs(5), || {
        matches!(
            short_window
                .tab_mut(short_tab)
                .expect("tab")
                .process_state(),
            luwe_terminal::ProcessState::Exited(luwe_terminal::ExitStatus::Exited(7))
        )
    }));
    assert!(window.tab(steady).expect("steady").pid().is_some());

    // An exited tab can be closed without a busy confirmation.
    let decision = short_window.request_close_tab(short_tab);
    assert!(matches!(
        decision,
        CloseDecision::Closed {
            remaining_tabs: 0,
            ..
        }
    ));
}

#[test]
fn terminal_output_cannot_read_the_clipboard_or_open_links() {
    let script = "printf '\\033]52;c;?\\007'; \
                  printf '\\033]8;;https://example.invalid\\033\\\\link\\033]8;;\\033\\\\'; \
                  sleep 0.3; printf DONE";
    let mut window = TerminalWindow::new(
        luwe_terminal::WindowId(1),
        LoginId::new("login-control"),
        ShellCommand::new("/bin/sh", ["-c", script]),
    );
    let tab = window.open_shell_tab(None);
    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&window, tab).contains("DONE")
    }));

    let events = window.tab(tab).expect("tab").take_events();
    assert!(events
        .iter()
        .any(|event| matches!(event, TerminalEvent::ClipboardRequestBlocked)));
    assert!(events.iter().any(|event| matches!(
        event,
        TerminalEvent::Hyperlink { uri } if uri == "https://example.invalid"
    )));

    let text = combined_output(&window, tab);
    assert!(text.contains("link"));
    assert!(
        !text.contains("52;c"),
        "a clipboard query must not produce a response: {text}"
    );
}
