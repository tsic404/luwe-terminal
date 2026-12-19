use crate::pty::ExitStatus;
use crate::tab::ProcessSummary;
use crate::window::PasteCancelReason;

pub const WINDOW_TITLE: &str = "luwe-terminal";
pub const NEW_TAB_LABEL: &str = "＋ 新建标签";
pub const NEW_TAB_COMPACT_LABEL: &str = "＋";
pub const CLOSE_TAB_LABEL: &str = "关闭当前标签";
pub const CLOSE_TAB_COMPACT_LABEL: &str = "✕";
pub const ACTIVE_TAB_SUFFIX: &str = " · 当前";
const TAB_TITLE_MAX_CHARS: usize = 28;
pub const EMPTY_STATE: &str = "没有打开的标签 · 点击「新建标签」开始";
pub const STATUS_CURRENT_PREFIX: &str = "当前标签：";
pub const STATUS_DIRECTORY_PREFIX: &str = "目录：";
pub const STATUS_PROCESS_PREFIX: &str = "进程：";
pub const NO_ACTIVE_TAB: &str = "无";
pub const UNKNOWN_DIRECTORY: &str = "未知";

pub const PASTE_HINT: &str = "包含多行或控制字符。确认前不会发送到终端。";
pub const PASTE_CONTROL_HINT: &str = "控制字符以 \\xNN 形式显示，实际粘贴内容保持不变。";
pub const PASTE_CANCEL: &str = "取消";
pub const PASTE_CONFIRM_FALLBACK: &str = "粘贴到该标签";
pub const PASTE_CANCELLED: &str = "已取消粘贴";
pub const PASTE_TARGET_CHANGED: &str = "目标标签已切换，粘贴已取消";
pub const PASTE_TARGET_EXITED: &str = "目标标签已退出，粘贴已取消";
pub const PASTE_PREVIEW_GONE: &str = "粘贴确认已失效";
pub const PASTE_NO_ACTIVE_TAB: &str = "没有活动标签，无法粘贴";
pub const PASTE_PASTED: &str = "已粘贴到当前标签";

pub const CLOSE_WARNING_DETAIL: &str = "关闭将结束本标签监督的任务，其他标签与登录继续工作。";
pub const CLOSE_CANCEL: &str = "取消并继续";
pub const CLOSE_CONFIRM_FALLBACK: &str = "关闭该标签";
pub const CLOSE_CANCELLED: &str = "已取消关闭，标签继续运行";
pub const CLOSE_TAB_MISSING: &str = "标签已不存在";

pub const CLIPBOARD_BLOCKED: &str = "终端输出请求读取剪贴板，已阻止；不会向终端返回剪贴板内容。";
pub const OPEN_LINK_LABEL: &str = "打开链接";
pub const DISMISS_LABEL: &str = "忽略";
pub const DISMISS_STATUS_LABEL: &str = "关闭";
pub const OPEN_LINK_FAILED: &str = "无法打开该链接";
pub const COPIED_SELECTION: &str = "已复制所选文本";
pub const NO_SELECTION: &str = "没有选中的文本";
pub const CLIPBOARD_UNAVAILABLE: &str = "剪贴板为空或无法读取";

pub fn active_tab_label(title: &str) -> String {
    format!("{}{ACTIVE_TAB_SUFFIX}", tab_title(title))
}

pub fn tab_label(title: &str) -> String {
    tab_title(title)
}

pub fn paste_heading(title: &str) -> String {
    format!("粘贴到「{}」？", compact_title(title))
}

pub fn paste_target_line(title: &str, cwd: Option<&std::path::Path>) -> String {
    format!(
        "目标标签：{}\n目录：{}",
        compact_title(title),
        cwd.map(|path| path.display().to_string())
            .unwrap_or_else(|| UNKNOWN_DIRECTORY.to_string())
    )
}

pub fn paste_confirm_label(title: &str) -> String {
    match short_title(&compact_title(title), 10) {
        Some(short) => format!("粘贴到「{short}」"),
        None => PASTE_CONFIRM_FALLBACK.to_string(),
    }
}

pub fn close_heading(title: &str) -> String {
    format!("关闭「{}」？", compact_title(title))
}

pub fn close_warning_title(title: &str) -> String {
    format!("「{}」仍在运行任务", compact_title(title))
}

pub fn close_target_line(title: &str, cwd: Option<&std::path::Path>) -> String {
    format!(
        "目标标签：{}\n目录：{}",
        compact_title(title),
        cwd.map(|path| path.display().to_string())
            .unwrap_or_else(|| UNKNOWN_DIRECTORY.to_string())
    )
}

pub fn close_confirm_label(title: &str) -> String {
    match short_title(&compact_title(title), 10) {
        Some(short) => format!("关闭「{short}」"),
        None => CLOSE_CONFIRM_FALLBACK.to_string(),
    }
}

pub fn closed_notice(title: &str) -> String {
    format!("已关闭标签「{}」", compact_title(title))
}

pub fn hyperlink_notice(uri: &str) -> String {
    format!("检测到外链目标：{uri}（未自动打开；由你决定是否打开）")
}

pub fn process_text(summary: &ProcessSummary) -> String {
    let state = match &summary.state {
        crate::tab::ProcessState::Running { pid } => {
            let mut text = format!("运行中 · PID {pid}");
            if let Some(pgrp) = summary.foreground_pgrp {
                text.push_str(&format!(" · 前台进程组 {pgrp}"));
            }
            text
        }
        crate::tab::ProcessState::Exited(ExitStatus::Exited(code)) => {
            format!("已退出 · 退出码 {code}")
        }
        crate::tab::ProcessState::Exited(ExitStatus::Signaled(signal)) => {
            format!("已退出 · 信号 {signal}")
        }
        crate::tab::ProcessState::FailedToStart { reason } => format!("启动失败 · {reason}"),
    };
    state
}

pub fn paste_cancel_reason(reason: PasteCancelReason) -> &'static str {
    match reason {
        PasteCancelReason::UserCancelled => PASTE_CANCELLED,
        PasteCancelReason::TargetChanged => PASTE_TARGET_CHANGED,
        PasteCancelReason::TargetNotRunning => PASTE_TARGET_EXITED,
        PasteCancelReason::PreviewGone => PASTE_PREVIEW_GONE,
        PasteCancelReason::NoActiveTab => PASTE_NO_ACTIVE_TAB,
    }
}

fn short_title(title: &str, limit: usize) -> Option<String> {
    if title.chars().count() <= limit {
        Some(title.to_string())
    } else {
        None
    }
}

fn tab_title(title: &str) -> String {
    if title.chars().count() <= TAB_TITLE_MAX_CHARS {
        title.to_string()
    } else {
        let mut truncated: String = title.chars().take(TAB_TITLE_MAX_CHARS - 1).collect();
        truncated.push('…');
        truncated
    }
}

fn compact_title(title: &str) -> String {
    if let Some((_, path)) = title.split_once(':') {
        if path.starts_with('/') || path.starts_with('~') {
            let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
            match parts.as_slice() {
                [.., parent, leaf] => return format!("{parent}/{leaf}"),
                [leaf] => return (*leaf).to_string(),
                _ => {}
            }
        }
    }
    tab_title(title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::ProcessState;

    #[test]
    fn long_tab_titles_fall_back_to_stable_button_labels() {
        assert_eq!(paste_confirm_label("素材"), "粘贴到「素材」");
        assert_eq!(
            paste_confirm_label("这是一个很长的标签标题"),
            PASTE_CONFIRM_FALLBACK
        );
        assert_eq!(close_confirm_label("工作卷"), "关闭「工作卷」");
        assert_eq!(
            close_confirm_label("这是一个很长的标签标题"),
            CLOSE_CONFIRM_FALLBACK
        );
        assert_eq!(
            paste_confirm_label("tsic@company-05:/var/log"),
            "粘贴到「var/log」"
        );
        assert_eq!(
            close_confirm_label("tsic@company-05:/var/log"),
            "关闭「var/log」"
        );
    }

    #[test]
    fn dialog_targets_use_the_short_path_not_the_full_prompt_title() {
        let long = "tsic@company-05:~/multica_workspaces/tsic-dcc004f08782/tsi-5398-da7a30261137/workdir/luwe-terminal";
        assert_eq!(compact_title(long), "workdir/luwe-terminal");
        assert_eq!(close_heading(long), "关闭「workdir/luwe-terminal」？");
        assert_eq!(
            paste_target_line(
                "tsic@company-05:/var/log",
                Some(std::path::Path::new("/var/log"))
            ),
            "目标标签：var/log\n目录：/var/log"
        );
        assert_eq!(compact_title("bash"), "bash");
    }

    #[test]
    fn long_tab_titles_are_truncated_in_the_tab_bar() {
        let long = "tsic@company-05:~/multica_workspaces/tsic-dcc004f08782/luwe-terminal";
        let active = active_tab_label(long);
        assert!(active.ends_with(ACTIVE_TAB_SUFFIX));
        assert!(active.chars().count() < 40);
        assert!(active.contains('…'));
        assert_eq!(tab_label("素材"), "素材");
    }

    #[test]
    fn process_text_identifies_running_exited_and_failed_states() {
        let running = ProcessSummary {
            state: ProcessState::Running { pid: 42 },
            foreground_pgrp: Some(42),
        };
        assert!(process_text(&running).contains("PID 42"));
        assert!(process_text(&running).contains("前台进程组 42"));

        let exited = ProcessSummary {
            state: ProcessState::Exited(ExitStatus::Exited(7)),
            foreground_pgrp: None,
        };
        assert!(process_text(&exited).contains("退出码 7"));

        let failed = ProcessSummary {
            state: ProcessState::FailedToStart {
                reason: "missing".into(),
            },
            foreground_pgrp: None,
        };
        assert!(process_text(&failed).contains("启动失败"));
    }
}
