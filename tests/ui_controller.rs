mod common;

use std::time::Duration;

use common::{process_alive, wait_until, TempDir};
use luwe_terminal::ids::{LoginId, TabId, WindowId};
use luwe_terminal::tab::ProcessState;
use luwe_terminal::ui::controller::{Dialog, Notice, UiController, UiEffect};
use luwe_terminal::window::{PasteOutcome, TerminalWindow};
use luwe_terminal::ShellCommand;

const READ_LOOP: &str = "while IFS= read -r line; do printf 'GOT:%s\\n' \"$line\"; done";

fn read_loop_shell() -> ShellCommand {
    ShellCommand::new("/bin/sh", ["-c", READ_LOOP])
}

fn two_tab_controller(root: &TempDir) -> (UiController, TabId, TabId) {
    let dir_a = root.join("alpha");
    let dir_b = root.join("beta");
    std::fs::create_dir_all(&dir_a).expect("dir a");
    std::fs::create_dir_all(&dir_b).expect("dir b");
    let mut window = TerminalWindow::new(WindowId(1), LoginId::new("ui-test"), read_loop_shell());
    let tab_a = window.open_shell_tab(Some(dir_a));
    let tab_b = window.open_shell_tab(Some(dir_b));
    window
        .tab_mut(tab_a)
        .expect("tab a")
        .set_default_title("alpha");
    window
        .tab_mut(tab_b)
        .expect("tab b")
        .set_default_title("beta");
    (UiController::new(window), tab_a, tab_b)
}

fn combined_output(controller: &UiController, tab: TabId) -> String {
    let Some(tab) = controller.window().tab(tab) else {
        return String::new();
    };
    let mut lines = tab.scrollback_lines();
    lines.extend(tab.visible_lines());
    lines.join("\n")
}

fn write_line(controller: &mut UiController, tab: TabId, line: &str) {
    controller
        .window_mut()
        .tab_mut(tab)
        .expect("tab")
        .write_input(format!("{line}\n").as_bytes())
        .expect("write line to child");
}

fn await_receipt(controller: &UiController, tab: TabId, line: &str) {
    let expected = format!("GOT:{line}");
    assert!(
        wait_until(Duration::from_secs(5), || {
            combined_output(controller, tab).contains(&expected)
        }),
        "tab {tab:?} never printed {expected:?}; output was:\n{}",
        combined_output(controller, tab)
    );
}

/// Sends a raw line to both children and waits for both receipts. Because a
/// PTY processes writes in order, seeing the receipt proves every earlier
/// write to that tab was already consumed and rendered.
fn sync_both_tabs(controller: &mut UiController, tab_a: TabId, tab_b: TabId, marker: &str) {
    let marker_a = format!("{marker}-A");
    let marker_b = format!("{marker}-B");
    write_line(controller, tab_a, &marker_a);
    write_line(controller, tab_b, &marker_b);
    await_receipt(controller, tab_a, &marker_a);
    await_receipt(controller, tab_b, &marker_b);
}

fn assert_no_preedit(controller: &UiController, tab_a: TabId, tab_b: TabId) {
    assert!(controller.active_preedit().is_empty());
    assert!(controller
        .window()
        .tab(tab_a)
        .expect("a")
        .preedit()
        .is_empty());
    assert!(controller
        .window()
        .tab(tab_b)
        .expect("b")
        .preedit()
        .is_empty());
}

#[test]
fn paste_preview_names_the_target_and_cancel_never_reaches_a_child() {
    let root = TempDir::new("ui-paste");
    let (mut controller, tab_a, tab_b) = two_tab_controller(&root);
    let _ = controller.take_effects();

    let outcome = controller.paste_text("first line\nsecond line\n");
    assert!(matches!(outcome, PasteOutcome::NeedsConfirmation(_)));
    let Some(Dialog::Paste(dialog)) = controller.dialog().cloned() else {
        panic!("multi-line paste must open a preview dialog");
    };
    assert_eq!(dialog.preview.target_tab, tab_b);
    assert_eq!(dialog.preview.target_title, "beta");
    assert!(dialog
        .preview
        .target_cwd
        .as_deref()
        .is_some_and(|path| path.ends_with("beta")));
    assert_eq!(dialog.preview_display, "first line\nsecond line\n");
    assert!(!dialog.escaped_controls);
    assert!(controller.take_effects().contains(&UiEffect::DialogChanged));

    controller.cancel_dialog();
    assert!(controller.dialog().is_none());
    std::thread::sleep(Duration::from_millis(150));
    assert!(!combined_output(&controller, tab_a).contains("first line"));
    assert!(!combined_output(&controller, tab_b).contains("first line"));

    let _ = controller.paste_text("pending line\n");
    assert!(controller.dialog().is_some());
    controller.switch_tab(tab_a).expect("switch to alpha");
    assert!(controller.dialog().is_none());
    let effects = controller.take_effects();
    assert!(effects.contains(&UiEffect::DialogChanged));
    assert!(effects.contains(&UiEffect::FocusTerminal));
    assert!(
        matches!(controller.notice(), Some(Notice::Status(message)) if message.contains("取消")),
        "switching away must cancel the pending preview"
    );
    std::thread::sleep(Duration::from_millis(150));
    assert!(!combined_output(&controller, tab_a).contains("pending line"));
    assert!(!combined_output(&controller, tab_b).contains("pending line"));

    let outcome = controller.paste_text("confirmed line\nsecond\n");
    assert!(matches!(outcome, PasteOutcome::NeedsConfirmation(_)));
    controller.confirm_dialog();
    assert!(controller.dialog().is_none());
    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&controller, tab_a).contains("GOT:confirmed line")
    }));
    assert!(!combined_output(&controller, tab_b).contains("GOT:confirmed line"));
}

#[test]
fn paste_preview_cancels_when_the_target_exits() {
    let root = TempDir::new("ui-paste-exit");
    let dir = root.path().to_path_buf();
    let mut window = TerminalWindow::new(
        WindowId(2),
        LoginId::new("ui-paste-exit"),
        ShellCommand::new("/bin/sh", ["-c", "sleep 0.4"]),
    );
    let tab = window.open_shell_tab(Some(dir));
    let mut controller = UiController::new(window);
    let outcome = controller.paste_text("late\npaste\n");
    assert!(matches!(outcome, PasteOutcome::NeedsConfirmation(_)));
    assert!(controller.dialog().is_some());
    assert!(wait_until(Duration::from_secs(5), || {
        !controller
            .window_mut()
            .tab_mut(tab)
            .expect("tab")
            .is_running()
    }));
    controller.poll();
    assert!(controller.dialog().is_none());
    assert!(
        matches!(controller.notice(), Some(Notice::Status(message)) if message.contains("退出")),
        "a preview whose target exited must be cancelled, got {:?}",
        controller.notice()
    );
    assert!(!combined_output(&controller, tab).contains("late"));
}

#[test]
fn busy_close_dialog_shows_target_directory_and_process_and_cancel_keeps_running() {
    let root = TempDir::new("ui-close");
    let (mut controller, tab_a, tab_b) = two_tab_controller(&root);
    let _ = controller.take_effects();

    controller.request_close_active();
    let Some(Dialog::Close(dialog)) = controller.dialog().cloned() else {
        panic!("busy tab must open a close confirmation");
    };
    assert_eq!(dialog.tab_id, tab_b);
    assert_eq!(dialog.title, "beta");
    assert!(dialog
        .cwd
        .as_deref()
        .is_some_and(|path| path.ends_with("beta")));
    let pid_b = match dialog.process.state {
        ProcessState::Running { pid } => pid,
        other => panic!("expected a running child, got {other:?}"),
    };
    assert!(
        dialog.process.foreground_pgrp.is_some(),
        "the dialog must expose the process that the close affects"
    );

    controller.cancel_dialog();
    assert!(controller.dialog().is_none());
    assert!(process_alive(pid_b));
    controller.commit_text("still-running\n");
    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&controller, tab_b).contains("GOT:still-running")
    }));

    controller.request_close_active();
    assert!(matches!(controller.dialog(), Some(Dialog::Close(_))));
    controller.confirm_dialog();
    assert!(controller.dialog().is_none());
    assert_eq!(controller.window().tab_count(), 1);
    assert!(wait_until(Duration::from_secs(2), || !process_alive(pid_b)));

    controller.switch_tab(tab_a).expect("switch to alpha");
    controller.commit_text("alpha-ok\n");
    assert!(wait_until(Duration::from_secs(5), || {
        combined_output(&controller, tab_a).contains("GOT:alpha-ok")
    }));
}

#[test]
fn closing_the_last_tab_keeps_the_window_alive() {
    let root = TempDir::new("ui-last-tab");
    let dir = root.path().to_path_buf();
    let login = LoginId::new("ui-last-tab");
    let mut window = TerminalWindow::new(WindowId(3), login.clone(), read_loop_shell());
    window.open_shell_tab(Some(dir));
    let mut controller = UiController::new(window);
    let _ = controller.take_effects();

    controller.request_close_active();
    assert!(matches!(controller.dialog(), Some(Dialog::Close(_))));
    controller.confirm_dialog();
    assert!(controller.dialog().is_none());
    assert_eq!(controller.window().tab_count(), 0);
    assert!(controller.active_snapshot().is_none());
    assert_eq!(controller.window().login(), &login);
    assert!(controller.take_effects().contains(&UiEffect::FocusTerminal));
}

#[test]
fn switching_tabs_clears_ime_preedit_and_returns_focus_to_the_terminal() {
    let root = TempDir::new("ui-ime");
    let (mut controller, tab_a, tab_b) = two_tab_controller(&root);
    controller.switch_tab(tab_a).expect("switch to alpha");
    let _ = controller.take_effects();

    controller.set_preedit("候");
    assert_eq!(controller.active_preedit(), "候");
    assert_eq!(controller.window().tab(tab_a).expect("a").preedit(), "候");

    controller.switch_tab(tab_b).expect("switch to beta");
    assert!(
        controller.take_effects().contains(&UiEffect::FocusTerminal),
        "switching tabs must return keyboard focus to the terminal"
    );
    assert!(controller
        .window()
        .tab(tab_a)
        .expect("a")
        .preedit()
        .is_empty());
    assert!(controller.active_preedit().is_empty());

    controller.commit_text("合成\n");
    await_receipt(&controller, tab_b, "合成");
    sync_both_tabs(&mut controller, tab_a, tab_b, "after-beta-commit");
    assert!(!combined_output(&controller, tab_a).contains("合成"));
    assert!(!combined_output(&controller, tab_a).contains("候"));
    assert!(!combined_output(&controller, tab_b).contains("候"));

    controller.switch_tab(tab_a).expect("switch back to alpha");
    controller.set_preedit("草");
    controller.focus_lost();
    assert_no_preedit(&controller, tab_a, tab_b);
    sync_both_tabs(&mut controller, tab_a, tab_b, "after-focus-loss");
    assert!(!combined_output(&controller, tab_a).contains("草"));
    assert!(!combined_output(&controller, tab_b).contains("草"));

    let _ = controller.take_effects();
    controller.switch_tab(tab_a).expect("click active tab");
    assert!(controller.take_effects().contains(&UiEffect::FocusTerminal));
}

#[test]
fn an_abandoned_ime_session_cannot_reach_any_tab() {
    let root = TempDir::new("ui-ime-session");
    let (mut controller, tab_a, tab_b) = two_tab_controller(&root);
    controller.switch_tab(tab_a).expect("switch to alpha");
    let _ = controller.take_effects();

    let session_a = controller.ime_session().expect("session for alpha");
    controller.ime_preedit(session_a, "候");
    assert_eq!(controller.active_preedit(), "候");
    assert_eq!(controller.window().tab(tab_a).expect("a").preedit(), "候");

    controller.switch_tab(tab_b).expect("switch to beta");
    let _ = controller.take_effects();
    assert_no_preedit(&controller, tab_a, tab_b);

    controller.ime_preedit(session_a, "候");
    assert_no_preedit(&controller, tab_a, tab_b);
    controller.ime_commit(session_a, "候\n");
    assert_no_preedit(&controller, tab_a, tab_b);

    let session_b = controller.ime_session().expect("session for beta");
    controller.ime_preedit(session_b, "草");
    assert_eq!(controller.active_preedit(), "草");
    controller.ime_commit(session_b, "草\n");
    assert_no_preedit(&controller, tab_a, tab_b);
    await_receipt(&controller, tab_b, "草");
    sync_both_tabs(&mut controller, tab_a, tab_b, "beta-round");
    assert!(!combined_output(&controller, tab_a).contains("草"));
    assert!(!combined_output(&controller, tab_a).contains("候"));
    assert!(!combined_output(&controller, tab_b).contains("候"));

    controller.switch_tab(tab_a).expect("switch back to alpha");
    let session_a_again = controller
        .ime_session()
        .expect("session for alpha after switching back");
    assert_ne!(session_a, session_a_again);

    controller.ime_preedit(session_a, "候");
    assert_no_preedit(&controller, tab_a, tab_b);
    controller.ime_commit(session_a, "候\n");
    assert_no_preedit(&controller, tab_a, tab_b);

    controller.ime_preedit(session_a_again, "你哈");
    assert_eq!(controller.active_preedit(), "你哈");
    controller.ime_commit(session_a_again, "你哈\n");
    assert_no_preedit(&controller, tab_a, tab_b);
    await_receipt(&controller, tab_a, "你哈");
    sync_both_tabs(&mut controller, tab_a, tab_b, "alpha-round");
    assert!(!combined_output(&controller, tab_a).contains("候"));
    assert!(!combined_output(&controller, tab_b).contains("候"));
    assert!(!combined_output(&controller, tab_b).contains("你哈"));
}

#[test]
fn focus_loss_abandons_the_active_ime_session() {
    let root = TempDir::new("ui-ime-focus");
    let (mut controller, tab_a, tab_b) = two_tab_controller(&root);
    controller.switch_tab(tab_a).expect("switch to alpha");
    let _ = controller.take_effects();

    let session = controller.ime_session().expect("session for alpha");
    controller.ime_preedit(session, "候");
    assert_eq!(controller.active_preedit(), "候");
    controller.focus_lost();
    assert_no_preedit(&controller, tab_a, tab_b);
    assert_ne!(controller.ime_session(), Some(session));

    controller.ime_preedit(session, "候");
    assert_no_preedit(&controller, tab_a, tab_b);
    controller.ime_commit(session, "候\n");
    assert_no_preedit(&controller, tab_a, tab_b);
    sync_both_tabs(&mut controller, tab_a, tab_b, "after-focus-loss");
    assert!(!combined_output(&controller, tab_a).contains("候"));
    assert!(!combined_output(&controller, tab_b).contains("候"));
}

#[test]
fn terminal_output_surfaces_blocked_clipboard_and_links_for_an_explicit_decision() {
    let script = "printf '\\033]52;c;?\\007'; sleep 0.4; \
                  printf '\\033]8;;https://example.invalid\\033\\\\link\\033]8;;\\033\\\\'; \
                  sleep 0.4; printf DONE";
    let mut window = TerminalWindow::new(
        WindowId(4),
        LoginId::new("ui-events"),
        ShellCommand::new("/bin/sh", ["-c", script]),
    );
    let tab = window.open_shell_tab(None);
    let mut controller = UiController::new(window);
    let mut saw_clipboard_blocked = false;
    let mut saw_hyperlink = false;
    assert!(wait_until(Duration::from_secs(6), || {
        controller.poll();
        match controller.notice() {
            Some(Notice::ClipboardBlocked) => saw_clipboard_blocked = true,
            Some(Notice::Hyperlink { uri }) if uri == "https://example.invalid" => {
                saw_hyperlink = true;
            }
            _ => {}
        }
        combined_output(&controller, tab).contains("DONE")
    }));
    controller.poll();
    assert!(saw_clipboard_blocked, "clipboard request must be surfaced");
    assert!(saw_hyperlink, "external link must be surfaced");
    assert!(
        matches!(controller.notice(), Some(Notice::Hyperlink { uri }) if uri == "https://example.invalid"),
        "the link target must stay readable until the user decides"
    );
    assert!(controller.dialog().is_none());
    let text = combined_output(&controller, tab);
    assert!(text.contains("link"));
    assert!(!text.contains("52;c"));
}

#[test]
fn dialogs_ignore_keyboard_input_while_a_confirmation_is_open() {
    let root = TempDir::new("ui-modal");
    let (mut controller, tab_a, tab_b) = two_tab_controller(&root);
    controller.switch_tab(tab_a).expect("switch to alpha");
    let _ = controller.take_effects();
    let _ = controller.paste_text("open dialog\n");
    assert!(controller.dialog().is_some());
    controller.set_preedit("不应输入");
    controller.commit_text("不应提交");
    controller.send_input("不应发送".as_bytes());
    assert!(controller.active_preedit().is_empty());
    std::thread::sleep(Duration::from_millis(150));
    assert!(!combined_output(&controller, tab_a).contains("不应"));
    assert!(!combined_output(&controller, tab_b).contains("不应"));
}
