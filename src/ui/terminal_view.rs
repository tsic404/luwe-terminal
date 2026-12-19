use std::rc::Rc;

use gtk4 as gtk;
use gtk4::gdk;
use gtk4::glib::translate::IntoGlib;
use gtk4::prelude::*;

use super::app::AppUi;
use super::keys;
use super::render::{self, RenderState};

pub fn attach(ui: &Rc<AppUi>) {
    attach_draw(ui);
    attach_keys(ui);
    attach_focus(ui);
    attach_selection(ui);
}

fn attach_draw(ui: &Rc<AppUi>) {
    let weak = Rc::downgrade(ui);
    ui.terminal.set_draw_func(move |_area, cr, width, height| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let (snapshot, preedit, preferences) = {
            let controller = ui.controller.borrow();
            (
                controller.active_snapshot(),
                controller.active_preedit(),
                controller.preferences().clone(),
            )
        };
        let font = render::font_description(&preferences);
        let palette = preferences.palette;
        let selection = *ui.selection.borrow();
        let focused = ui.terminal.has_focus();
        let metrics = {
            let state = RenderState {
                snapshot: snapshot.as_ref(),
                preedit: &preedit,
                palette: &palette,
                font: &font,
                selection,
                focused,
            };
            render::render_screen(cr, width as f64, height as f64, &state)
        };
        *ui.cell_metrics.borrow_mut() = metrics;
        if let Some(snapshot) = &snapshot {
            let (rows, cols) = render::grid_size(width as f64, height as f64, &metrics);
            if (rows as usize, cols as usize) != (snapshot.rows, snapshot.cols) {
                ui.controller.borrow_mut().resize_active(rows, cols);
            }
        }
    });
}

fn attach_keys(ui: &Rc<AppUi>) {
    let key_controller = gtk::EventControllerKey::new();
    let weak = Rc::downgrade(ui);
    key_controller.connect_key_pressed(move |controller, key, _keycode, state| {
        let Some(ui) = weak.upgrade() else {
            return gtk::glib::Propagation::Proceed;
        };
        let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = state.contains(gdk::ModifierType::ALT_MASK);
        let super_key = state.contains(gdk::ModifierType::SUPER_MASK);
        let keyval = key.into_glib();

        if ctrl && shift && !alt {
            if let Some(letter) = keys::shortcut_letter(keyval) {
                match letter {
                    't' => {
                        ui.on_new_tab();
                        return gtk::glib::Propagation::Stop;
                    }
                    'w' => {
                        ui.on_close_active();
                        return gtk::glib::Propagation::Stop;
                    }
                    'v' => {
                        ui.on_paste_from_clipboard();
                        return gtk::glib::Propagation::Stop;
                    }
                    'c' => {
                        ui.on_copy_selection();
                        return gtk::glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }
        }
        if ctrl && !shift && !alt {
            if keyval == keys::KEY_PAGE_DOWN {
                ui.on_cycle_tab(true);
                return gtk::glib::Propagation::Stop;
            }
            if keyval == keys::KEY_PAGE_UP {
                ui.on_cycle_tab(false);
                return gtk::glib::Propagation::Stop;
            }
        }

        if let Some(event) = controller.current_event() {
            if ui.im_context.borrow().filter_keypress(&event) {
                return gtk::glib::Propagation::Stop;
            }
        }

        let modes = ui
            .controller
            .borrow()
            .active_snapshot()
            .map(|snapshot| snapshot.modes)
            .unwrap_or_default();
        let modifiers = keys::Modifiers {
            ctrl,
            shift,
            alt,
            super_key,
        };
        if let Some(bytes) = keys::translate_key(keyval, modifiers, modes) {
            ui.controller.borrow_mut().send_input(&bytes);
            ui.terminal.queue_draw();
            return gtk::glib::Propagation::Stop;
        }
        gtk::glib::Propagation::Proceed
    });
    ui.terminal.add_controller(key_controller);
}

fn attach_focus(ui: &Rc<AppUi>) {
    let focus_controller = gtk::EventControllerFocus::new();
    let weak = Rc::downgrade(ui);
    focus_controller.connect_enter(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.ime_focus_in();
        }
    });
    let weak = Rc::downgrade(ui);
    focus_controller.connect_leave(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.controller.borrow_mut().focus_lost();
            ui.ime_focus_out();
            ui.terminal.queue_draw();
        }
    });
    ui.terminal.add_controller(focus_controller);
}

fn attach_selection(ui: &Rc<AppUi>) {
    let drag = gtk::GestureDrag::new();
    drag.set_button(1);
    let weak = Rc::downgrade(ui);
    drag.connect_drag_begin(move |_gesture, start_x, start_y| {
        if let Some(ui) = weak.upgrade() {
            ui.terminal.grab_focus();
            ui.begin_selection(start_x, start_y);
        }
    });
    let weak = Rc::downgrade(ui);
    drag.connect_drag_update(move |_gesture, offset_x, offset_y| {
        if let Some(ui) = weak.upgrade() {
            ui.update_selection(offset_x, offset_y);
        }
    });
    let weak = Rc::downgrade(ui);
    drag.connect_drag_end(move |_gesture, offset_x, offset_y| {
        if let Some(ui) = weak.upgrade() {
            ui.update_selection(offset_x, offset_y);
            ui.finish_selection();
        }
    });
    ui.terminal.add_controller(drag);
}

pub fn clamp_cell(
    metrics: &render::CellMetrics,
    x: f64,
    y: f64,
    rows: usize,
    cols: usize,
) -> (usize, usize) {
    if rows == 0 || cols == 0 {
        return (0, 0);
    }
    let row = (((y - render::PADDING) / metrics.height).floor() as i64)
        .clamp(0, rows.saturating_sub(1) as i64) as usize;
    let col = (((x - render::PADDING) / metrics.width).floor() as i64)
        .clamp(0, cols.saturating_sub(1) as i64) as usize;
    (row, col)
}
