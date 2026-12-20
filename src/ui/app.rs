use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk4::prelude::*;

use crate::ids::{LoginId, WindowId};
use crate::pty::ShellCommand;
use crate::screen::ScreenSnapshot;
use crate::window::TerminalWindow;

use super::controller::{Dialog, ImeSession, Notice, TabView, UiController, UiEffect};
use super::copy;
use super::dialogs;
use super::ime_lifecycle::{retire_context, ImeContext};
use super::render::{self, CellMetrics, Selection};
use super::terminal_view;

const TICK_MS: u64 = 50;
const NARROW_WIDTH: i32 = 560;

const STYLE: &str = r#"
window, .app-root {
  background-color: #eff3f9;
  color: #18283b;
  font-family: "Noto Sans SC", "DejaVu Sans", sans-serif;
}
.top-bar { padding: 8px 10px 4px 10px; }
.tab-strip { padding: 0; }
button.tab, button.new-tab, button.close-tab {
  padding: 5px 12px;
  min-height: 0;
  border-radius: 5px;
  border: 1px solid #9faec0;
  background-image: none;
  box-shadow: none;
  background-color: #ffffff;
  color: #212f40;
  font-size: 14px;
}
button.tab.active {
  background-color: #edf6ff;
  border-color: #0f6cbd;
  color: #084e90;
  font-weight: 700;
}
button.new-tab {
  background-color: #edf6ff;
  border-color: #0f6cbd;
  color: #084e90;
  font-weight: 700;
}
.terminal-container { padding: 0 10px 8px 10px; }
.terminal-view { background-color: transparent; }
.notice-bar {
  padding: 6px 10px;
  border-radius: 6px;
  border: 1px solid #e1c894;
  background-color: #fff3dc;
  color: #212f40;
}
.notice-bar button {
  padding: 4px 10px;
  min-height: 0;
  border-radius: 5px;
  background-image: none;
  box-shadow: none;
}
button.link-open {
  border: 1px solid #0f6cbd;
  background-color: #0f6cbd;
  color: #ffffff;
  font-weight: 700;
}
button.notice-dismiss {
  border: 1px solid #9faec0;
  background-color: #ffffff;
  color: #212f40;
}
.status-bar { padding: 6px 4px 0 4px; }
.status-title { color: #213a55; font-size: 13px; font-weight: 600; }
.status-dir { color: #475c74; font-size: 12px; }
window.dialog-window { background-color: #ffffff; }
.dialog-root { padding: 16px; background-color: #ffffff; }
.dialog-heading { font-size: 17px; font-weight: 700; color: #18283b; }
.dialog-subtitle { font-size: 12px; color: #475c74; }
.dialog-info {
  padding: 10px;
  border-radius: 6px;
  border: 1px solid #dce4ee;
  background-color: #f7f9fd;
  color: #212f40;
}
.dialog-warning {
  padding: 10px;
  border-radius: 6px;
  border: 1px solid #e1c894;
  background-color: #fff3dc;
}
.dialog-warning-title { font-size: 14px; font-weight: 600; color: #212f40; }
.dialog-warning-detail { font-size: 13px; font-weight: 700; color: #744009; }
.preview-scroll {
  border-radius: 8px;
  border: 1px solid #ced9e6;
  background-color: #f0f4fa;
}
.preview-text {
  padding: 10px;
  font-family: monospace;
  font-size: 13px;
  color: #212f40;
  background-color: transparent;
}
.dialog-root button {
  padding: 6px 14px;
  min-height: 0;
  border-radius: 5px;
  background-image: none;
  box-shadow: none;
}
button.dialog-cancel {
  border: 1px solid #0f6cbd;
  background-color: #edf6ff;
  color: #084e90;
  font-weight: 700;
}
button.dialog-confirm {
  border: 1px solid #0f6cbd;
  background-color: #0f6cbd;
  color: #ffffff;
  font-weight: 700;
}
button.dialog-close-confirm {
  border: 1px solid #9faec0;
  background-color: #ffffff;
  color: #212f40;
  font-weight: 600;
}
"#;

pub fn run() -> gtk::glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("org.luwe.Terminal")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(|app| {
        install_css();
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title(copy::WINDOW_TITLE)
            .default_width(960)
            .default_height(640)
            .build();
        let login = LoginId::new(std::env::var("USER").unwrap_or_else(|_| "local".to_string()));
        let terminal_window = TerminalWindow::new(WindowId(1), login, ShellCommand::user_shell());
        let controller = UiController::launch(terminal_window, None);
        let ui = build_ui(window, controller);
        ui.initialize();
    });
    app.run()
}

fn install_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_data(STYLE);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

pub struct AppUi {
    pub window: gtk::ApplicationWindow,
    pub controller: RefCell<UiController>,
    pub tab_scroll: gtk::ScrolledWindow,
    pub tab_strip: gtk::Box,
    pub new_button: gtk::Button,
    pub close_button: gtk::Button,
    pub notice_bar: gtk::Box,
    pub notice_label: gtk::Label,
    pub open_link_button: gtk::Button,
    pub dismiss_button: gtk::Button,
    pub terminal: gtk::DrawingArea,
    pub status_title: gtk::Label,
    pub status_dir: gtk::Label,
    pub im_context: RefCell<gtk::IMMulticontext>,
    ime_session: Cell<Option<ImeSession>>,
    ime_ready: Cell<bool>,
    ime_focused: Cell<bool>,
    pub selection: RefCell<Option<Selection>>,
    pub drag_origin: RefCell<Option<(f64, f64)>>,
    pub drag_moved: Cell<bool>,
    pub cell_metrics: RefCell<CellMetrics>,
    pub dialog_window: RefCell<Option<gtk::Window>>,
    pub shown_dialog: RefCell<Option<Dialog>>,
    pub narrow: Cell<bool>,
    pub tab_fingerprint: RefCell<String>,
    pub status_fingerprint: RefCell<String>,
    pub notice_fingerprint: RefCell<Option<Notice>>,
    pub last_frame: RefCell<Option<(Option<ScreenSnapshot>, String)>>,
}

impl ImeContext for gtk::IMMulticontext {
    fn focus_out(&self) {
        gtk::prelude::IMContextExt::focus_out(self);
    }

    fn reset(&self) {
        gtk::prelude::IMContextExt::reset(self);
    }

    fn unbind(&self) {
        gtk::prelude::IMContextExt::set_client_widget(self, None::<&gtk::Widget>);
    }
}

fn build_ui(window: gtk::ApplicationWindow, controller: UiController) -> Rc<AppUi> {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("app-root");

    let top_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    top_bar.add_css_class("top-bar");

    let tab_strip = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    tab_strip.add_css_class("tab-strip");
    let tab_scroll = gtk::ScrolledWindow::new();
    tab_scroll.add_css_class("tab-scroll");
    tab_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
    tab_scroll.set_hexpand(true);
    tab_scroll.set_min_content_height(40);
    tab_scroll.set_child(Some(&tab_strip));

    let new_button = gtk::Button::with_label(copy::NEW_TAB_LABEL);
    new_button.add_css_class("new-tab");
    new_button.set_tooltip_text(Some(copy::NEW_TAB_LABEL));
    new_button.set_focus_on_click(false);
    let close_button = gtk::Button::with_label(copy::CLOSE_TAB_LABEL);
    close_button.add_css_class("close-tab");
    close_button.set_tooltip_text(Some(copy::CLOSE_TAB_LABEL));
    close_button.set_focus_on_click(false);

    top_bar.append(&tab_scroll);
    top_bar.append(&new_button);
    top_bar.append(&close_button);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.add_css_class("terminal-container");
    content.set_hexpand(true);
    content.set_vexpand(true);

    let notice_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    notice_bar.add_css_class("notice-bar");
    notice_bar.set_visible(false);
    let notice_label = gtk::Label::new(None);
    notice_label.set_hexpand(true);
    notice_label.set_xalign(0.0);
    notice_label.set_wrap(true);
    notice_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    let open_link_button = gtk::Button::with_label(copy::OPEN_LINK_LABEL);
    open_link_button.add_css_class("link-open");
    open_link_button.set_visible(false);
    let dismiss_button = gtk::Button::with_label(copy::DISMISS_LABEL);
    dismiss_button.add_css_class("notice-dismiss");
    notice_bar.append(&notice_label);
    notice_bar.append(&open_link_button);
    notice_bar.append(&dismiss_button);

    let terminal = gtk::DrawingArea::new();
    terminal.add_css_class("terminal-view");
    terminal.set_hexpand(true);
    terminal.set_vexpand(true);
    terminal.set_focusable(true);
    terminal.set_content_width(320);
    terminal.set_content_height(340);
    terminal.set_overflow(gtk::Overflow::Hidden);

    let status_bar = gtk::Box::new(gtk::Orientation::Vertical, 2);
    status_bar.add_css_class("status-bar");
    let status_title = gtk::Label::new(None);
    status_title.add_css_class("status-title");
    status_title.set_xalign(0.0);
    status_title.set_wrap(true);
    status_title.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    let status_dir = gtk::Label::new(None);
    status_dir.add_css_class("status-dir");
    status_dir.set_xalign(0.0);
    status_dir.set_wrap(true);
    status_dir.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    status_bar.append(&status_title);
    status_bar.append(&status_dir);

    content.append(&notice_bar);
    content.append(&terminal);
    content.append(&status_bar);
    root.append(&top_bar);
    root.append(&content);
    window.set_child(Some(&root));

    Rc::new(AppUi {
        window,
        controller: RefCell::new(controller),
        tab_scroll,
        tab_strip,
        new_button,
        close_button,
        notice_bar,
        notice_label,
        open_link_button,
        dismiss_button,
        terminal,
        status_title,
        status_dir,
        im_context: RefCell::new(gtk::IMMulticontext::new()),
        ime_session: Cell::new(None),
        ime_ready: Cell::new(false),
        ime_focused: Cell::new(false),
        selection: RefCell::new(None),
        drag_origin: RefCell::new(None),
        drag_moved: Cell::new(false),
        cell_metrics: RefCell::new(CellMetrics::default()),
        dialog_window: RefCell::new(None),
        shown_dialog: RefCell::new(None),
        narrow: Cell::new(false),
        tab_fingerprint: RefCell::new(String::new()),
        status_fingerprint: RefCell::new(String::new()),
        notice_fingerprint: RefCell::new(None),
        last_frame: RefCell::new(None),
    })
}

impl AppUi {
    fn initialize(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.new_button.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.on_new_tab();
            }
        });
        let weak = Rc::downgrade(self);
        self.close_button.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.on_close_active();
            }
        });
        let weak = Rc::downgrade(self);
        self.dismiss_button.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.on_dismiss_notice();
            }
        });
        let weak = Rc::downgrade(self);
        self.open_link_button.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.on_open_link();
            }
        });

        terminal_view::attach(self);

        let keep_alive = Rc::clone(self);
        gtk::glib::timeout_add_local(Duration::from_millis(TICK_MS), move || {
            keep_alive.tick();
            gtk::glib::ControlFlow::Continue
        });

        let weak = Rc::downgrade(self);
        self.window.connect_map(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.focus_terminal();
            }
        });

        self.drain_effects();
        self.refresh_chrome();
        self.sync_notice();
        self.window.present();
        self.focus_terminal();
    }

    fn tick(self: &Rc<Self>) {
        self.controller.borrow_mut().poll();
        self.drain_effects();
        self.refresh_chrome();
        self.apply_narrow(self.terminal.width() < NARROW_WIDTH);
        self.queue_draw_if_changed();
    }

    fn drain_effects(self: &Rc<Self>) {
        let effects = self.controller.borrow_mut().take_effects();
        for effect in effects {
            match effect {
                UiEffect::FocusTerminal => self.focus_terminal(),
                UiEffect::DialogChanged => self.sync_dialog(),
                UiEffect::NoticeChanged => self.sync_notice(),
                UiEffect::ChromeChanged => self.refresh_chrome(),
            }
        }
    }

    fn focus_terminal(self: &Rc<Self>) {
        self.controller.borrow_mut().abandon_ime();
        self.sync_ime_context();
        self.terminal.grab_focus();
        self.ime_focus_in();
    }

    fn sync_ime_context(self: &Rc<Self>) {
        let current = self.controller.borrow().ime_session();
        if self.ime_ready.get() && self.ime_session.get() == current {
            return;
        }
        if self.ime_ready.get() {
            self.retire_ime_context();
        }
        let desired = self.controller.borrow().ime_session();
        let context = gtk::IMMulticontext::new();
        context.set_client_widget(Some(&self.terminal));
        if let Some(session) = desired {
            let weak = Rc::downgrade(self);
            context.connect_commit(move |_context, text| {
                if let Some(ui) = weak.upgrade() {
                    ui.controller.borrow_mut().ime_commit(session, text);
                    ui.terminal.queue_draw();
                }
            });
            let weak = Rc::downgrade(self);
            context.connect_preedit_changed(move |context| {
                let (text, _, _) = context.preedit_string();
                if let Some(ui) = weak.upgrade() {
                    ui.controller.borrow_mut().ime_preedit(session, &text);
                    ui.terminal.queue_draw();
                }
            });
        }
        *self.im_context.borrow_mut() = context;
        self.ime_session.set(desired);
        self.ime_ready.set(true);
        self.ime_focused.set(false);
    }

    /// Retires the current context in the order GTK requires: the session
    /// token is invalidated first, then the old context is focused out,
    /// reset to drop any engine composition, and unbound from its client
    /// widget. GTK registers a settings listener on that widget and finalize
    /// does not disconnect it, so dropping a bound context would leave a
    /// callback pointing at freed memory.
    fn retire_ime_context(self: &Rc<Self>) {
        let focused = self.ime_focused.replace(false);
        let old = self.im_context.borrow().clone();
        retire_context(&old, focused, || {
            self.controller.borrow_mut().abandon_ime();
        });
    }

    pub(super) fn ime_focus_in(self: &Rc<Self>) {
        self.sync_ime_context();
        if self.ime_focused.get() || !self.terminal.has_focus() {
            return;
        }
        self.im_context.borrow().focus_in();
        self.ime_focused.set(true);
    }

    pub(super) fn ime_focus_out(self: &Rc<Self>) {
        self.controller.borrow_mut().abandon_ime();
        self.sync_ime_context();
    }

    fn refresh_chrome(self: &Rc<Self>) {
        let views = self.controller.borrow_mut().tab_views();
        let fingerprint = views
            .iter()
            .map(|view| {
                format!(
                    "{}:{}:{}",
                    view.id.0,
                    view.title,
                    if view.active { "1" } else { "0" }
                )
            })
            .collect::<Vec<_>>()
            .join("|");
        if *self.tab_fingerprint.borrow() != fingerprint {
            *self.tab_fingerprint.borrow_mut() = fingerprint;
            self.rebuild_tabs(&views);
        }

        let active = views.iter().find(|view| view.active);
        let (title_text, dir_text, dir_tooltip) = match active {
            Some(view) => {
                let process = copy::process_text(&view.process);
                let dir = view
                    .cwd
                    .as_deref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| copy::UNKNOWN_DIRECTORY.to_string());
                (
                    format!(
                        "{}{} · {}{}",
                        copy::STATUS_CURRENT_PREFIX,
                        view.title,
                        copy::STATUS_PROCESS_PREFIX,
                        process
                    ),
                    format!("{}{}", copy::STATUS_DIRECTORY_PREFIX, dir),
                    Some(dir),
                )
            }
            None => (
                format!("{}{}", copy::STATUS_CURRENT_PREFIX, copy::NO_ACTIVE_TAB),
                String::new(),
                None,
            ),
        };
        let status_key = format!("{title_text}\n{dir_text}");
        if *self.status_fingerprint.borrow() != status_key {
            *self.status_fingerprint.borrow_mut() = status_key;
            self.status_title.set_text(&title_text);
            self.status_title.set_tooltip_text(Some(&title_text));
            self.status_dir.set_text(&dir_text);
            self.status_dir.set_tooltip_text(dir_tooltip.as_deref());
            self.status_dir.set_visible(active.is_some());
        }
    }

    fn rebuild_tabs(self: &Rc<Self>, views: &[TabView]) {
        while let Some(child) = self.tab_strip.first_child() {
            self.tab_strip.remove(&child);
        }
        let mut active_button = None;
        for view in views {
            let label = if view.active {
                copy::active_tab_label(&view.title)
            } else {
                copy::tab_label(&view.title)
            };
            let button = gtk::ToggleButton::new();
            button.set_label(label.as_str());
            button.set_active(view.active);
            button.set_focus_on_click(false);
            button.add_css_class("tab");
            if view.active {
                button.add_css_class("active");
            }
            button.set_tooltip_text(Some(&view.title));
            let weak = Rc::downgrade(self);
            let id = view.id;
            button.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.on_tab_clicked(id);
                }
            });
            self.tab_strip.append(&button);
            if view.active {
                active_button = Some(button);
            }
        }
        if let Some(button) = active_button {
            self.scroll_tab_into_view(&button);
        }
    }

    fn scroll_tab_into_view(&self, button: &gtk::ToggleButton) {
        let button = button.clone();
        let strip = self.tab_strip.clone();
        let scroll = self.tab_scroll.clone();
        let mut attempts = 0;
        gtk::glib::timeout_add_local(Duration::from_millis(10), move || {
            attempts += 1;
            if button.width() <= 0 && attempts < 50 {
                return gtk::glib::ControlFlow::Continue;
            }
            let target = button.clone().upcast::<gtk::Widget>();
            let mut offset = 0.0;
            let mut child = strip.first_child();
            let mut found = false;
            let mut widths_ready = true;
            while let Some(widget) = child {
                if widget == target {
                    found = true;
                    break;
                }
                let width = widget.width();
                if width <= 0 {
                    widths_ready = false;
                    break;
                }
                offset += width as f64 + 6.0;
                child = widget.next_sibling();
            }
            if !widths_ready {
                return if attempts < 50 {
                    gtk::glib::ControlFlow::Continue
                } else {
                    gtk::glib::ControlFlow::Break
                };
            }
            if !found {
                return gtk::glib::ControlFlow::Break;
            }
            let adjustment = scroll.hadjustment();
            let page = adjustment.page_size();
            let value = adjustment.value();
            let end = offset + button.width() as f64;
            if end > page && adjustment.upper() + 0.5 < end && attempts < 50 {
                return gtk::glib::ControlFlow::Continue;
            }
            if end <= page {
                adjustment.set_value(0.0);
            } else if offset < value {
                adjustment.set_value((offset - 4.0).max(0.0));
            } else if end > value + page {
                let max_value = (adjustment.upper() - page).max(0.0);
                adjustment.set_value((end - page + 4.0).min(max_value));
            }
            gtk::glib::ControlFlow::Break
        });
    }

    fn apply_narrow(&self, narrow: bool) {
        if self.narrow.get() == narrow {
            return;
        }
        self.narrow.set(narrow);
        if narrow {
            self.new_button.set_label(copy::NEW_TAB_COMPACT_LABEL);
            self.close_button.set_label(copy::CLOSE_TAB_COMPACT_LABEL);
        } else {
            self.new_button.set_label(copy::NEW_TAB_LABEL);
            self.close_button.set_label(copy::CLOSE_TAB_LABEL);
        }
    }

    fn sync_notice(&self) {
        let notice = self.controller.borrow().notice().cloned();
        if *self.notice_fingerprint.borrow() == notice {
            return;
        }
        *self.notice_fingerprint.borrow_mut() = notice.clone();
        match notice {
            None => self.notice_bar.set_visible(false),
            Some(Notice::Status(text)) => {
                self.notice_label.set_text(&text);
                self.open_link_button.set_visible(false);
                self.dismiss_button.set_label(copy::DISMISS_STATUS_LABEL);
                self.notice_bar.set_visible(true);
            }
            Some(Notice::ClipboardBlocked) => {
                self.notice_label.set_text(copy::CLIPBOARD_BLOCKED);
                self.open_link_button.set_visible(false);
                self.dismiss_button.set_label(copy::DISMISS_LABEL);
                self.notice_bar.set_visible(true);
            }
            Some(Notice::Hyperlink { uri }) => {
                self.notice_label.set_text(&copy::hyperlink_notice(&uri));
                self.open_link_button.set_visible(true);
                self.dismiss_button.set_label(copy::DISMISS_LABEL);
                self.notice_bar.set_visible(true);
            }
        }
    }

    fn sync_dialog(self: &Rc<Self>) {
        let desired = self.controller.borrow().dialog().cloned();
        if *self.shown_dialog.borrow() == desired {
            return;
        }
        if let Some(previous) = self.dialog_window.borrow_mut().take() {
            previous.destroy();
        }
        *self.shown_dialog.borrow_mut() = desired.clone();
        match desired {
            Some(dialog) => {
                let dialog_window = dialogs::build(self, &dialog);
                dialog_window.present();
                *self.dialog_window.borrow_mut() = Some(dialog_window);
            }
            None => self.focus_terminal(),
        }
    }

    pub fn handle_dialog_window_closed(self: &Rc<Self>) {
        self.dialog_window.replace(None);
        self.shown_dialog.replace(None);
        self.controller.borrow_mut().cancel_dialog();
        self.drain_effects();
    }

    fn queue_draw_if_changed(&self) {
        let current = {
            let controller = self.controller.borrow();
            (controller.active_snapshot(), controller.active_preedit())
        };
        let changed = {
            let mut last = self.last_frame.borrow_mut();
            if last.as_ref() != Some(&current) {
                *last = Some(current);
                true
            } else {
                false
            }
        };
        if changed {
            self.terminal.queue_draw();
        }
    }

    pub(crate) fn on_new_tab(self: &Rc<Self>) {
        self.selection.replace(None);
        self.controller.borrow_mut().open_shell_tab(None);
        self.drain_effects();
        self.terminal.queue_draw();
    }

    pub(crate) fn on_close_active(self: &Rc<Self>) {
        self.controller.borrow_mut().request_close_active();
        self.drain_effects();
        self.terminal.queue_draw();
    }

    pub(crate) fn on_tab_clicked(self: &Rc<Self>, tab_id: crate::ids::TabId) {
        self.selection.replace(None);
        let _ = self.controller.borrow_mut().switch_tab(tab_id);
        self.drain_effects();
        self.terminal.queue_draw();
    }

    pub(crate) fn on_cycle_tab(self: &Rc<Self>, forward: bool) {
        self.selection.replace(None);
        self.controller.borrow_mut().cycle_tab(forward);
        self.drain_effects();
        self.terminal.queue_draw();
    }

    pub(crate) fn on_paste_from_clipboard(self: &Rc<Self>) {
        if self.controller.borrow().dialog().is_some() {
            return;
        }
        let clipboard = self.terminal.display().clipboard();
        let weak = Rc::downgrade(self);
        clipboard.read_text_async(None::<&gtk::gio::Cancellable>, move |result| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            match result {
                Ok(Some(text)) => ui.on_paste_text(&text),
                _ => {
                    ui.controller
                        .borrow_mut()
                        .note_status(copy::CLIPBOARD_UNAVAILABLE);
                    ui.drain_effects();
                }
            }
        });
    }

    pub(crate) fn on_paste_text(self: &Rc<Self>, text: &str) {
        self.controller.borrow_mut().paste_text(text);
        self.drain_effects();
        self.terminal.queue_draw();
    }

    pub(crate) fn on_confirm_dialog(self: &Rc<Self>) {
        self.controller.borrow_mut().confirm_dialog();
        self.drain_effects();
        self.terminal.queue_draw();
    }

    pub(crate) fn on_cancel_dialog(self: &Rc<Self>) {
        self.controller.borrow_mut().cancel_dialog();
        self.drain_effects();
        self.terminal.queue_draw();
    }

    pub(crate) fn on_dismiss_notice(self: &Rc<Self>) {
        self.controller.borrow_mut().dismiss_notice();
        self.drain_effects();
    }

    pub(crate) fn on_open_link(self: &Rc<Self>) {
        let uri = match self.controller.borrow().notice() {
            Some(Notice::Hyperlink { uri }) => Some(uri.clone()),
            _ => None,
        };
        let Some(uri) = uri else {
            return;
        };
        let failed =
            gtk::gio::AppInfo::launch_default_for_uri(&uri, None::<&gtk::gio::AppLaunchContext>)
                .is_err();
        {
            let mut controller = self.controller.borrow_mut();
            controller.dismiss_notice();
            if failed {
                controller.note_status(copy::OPEN_LINK_FAILED);
            }
        }
        self.drain_effects();
    }

    pub(crate) fn on_copy_selection(self: &Rc<Self>) {
        let snapshot = self.controller.borrow().active_snapshot();
        let selection = *self.selection.borrow();
        if let (Some(snapshot), Some(selection)) = (snapshot, selection) {
            let text = render::selected_text(&snapshot, selection);
            if !text.is_empty() {
                let clipboard = self.terminal.display().clipboard();
                clipboard.set_text(&text);
                self.controller
                    .borrow_mut()
                    .note_status(copy::COPIED_SELECTION);
                self.drain_effects();
                return;
            }
        }
        self.controller.borrow_mut().note_status(copy::NO_SELECTION);
        self.drain_effects();
    }

    pub fn begin_selection(&self, x: f64, y: f64) {
        let snapshot = self.controller.borrow().active_snapshot();
        let metrics = *self.cell_metrics.borrow();
        let Some(snapshot) = snapshot else {
            self.selection.replace(None);
            self.terminal.queue_draw();
            return;
        };
        let cell = terminal_view::clamp_cell(&metrics, x, y, snapshot.rows, snapshot.cols);
        *self.drag_origin.borrow_mut() = Some((x, y));
        self.drag_moved.set(false);
        *self.selection.borrow_mut() = Some(Selection::new(cell, cell));
        self.terminal.queue_draw();
    }

    pub fn update_selection(&self, offset_x: f64, offset_y: f64) {
        let Some((start_x, start_y)) = *self.drag_origin.borrow() else {
            return;
        };
        let Some(selection) = *self.selection.borrow() else {
            return;
        };
        let snapshot = self.controller.borrow().active_snapshot();
        let Some(snapshot) = snapshot else {
            return;
        };
        let metrics = *self.cell_metrics.borrow();
        let cell = terminal_view::clamp_cell(
            &metrics,
            start_x + offset_x,
            start_y + offset_y,
            snapshot.rows,
            snapshot.cols,
        );
        if cell != selection.anchor {
            self.drag_moved.set(true);
        }
        *self.selection.borrow_mut() = Some(Selection::new(selection.anchor, cell));
        self.terminal.queue_draw();
    }

    pub fn finish_selection(&self) {
        if !self.drag_moved.get() {
            *self.selection.borrow_mut() = None;
        }
        *self.drag_origin.borrow_mut() = None;
        self.terminal.queue_draw();
    }
}
