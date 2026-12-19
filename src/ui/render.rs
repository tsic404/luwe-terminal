use gtk4::cairo;
use gtk4::pango;

use crate::preferences::{Palette, Preferences};
use crate::screen::{Attrs, Color, ScreenSnapshot};

use super::copy;

pub const PADDING: f64 = 10.0;
pub const CORNER_RADIUS: f64 = 8.0;
const WINDOW_BACKGROUND: [u8; 3] = [0xef, 0xf3, 0xf9];
const SELECTION_RGB: [u8; 3] = [0x0f, 0x6c, 0xbd];
const PREEDIT_BACKGROUND: [u8; 3] = [0x28, 0x4a, 0x6b];

const ANSI_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellMetrics {
    pub width: f64,
    pub height: f64,
}

impl Default for CellMetrics {
    fn default() -> Self {
        Self {
            width: 8.0,
            height: 16.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: (usize, usize),
    pub focus: (usize, usize),
}

impl Selection {
    pub fn new(anchor: (usize, usize), focus: (usize, usize)) -> Self {
        Self { anchor, focus }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.focus
    }

    pub fn normalized(&self, cols: usize) -> ((usize, usize), (usize, usize)) {
        let anchor = self.anchor.0 * cols + self.anchor.1;
        let focus = self.focus.0 * cols + self.focus.1;
        let (start, end) = if anchor <= focus {
            (anchor, focus)
        } else {
            (focus, anchor)
        };
        ((start / cols, start % cols), (end / cols, end % cols))
    }

    pub fn contains(&self, row: usize, col: usize, cols: usize) -> bool {
        if cols == 0 {
            return false;
        }
        let (start, end) = self.normalized(cols);
        let index = row * cols + col;
        index >= start.0 * cols + start.1 && index <= end.0 * cols + end.1
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewDisplay {
    pub text: String,
    pub escaped_controls: bool,
}

pub struct RenderState<'a> {
    pub snapshot: Option<&'a ScreenSnapshot>,
    pub preedit: &'a str,
    pub palette: &'a Palette,
    pub font: &'a pango::FontDescription,
    pub selection: Option<Selection>,
    pub focused: bool,
}

pub fn font_description(preferences: &Preferences) -> pango::FontDescription {
    pango::FontDescription::from_string(&format!(
        "{} {}",
        preferences.font_family, preferences.font_size
    ))
}

pub fn grid_size(width: f64, height: f64, metrics: &CellMetrics) -> (u16, u16) {
    let usable_width = (width - 2.0 * PADDING).max(0.0);
    let usable_height = (height - 2.0 * PADDING).max(0.0);
    let cols = if metrics.width > 0.0 {
        (usable_width / metrics.width).floor() as i64
    } else {
        1
    };
    let rows = if metrics.height > 0.0 {
        (usable_height / metrics.height).floor() as i64
    } else {
        1
    };
    (rows.clamp(1, 1000) as u16, cols.clamp(1, 1000) as u16)
}

pub fn cell_at(
    metrics: &CellMetrics,
    x: f64,
    y: f64,
    rows: usize,
    cols: usize,
) -> Option<(usize, usize)> {
    if rows == 0 || cols == 0 || metrics.width <= 0.0 || metrics.height <= 0.0 {
        return None;
    }
    let local_x = x - PADDING;
    let local_y = y - PADDING;
    if local_x < 0.0 || local_y < 0.0 {
        return None;
    }
    let col = (local_x / metrics.width).floor() as usize;
    let row = (local_y / metrics.height).floor() as usize;
    if row >= rows || col >= cols {
        return None;
    }
    Some((row, col))
}

pub fn cell_position(metrics: &CellMetrics, row: usize, col: usize) -> (f64, f64) {
    (
        PADDING + col as f64 * metrics.width,
        PADDING + row as f64 * metrics.height,
    )
}

pub fn resolve_color(color: Color, palette: &Palette) -> [u8; 3] {
    match color {
        Color::Default => palette.foreground,
        Color::Rgb(red, green, blue) => [red, green, blue],
        Color::Indexed(index) => {
            if index < 16 {
                palette.ansi[index as usize]
            } else if index < 232 {
                let value = index - 16;
                [
                    ANSI_LEVELS[(value / 36) as usize],
                    ANSI_LEVELS[((value % 36) / 6) as usize],
                    ANSI_LEVELS[(value % 6) as usize],
                ]
            } else {
                let level = 8 + (index - 232) * 10;
                [level, level, level]
            }
        }
    }
}

pub fn cell_colors(attrs: &Attrs, palette: &Palette) -> ([u8; 3], [u8; 3]) {
    let foreground = match attrs.fg {
        Color::Default => palette.foreground,
        other => resolve_color(other, palette),
    };
    let background = match attrs.bg {
        Color::Default => palette.background,
        other => resolve_color(other, palette),
    };
    let (mut foreground, background) = if attrs.reverse {
        (background, foreground)
    } else {
        (foreground, background)
    };
    if attrs.dim {
        foreground = [
            (foreground[0] as f64 * 0.65) as u8,
            (foreground[1] as f64 * 0.65) as u8,
            (foreground[2] as f64 * 0.65) as u8,
        ];
    }
    (foreground, background)
}

pub fn preview_display(text: &str) -> PreviewDisplay {
    let mut display = String::with_capacity(text.len());
    let mut escaped_controls = false;
    for ch in text.chars() {
        match ch {
            '\n' => display.push('\n'),
            '\t' => display.push_str("    "),
            c if c.is_control() => {
                escaped_controls = true;
                display.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => display.push(c),
        }
    }
    PreviewDisplay {
        text: display,
        escaped_controls,
    }
}

pub fn selected_text(snapshot: &ScreenSnapshot, selection: Selection) -> String {
    if snapshot.rows == 0 || snapshot.cols == 0 {
        return String::new();
    }
    let ((start_row, start_col), (end_row, end_col)) = selection.normalized(snapshot.cols);
    let last_row = end_row.min(snapshot.rows - 1);
    let mut lines = Vec::new();
    for row_index in start_row.min(last_row)..=last_row {
        let Some(row) = snapshot.cells.get(row_index) else {
            break;
        };
        let first_col = if row_index == start_row { start_col } else { 0 };
        let last_col = if row_index == last_row {
            end_col
        } else {
            row.cells.len().saturating_sub(1)
        };
        let mut line = String::new();
        for col in first_col..=last_col.min(row.cells.len().saturating_sub(1)) {
            let Some(cell) = row.cells.get(col) else {
                break;
            };
            if cell.width == 0 {
                continue;
            }
            line.push(cell.ch);
            if let Some((_, marks)) = row.combining.iter().find(|(index, _)| *index == col) {
                line.extend(marks.iter());
            }
        }
        while line.ends_with(' ') {
            line.pop();
        }
        lines.push(line);
    }
    lines.join("\n")
}

pub fn measure_cell(cr: &cairo::Context, font: &pango::FontDescription) -> CellMetrics {
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(font));
    layout.set_text("M");
    let (glyph_width, glyph_height) = layout.pixel_size();
    let context = layout.context();
    let metrics = context.metrics(Some(font), None);
    let digit_width = metrics.approximate_digit_width() as f64 / pango::SCALE as f64;
    let font_height = metrics.height() as f64 / pango::SCALE as f64;
    CellMetrics {
        width: digit_width.max(glyph_width as f64).max(6.0),
        height: (glyph_height as f64).max(font_height).max(10.0),
    }
}

pub fn render_screen(
    cr: &cairo::Context,
    width: f64,
    height: f64,
    state: &RenderState<'_>,
) -> CellMetrics {
    set_rgb(cr, WINDOW_BACKGROUND);
    cr.rectangle(0.0, 0.0, width, height);
    let _ = cr.fill();

    rounded_rect(cr, 0.0, 0.0, width, height, CORNER_RADIUS);
    set_rgb(cr, state.palette.background);
    let _ = cr.fill_preserve();
    cr.clip();

    let metrics = measure_cell(cr, state.font);
    let Some(snapshot) = state.snapshot else {
        draw_centered_text(
            cr,
            width,
            height,
            state.font,
            state.palette,
            copy::EMPTY_STATE,
        );
        return metrics;
    };

    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(state.font));

    let bold_font = with_weight(state.font, pango::Weight::Bold);
    let italic_font = with_style(state.font, pango::Style::Italic);
    let bold_italic_font = with_style(&bold_font, pango::Style::Italic);

    let rows = snapshot.rows.min(snapshot.cells.len());
    let cols = snapshot.cols;
    let cursor_row = snapshot.cursor.row.min(rows.saturating_sub(1));
    let cursor_col = snapshot.cursor.col.min(cols.saturating_sub(1));
    let cursor_position = (cursor_row, cursor_col);

    for row_index in 0..rows {
        let row = &snapshot.cells[row_index];
        for col_index in 0..cols.min(row.cells.len()) {
            let cell = &row.cells[col_index];
            let (x, y) = cell_position(&metrics, row_index, col_index);
            if state
                .selection
                .is_some_and(|selection| selection.contains(row_index, col_index, cols))
            {
                set_rgba(cr, SELECTION_RGB, 0.35);
                cr.rectangle(x, y, metrics.width, metrics.height);
                let _ = cr.fill();
            }
            let (foreground, background) = cell_colors(&cell.attrs, state.palette);
            if background != state.palette.background {
                set_rgb(cr, background);
                cr.rectangle(x, y, metrics.width, metrics.height);
                let _ = cr.fill();
            }
            if snapshot.cursor.visible && (row_index, col_index) == cursor_position {
                set_rgba(
                    cr,
                    state.palette.cursor,
                    if state.focused { 0.35 } else { 0.18 },
                );
                cr.rectangle(x, y, metrics.width, metrics.height);
                let _ = cr.fill();
            }
            if cell.width == 0 || cell.attrs.hidden {
                continue;
            }
            let mut cluster = String::new();
            cluster.push(cell.ch);
            if let Some((_, marks)) = row.combining.iter().find(|(index, _)| *index == col_index) {
                cluster.extend(marks.iter());
            }
            layout.set_text(&cluster);
            let font = match (cell.attrs.bold, cell.attrs.italic) {
                (true, true) => &bold_italic_font,
                (true, false) => &bold_font,
                (false, true) => &italic_font,
                (false, false) => state.font,
            };
            layout.set_font_description(Some(font));
            let has_attrs = cell.attrs.underline || cell.attrs.strikethrough;
            if has_attrs {
                let attrs = pango::AttrList::new();
                if cell.attrs.underline {
                    attrs.insert(pango::AttrInt::new_underline(pango::Underline::Single));
                }
                if cell.attrs.strikethrough {
                    attrs.insert(pango::AttrInt::new_strikethrough(true));
                }
                layout.set_attributes(Some(&attrs));
            } else {
                layout.set_attributes(None);
            }
            set_rgb(cr, foreground);
            cr.move_to(x, y);
            pangocairo::functions::show_layout(cr, &layout);
        }
    }

    if snapshot.cursor.visible && !state.focused {
        let (x, y) = cell_position(&metrics, cursor_row, cursor_col);
        set_rgba(cr, state.palette.cursor, 0.7);
        cr.rectangle(x, y + metrics.height - 2.0, metrics.width, 2.0);
        let _ = cr.fill();
    }

    if !state.preedit.is_empty() {
        draw_preedit(cr, width, &metrics, cursor_position, state);
    }

    metrics
}

fn draw_preedit(
    cr: &cairo::Context,
    width: f64,
    metrics: &CellMetrics,
    cursor: (usize, usize),
    state: &RenderState<'_>,
) {
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(state.font));
    layout.set_text(state.preedit);
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrInt::new_underline(pango::Underline::Single));
    layout.set_attributes(Some(&attrs));
    let (text_width, _) = layout.pixel_size();
    let (cursor_x, cursor_y) = cell_position(metrics, cursor.0, cursor.1);
    let box_width = text_width as f64 + 8.0;
    let x = cursor_x.min((width - PADDING - box_width).max(PADDING));
    cr.set_source_rgb(
        PREEDIT_BACKGROUND[0] as f64 / 255.0,
        PREEDIT_BACKGROUND[1] as f64 / 255.0,
        PREEDIT_BACKGROUND[2] as f64 / 255.0,
    );
    cr.rectangle(x, cursor_y, box_width, metrics.height);
    let _ = cr.fill();
    set_rgb(cr, state.palette.foreground);
    cr.move_to(x + 4.0, cursor_y);
    pangocairo::functions::show_layout(cr, &layout);
}

fn draw_centered_text(
    cr: &cairo::Context,
    width: f64,
    height: f64,
    font: &pango::FontDescription,
    palette: &Palette,
    text: &str,
) {
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(font));
    layout.set_text(text);
    let (text_width, text_height) = layout.pixel_size();
    set_rgb(cr, palette.foreground);
    cr.move_to(
        ((width - text_width as f64) / 2.0).max(PADDING),
        ((height - text_height as f64) / 2.0).max(PADDING),
    );
    pangocairo::functions::show_layout(cr, &layout);
}

fn with_weight(font: &pango::FontDescription, weight: pango::Weight) -> pango::FontDescription {
    let mut copy = font.clone();
    copy.set_weight(weight);
    copy
}

fn with_style(font: &pango::FontDescription, style: pango::Style) -> pango::FontDescription {
    let mut copy = font.clone();
    copy.set_style(style);
    copy
}

fn set_rgb(cr: &cairo::Context, rgb: [u8; 3]) {
    cr.set_source_rgb(
        rgb[0] as f64 / 255.0,
        rgb[1] as f64 / 255.0,
        rgb[2] as f64 / 255.0,
    );
}

fn set_rgba(cr: &cairo::Context, rgb: [u8; 3], alpha: f64) {
    cr.set_source_rgba(
        rgb[0] as f64 / 255.0,
        rgb[1] as f64 / 255.0,
        rgb[2] as f64 / 255.0,
        alpha,
    );
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    let radius = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    let half_pi = std::f64::consts::FRAC_PI_2;
    cr.new_sub_path();
    cr.arc(x + width - radius, y + radius, radius, -half_pi, 0.0);
    cr.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        half_pi,
    );
    cr.arc(
        x + radius,
        y + height - radius,
        radius,
        half_pi,
        std::f64::consts::PI,
    );
    cr.arc(
        x + radius,
        y + radius,
        radius,
        std::f64::consts::PI,
        1.5 * std::f64::consts::PI,
    );
    cr.close_path();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::TerminalScreen;
    use crate::ui::copy;

    fn snapshot(cols: usize, rows: usize, input: &str) -> ScreenSnapshot {
        let mut screen = TerminalScreen::new(rows, cols, 8);
        screen.feed(input.as_bytes());
        screen.snapshot()
    }

    #[test]
    fn indexed_colors_expand_from_the_palette_cube_and_grayscale() {
        let palette = Palette::default();
        assert_eq!(resolve_color(Color::Default, &palette), palette.foreground);
        assert_eq!(resolve_color(Color::Indexed(1), &palette), palette.ansi[1]);
        assert_eq!(resolve_color(Color::Indexed(16), &palette), [0, 0, 0]);
        assert_eq!(resolve_color(Color::Indexed(196), &palette), [255, 0, 0]);
        assert_eq!(resolve_color(Color::Indexed(232), &palette), [8, 8, 8]);
        assert_eq!(
            resolve_color(Color::Indexed(255), &palette),
            [238, 238, 238]
        );
        assert_eq!(resolve_color(Color::Rgb(1, 2, 3), &palette), [1, 2, 3]);
    }

    #[test]
    fn reverse_and_dim_attributes_change_the_resolved_colors() {
        let palette = Palette::default();
        let reverse = Attrs {
            reverse: true,
            ..Attrs::default()
        };
        let (foreground, background) = cell_colors(&reverse, &palette);
        assert_eq!(foreground, palette.background);
        assert_eq!(background, palette.foreground);

        let dim = Attrs {
            dim: true,
            ..Attrs::default()
        };
        let (foreground, _) = cell_colors(&dim, &palette);
        assert!(foreground[0] < palette.foreground[0]);
    }

    #[test]
    fn grid_size_reserves_padding_and_never_drops_below_one_cell() {
        let metrics = CellMetrics {
            width: 8.0,
            height: 16.0,
        };
        assert_eq!(grid_size(100.0, 60.0, &metrics), (2, 10));
        assert_eq!(grid_size(10.0, 10.0, &metrics), (1, 1));
        assert_eq!(grid_size(0.0, 0.0, &metrics), (1, 1));
    }

    #[test]
    fn pointer_positions_map_onto_cells_and_outside_points_are_rejected() {
        let metrics = CellMetrics {
            width: 8.0,
            height: 16.0,
        };
        assert_eq!(cell_at(&metrics, PADDING, PADDING, 3, 5), Some((0, 0)));
        assert_eq!(
            cell_at(&metrics, PADDING + 17.0, PADDING + 33.0, 3, 5),
            Some((2, 2))
        );
        assert_eq!(cell_at(&metrics, PADDING - 1.0, PADDING, 3, 5), None);
        assert_eq!(cell_at(&metrics, PADDING + 5.0 * 8.0, PADDING, 3, 5), None);
    }

    #[test]
    fn selection_text_keeps_wide_and_combining_characters_and_line_breaks() {
        let snapshot = snapshot(10, 3, "ab\r\n芦苇\r\ne\u{0301}x");
        let first_lines = Selection::new((0, 0), (1, 2));
        assert_eq!(selected_text(&snapshot, first_lines), "ab\n芦苇");
        let wide = Selection::new((1, 0), (1, 1));
        assert_eq!(selected_text(&snapshot, wide), "芦");
        let combining = Selection::new((2, 0), (2, 0));
        assert_eq!(selected_text(&snapshot, combining), "e\u{0301}");
    }

    #[test]
    fn preview_escapes_control_characters_but_keeps_line_breaks() {
        let display = preview_display("one\ntwo\t\x1b[31m");
        assert!(display.escaped_controls);
        assert_eq!(display.text, "one\ntwo    \\x1b[31m");
        let plain = preview_display("普通文本");
        assert!(!plain.escaped_controls);
        assert_eq!(plain.text, "普通文本");
    }

    #[test]
    fn render_paints_panel_background_and_foreground_glyphs() {
        let palette = Palette {
            foreground: [255, 0, 0],
            background: [0, 0, 0],
            cursor: [255, 255, 0],
            ..Palette::default()
        };
        let font = pango::FontDescription::from_string("Monospace 12");
        let snapshot = snapshot(8, 2, "M");
        let mut surface =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 160, 100).expect("surface");
        {
            let cr = cairo::Context::new(&surface).expect("context");
            let state = RenderState {
                snapshot: Some(&snapshot),
                preedit: "",
                palette: &palette,
                font: &font,
                selection: None,
                focused: true,
            };
            render_screen(&cr, 160.0, 100.0, &state);
        }
        let mut data = surface.data().expect("surface data");
        let bytes: &[u8] = &data;
        let mut saw_background = false;
        let mut saw_foreground = false;
        let mut index = 0;
        while index + 3 < bytes.len() {
            let pixel = &bytes[index..index + 4];
            let blue = pixel[0];
            let green = pixel[1];
            let red = pixel[2];
            if red < 30 && green < 30 && blue < 30 {
                saw_background = true;
            }
            if red > 150 && green < 120 && blue < 120 {
                saw_foreground = true;
            }
            index += 4;
        }
        assert!(saw_background, "panel background must be painted");
        assert!(saw_foreground, "foreground glyph pixels must be painted");
        let _ = &mut data;
    }

    #[test]
    fn empty_state_text_is_shown_without_tabs() {
        assert!(copy::EMPTY_STATE.contains("新建标签"));
    }
}
