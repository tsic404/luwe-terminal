use std::rc::Rc;

use gtk4 as gtk;
use gtk4::prelude::*;

use super::app::AppUi;
use super::controller::{CloseDialog, Dialog, PasteDialog};
use super::copy;

pub fn build(ui: &Rc<AppUi>, dialog: &Dialog) -> gtk::Window {
    match dialog {
        Dialog::Paste(paste) => build_paste_dialog(ui, paste),
        Dialog::Close(close) => build_close_dialog(ui, close),
    }
}

fn dialog_window(ui: &Rc<AppUi>, title: &str, width: i32, height: i32) -> gtk::Window {
    let window = gtk::Window::builder()
        .title(title)
        .transient_for(&ui.window)
        .modal(true)
        .default_width(width)
        .default_height(height)
        .build();
    window.add_css_class("dialog-window");
    window.set_size_request(260, -1);

    let weak = Rc::downgrade(ui);
    window.connect_close_request(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.handle_dialog_window_closed();
        }
        gtk::glib::Propagation::Proceed
    });

    let key_controller = gtk::EventControllerKey::new();
    let weak = Rc::downgrade(ui);
    key_controller.connect_key_pressed(move |_, keyval, _, _| {
        if keyval == gtk::gdk::Key::Escape {
            if let Some(ui) = weak.upgrade() {
                ui.on_cancel_dialog();
            }
            gtk::glib::Propagation::Stop
        } else {
            gtk::glib::Propagation::Proceed
        }
    });
    window.add_controller(key_controller);
    window
}

fn build_paste_dialog(ui: &Rc<AppUi>, dialog: &PasteDialog) -> gtk::Window {
    let preview = &dialog.preview;
    let narrow = ui.narrow.get();
    let width = if narrow { 320 } else { 400 };
    let height = dialog_height(ui, 380, 300);
    let window = dialog_window(
        ui,
        &copy::paste_heading(&preview.target_title),
        width,
        height,
    );

    let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.add_css_class("dialog-root");
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);

    let heading = gtk::Label::new(Some(&copy::paste_heading(&preview.target_title)));
    heading.add_css_class("dialog-heading");
    heading.set_xalign(0.0);
    heading.set_wrap(true);
    heading.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

    let info = gtk::Label::new(Some(&copy::paste_target_line(
        &preview.target_title,
        preview.target_cwd.as_deref(),
    )));
    info.add_css_class("dialog-info");
    info.set_xalign(0.0);
    info.set_wrap(true);
    info.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

    let hint = gtk::Label::new(Some(copy::PASTE_HINT));
    hint.add_css_class("dialog-subtitle");
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    hint.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

    body.append(&heading);
    body.append(&info);
    body.append(&hint);

    if dialog.escaped_controls {
        let control_hint = gtk::Label::new(Some(copy::PASTE_CONTROL_HINT));
        control_hint.add_css_class("dialog-subtitle");
        control_hint.set_xalign(0.0);
        control_hint.set_wrap(true);
        control_hint.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        body.append(&control_hint);
    }

    let preview_label = gtk::Label::new(Some(&dialog.preview_display));
    preview_label.add_css_class("preview-text");
    preview_label.set_xalign(0.0);
    preview_label.set_yalign(0.0);
    preview_label.set_hexpand(true);
    preview_label.set_wrap(true);
    preview_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    let preview_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    preview_box.add_css_class("preview-scroll");
    preview_box.append(&preview_label);
    body.append(&preview_box);

    let body_scroll = scrolled_body(&body, height - 80, narrow);
    root.append(&body_scroll);

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    buttons.set_hexpand(true);

    let cancel = gtk::Button::with_label(copy::PASTE_CANCEL);
    cancel.add_css_class("dialog-cancel");
    let confirm = gtk::Button::with_label(&copy::paste_confirm_label(&preview.target_title));
    confirm.add_css_class("dialog-confirm");
    confirm.set_tooltip_text(Some(copy::PASTE_CONFIRM_FALLBACK));
    buttons.append(&cancel);
    buttons.append(&confirm);
    root.append(&buttons);

    window.set_child(Some(&root));

    let weak = Rc::downgrade(ui);
    cancel.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.on_cancel_dialog();
        }
    });
    let weak = Rc::downgrade(ui);
    confirm.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.on_confirm_dialog();
        }
    });
    let cancel_focus = cancel.clone();
    window.connect_map(move |_| {
        cancel_focus.grab_focus();
    });
    window
}

fn build_close_dialog(ui: &Rc<AppUi>, dialog: &CloseDialog) -> gtk::Window {
    let narrow = ui.narrow.get();
    let width = if narrow { 320 } else { 400 };
    let height = dialog_height(ui, if narrow { 380 } else { 320 }, 280);
    let window = dialog_window(ui, &copy::close_heading(&dialog.title), width, height);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.add_css_class("dialog-root");
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);

    let heading = gtk::Label::new(Some(&copy::close_heading(&dialog.title)));
    heading.add_css_class("dialog-heading");
    heading.set_xalign(0.0);
    heading.set_wrap(true);
    heading.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

    let warning = gtk::Box::new(gtk::Orientation::Vertical, 4);
    warning.add_css_class("dialog-warning");
    let warning_title = gtk::Label::new(Some(&copy::close_warning_title(&dialog.title)));
    warning_title.add_css_class("dialog-warning-title");
    warning_title.set_xalign(0.0);
    warning_title.set_wrap(true);
    warning_title.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    let warning_detail = gtk::Label::new(Some(copy::CLOSE_WARNING_DETAIL));
    warning_detail.add_css_class("dialog-warning-detail");
    warning_detail.set_xalign(0.0);
    warning_detail.set_wrap(true);
    warning_detail.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    warning.append(&warning_title);
    warning.append(&warning_detail);

    let info = gtk::Label::new(Some(&copy::close_target_line(
        &dialog.title,
        dialog.cwd.as_deref(),
    )));
    info.add_css_class("dialog-info");
    info.set_xalign(0.0);
    info.set_wrap(true);
    info.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

    let process = gtk::Label::new(Some(&format!(
        "{}{}",
        copy::STATUS_PROCESS_PREFIX,
        copy::process_text(&dialog.process)
    )));
    process.add_css_class("dialog-subtitle");
    process.set_xalign(0.0);
    process.set_wrap(true);
    process.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

    body.append(&heading);
    body.append(&warning);
    body.append(&info);
    body.append(&process);

    let body_scroll = scrolled_body(&body, height - 80, narrow);
    root.append(&body_scroll);

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    buttons.set_hexpand(true);

    let cancel = gtk::Button::with_label(copy::CLOSE_CANCEL);
    cancel.add_css_class("dialog-cancel");
    let confirm = gtk::Button::with_label(&copy::close_confirm_label(&dialog.title));
    confirm.add_css_class("dialog-close-confirm");
    confirm.set_tooltip_text(Some(copy::CLOSE_CONFIRM_FALLBACK));
    buttons.append(&cancel);
    buttons.append(&confirm);
    root.append(&buttons);

    window.set_child(Some(&root));

    let weak = Rc::downgrade(ui);
    cancel.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.on_cancel_dialog();
        }
    });
    let weak = Rc::downgrade(ui);
    confirm.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.on_confirm_dialog();
        }
    });
    let cancel_focus = cancel.clone();
    window.connect_map(move |_| {
        cancel_focus.grab_focus();
    });
    window
}

fn scrolled_body(body: &gtk::Box, max_content_height: i32, narrow: bool) -> gtk::ScrolledWindow {
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_propagate_natural_height(true);
    scroll.set_min_content_height(if narrow { 150 } else { 140 });
    scroll.set_max_content_height(max_content_height);
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.set_child(Some(body));
    scroll
}

fn dialog_height(ui: &AppUi, desired: i32, minimum: i32) -> i32 {
    let window_height = ui.window.height();
    let cap = if window_height > 0 {
        (window_height - 40).max(minimum)
    } else {
        desired
    };
    desired.min(cap)
}
