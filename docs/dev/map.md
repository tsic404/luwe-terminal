# Implementation map

Traceability for the frozen design (`tsic/lume-design` at
`18f40f59bf66844ec77a8644aadf0d9a8677900d`, `luwe-terminal/`). Design
identifiers appear only in this document; code, file names and test names
describe their own behavior.

## Entry points

- CLI binary: `src/bin/luwe-terminal.rs` (`--version`, `--help`,
  default GTK 4 window, `headless [--rows N] [--cols N] [-- PROGRAM ARGS...]`).
- Launcher window and tab API: `src/window.rs::TerminalWindow`.
- Files handoff service: `src/handoff.rs::TerminalService::dispatch_handoff`
  and `open_shell`.
- GTK 4 application entry: `src/ui/app.rs::run`; UI state owner:
  `src/ui/controller.rs::UiController`.

## Contract and acceptance coverage

| Design item | Implementation | Unit / integration tests |
| --- | --- | --- |
| C-13, C-15 目录与启动核对；C-33 在被证实的目录上开始；SCN-13 交接场景；AC-54 | `src/directory.rs::capture_location`, `open_locked_directory`, `verify_locked_directory`, `check_fd_identity_raw`, `check_path_identity_raw`, `check_traversal_raw`; `src/pty.rs::spawn`, `run_child`; `src/handoff.rs::LocationAdapter`, `PathLocationAdapter`, `TerminalService::dispatch_handoff`; `src/window.rs::TerminalWindow::open_verified_tab` | `src/directory.rs` tests: `capture_and_verify_accept_the_selected_directory`, `path_replacement_rejects_the_original_reference`, `reopening_a_replaced_path_detects_the_object_change`, `unmounted_volume_is_rejected_even_when_the_path_exists`, `revoked_traversal_permission_is_rejected`, `traverse_only_directory_is_accepted_without_read_permission`; `tests/handoff_directory.rs`: `handoff_starts_the_child_in_the_verified_directory`, `display_value_is_feedback_only_and_never_drives_execution`, `replaced_path_starts_no_child_and_recovers_only_with_a_new_request`, `unmounted_volume_starts_no_child_and_recovers_when_mounted_again`, `revoked_traversal_permission_starts_no_child`, `non_local_location_types_are_rejected_without_home_fallback`, `handoff_stays_inside_the_originating_login`, `duplicate_request_replays_its_receipt_and_conflicting_parameters_are_refused`, `child_exit_after_start_is_reported_by_the_original_tab`, `a_pinned_handle_for_another_object_is_rejected` |
| Files C-129 语义字段（发起上下文、请求标识、位置引用、位置类型、显示值） | `src/handoff.rs::OriginContext`, `HandoffRequest`, `LocationType`, `HandoffReceipt`, `HandoffFailure`, `local_handoff_request`; `src/directory.rs::LocationReference`, `LockedDirectory`; `src/error.rs::HandoffError::reason_code` | `tests/handoff_directory.rs::display_value_is_feedback_only_and_never_drives_execution`, `duplicate_request_replays_its_receipt_and_conflicting_parameters_are_refused`, `non_local_location_types_are_rejected_without_home_fallback` |
| C-15 终端操作限本标签；M-8 每标签独立 PTY、子进程、屏幕、滚动缓冲和输入上下文；SCN-13；AC-13 | `src/pty.rs::PtyChild` (write, resize, try_wait, close_confirmed); `src/tab.rs::Tab` (process state, current directory, preedit, commit, close); `src/window.rs::TerminalWindow` (open, switch, paste, close); `src/screen.rs::TerminalScreen` | `tests/pty_lifecycle.rs::tabs_keep_input_size_and_close_scopes_separate`, `closing_the_last_tab_does_not_log_out_the_login`, `a_child_exit_is_reported_on_its_own_tab`, `terminal_output_cannot_read_the_clipboard_or_open_links` |
| C-15 敏感粘贴预览、取消与目标失效；AC-40 标签与影响范围在确认前可读 | `src/input.rs::classify_paste`, `PastePreview`, `InputContext`; `src/window.rs::TerminalWindow::paste`, `confirm_paste`, `cancel_paste`, `request_close_tab`, `confirm_close_tab`, `cancel_close_tab`; `CloseDecision`, `PasteOutcome`, `PasteCancelReason` | `tests/pty_lifecycle.rs::sensitive_paste_never_redirects_after_cancel_switch_or_exit`, `tabs_keep_input_size_and_close_scopes_separate`; `src/input.rs` tests |
| C-15 输入法只提交已确认文字，切换清除预编辑；AC-32 输入上下文独立、输出有界不阻断其他标签 | `src/tab.rs::Tab::set_preedit`, `clear_preedit`, `commit_text`; `src/window.rs::TerminalWindow::activate`, `switch_tab`, `set_active_preedit`, `commit_to_active`; `src/ui/controller.rs::UiController::abandon_ime`, `ime_session`, `ime_preedit`, `ime_commit`; `src/pty.rs` reader thread and `DEFAULT_SCROLLBACK_ROWS`; `src/screen.rs::TerminalScreen::scrollback_lines` | `tests/pty_lifecycle.rs::ime_preedit_stays_within_its_tab`, `heavy_output_in_one_tab_does_not_block_another_tab`; `tests/ui_controller.rs::an_abandoned_ime_session_cannot_reach_any_tab`, `focus_loss_abandons_the_active_ime_session`; `src/screen.rs::scrolling_history_is_bounded` |
| C-15 控制序列不能读写共享剪贴板或启动外部应用；M-8 未知序列安全忽略 | `src/screen.rs::TerminalEvent`, `TerminalScreen::feed`, title/hyperlink/OSC 52 handling | `tests/pty_lifecycle.rs::terminal_output_cannot_read_the_clipboard_or_open_links`; `src/screen.rs::title_hyperlinks_and_clipboard_requests_are_surfaced_without_side_effects`, `unknown_sequences_are_ignored_and_counted`, `bracketed_paste_mode_is_tracked`, `alternate_screen_keeps_the_main_screen_and_its_history`, `cursor_movement_and_erase_sequences_update_the_grid`, `device_status_reports_cursor_position`, `scroll_region_confines_scrolling`, `sgr_colors_and_attributes_are_recorded_per_cell`, `prints_utf8_and_handles_partial_sequences`, `wraps_at_the_right_margin_and_scrolls_into_bounded_history`, `resize_keeps_cursor_inside_and_truncates_rows`, `wide_characters_take_two_columns_and_combining_marks_attach` |
| M-8 子进程启动失败和退出在目标标签说明，不影响其他标签 | `src/tab.rs::ProcessState`, `Tab::failed`; `src/window.rs::TerminalWindow::open_tab`, `open_shell_tab`, `request_close_tab` | `tests/pty_lifecycle.rs::a_failed_launcher_tab_explains_itself_without_affecting_others`, `a_child_exit_is_reported_on_its_own_tab`; `tests/handoff_directory.rs::child_exit_after_start_is_reported_by_the_original_tab` |
| M-8 字体、配色与快捷键是应用偏好 | `src/preferences.rs::Preferences`, `Palette`, `Shortcuts` | `src/preferences.rs::defaults_are_valid`, `invalid_font_size_is_rejected` |
| C-15 / M-8 GTK 4 窗口、标签栏、窄屏布局与状态栏；SCN-13 标签切换 | `src/ui/app.rs::run`, `AppUi::refresh_chrome`, `AppUi::focus_terminal`; `src/ui/terminal_view.rs`; `src/ui/keys.rs::translate_key`; `src/ui/copy.rs`; `src/ui/controller.rs::UiController::switch_tab`, `cycle_tab`, `open_shell_tab` | `src/ui/keys.rs` key-translation tests; `tests/ui_controller.rs::switching_tabs_clears_ime_preedit_and_returns_focus_to_the_terminal`, `closing_the_last_tab_keeps_the_window_alive` |
| C-15 / M-8 由 `ScreenSnapshot` 渲染终端屏幕（UTF-8、宽字符、颜色属性、光标、选区、预编辑覆盖层） | `src/ui/render.rs::render_screen`, `measure_cell`, `grid_size`, `resolve_color`, `cell_colors`, `selected_text` | `src/ui/render.rs` unit tests (grid metrics, palette, selection, rendered pixels) |
| C-15 敏感粘贴预览对话框与取消；AC-40 确认前显示目标标签与目录 | `src/ui/dialogs.rs::build`, `build_paste_dialog`; `src/ui/controller.rs::UiController::paste_text`, `confirm_dialog`, `cancel_dialog`; `src/ui/render.rs::preview_display` | `tests/ui_controller.rs::paste_preview_names_the_target_and_cancel_never_reaches_a_child`, `paste_preview_cancels_when_the_target_exits`, `dialogs_ignore_keyboard_input_while_a_confirmation_is_open`; `tests/pty_lifecycle.rs::sensitive_paste_never_redirects_after_cancel_switch_or_exit` |
| C-15 忙碌关闭确认对话框、目标标签/目录/进程与窄屏取消；M-8 仅关闭目标标签 | `src/ui/dialogs.rs::build`, `build_close_dialog`; `src/ui/controller.rs::UiController::request_close_active`, `request_close_tab`, `confirm_dialog`, `cancel_dialog` | `tests/ui_controller.rs::busy_close_dialog_shows_target_directory_and_process_and_cancel_keeps_running`, `closing_the_last_tab_keeps_the_window_alive`; `tests/pty_lifecycle.rs::tabs_keep_input_size_and_close_scopes_separate`, `closing_the_last_tab_does_not_log_out_the_login` |
| C-15 输入法协议绑定只提交已确认文字、切换标签清除预编辑；AC-32 输入上下文独立 | `src/ui/terminal_view.rs::attach` (`IMMulticontext` commit/preedit/focus signals, key filtering); `src/ui/app.rs::AppUi::sync_ime_context`, `retire_ime_context`, `ime_focus_in`, `ime_focus_out`, `focus_terminal`; `src/ui/ime_lifecycle.rs::retire_context`; `src/ui/controller.rs::UiController::set_preedit`, `clear_preedit`, `commit_text`, `focus_lost`, `ime_session`, `ime_preedit`, `ime_commit` | `tests/ui_controller.rs::switching_tabs_clears_ime_preedit_and_returns_focus_to_the_terminal`, `an_abandoned_ime_session_cannot_reach_any_tab`, `focus_loss_abandons_the_active_ime_session`, `tests/ime_lifecycle.rs::retiring_a_focused_context_invalidates_first_and_resets_before_unbinding`, `retiring_an_unfocused_context_still_resets_engine_composition`, `tests/pty_lifecycle.rs::ime_preedit_stays_within_its_tab` |
| C-15 控制序列不能读写剪贴板或自动打开外链；M-8 未知序列安全忽略 | `src/ui/app.rs::AppUi::sync_notice`, `open_hyperlink`; `src/ui/controller.rs::Notice`, `UiController::poll`; `src/ui/terminal_view.rs` paste/copy shortcuts | `tests/ui_controller.rs::terminal_output_surfaces_blocked_clipboard_and_links_for_an_explicit_decision`; `tests/pty_lifecycle.rs::terminal_output_cannot_read_the_clipboard_or_open_links` |
| 运行入口 | `src/bin/luwe-terminal.rs`; `src/ui/app.rs::run` | `tests/cli.rs::version_and_help_exercise_the_entry_point`, `headless_runs_a_command_in_a_pty_and_returns_its_exit_code`; real-window checks recorded in PR #2 |

## Not covered by this implementation

- `luwe-sdk` Rust/GTK 4 packages are not published yet; the window uses native
  GTK 4 and Cairo/Pango directly. Shared visual tokens and controls remain a
  follow-up once the SDK provides a Rust package.
- Input-method daemon behavior was exercised against a real ibus-libpinyin
  daemon during development; the repository tests cover session invalidation
  and child-process isolation without an IME daemon, and desktop QA still owns
  the independent runtime acceptance.
- Live Files/Session handoff: TSI-5399 has not delivered the producer side;
  the backend boundary is `LocationAdapter` and is verified with a test
  fixture.
- Packaging, release, CI workflow on `main`, and independent QA/runtime
  acceptance.
