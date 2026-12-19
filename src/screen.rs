use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Attrs {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub blink: bool,
    pub reverse: bool,
    pub hidden: bool,
    pub strikethrough: bool,
    pub fg: Color,
    pub bg: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub width: u8,
    pub attrs: Attrs,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            width: 1,
            attrs: Attrs::default(),
        }
    }
}

impl Cell {
    fn blank(attrs: Attrs) -> Self {
        Self {
            ch: ' ',
            width: 1,
            attrs,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub combining: Vec<(usize, Vec<char>)>,
}

impl Row {
    fn blank(cols: usize, attrs: Attrs) -> Self {
        Self {
            cells: vec![Cell::blank(attrs); cols],
            combining: Vec::new(),
        }
    }

    fn set_cell(&mut self, col: usize, cell: Cell) {
        if col < self.cells.len() {
            self.cells[col] = cell;
            self.combining.retain(|(index, _)| *index != col);
        }
    }

    fn attach_combining(&mut self, col: usize, mark: char) {
        if col >= self.cells.len() {
            return;
        }
        if let Some((_, marks)) = self.combining.iter_mut().find(|(index, _)| *index == col) {
            marks.push(mark);
        } else {
            self.combining.push((col, vec![mark]));
        }
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for (index, cell) in self.cells.iter().enumerate() {
            if cell.width == 0 {
                continue;
            }
            out.push(cell.ch);
            if let Some((_, marks)) = self.combining.iter().find(|(i, _)| *i == index) {
                out.extend(marks.iter());
            }
        }
        while out.ends_with(' ') {
            out.pop();
        }
        out
    }

    fn resize(&mut self, cols: usize, attrs: Attrs) {
        if cols < self.cells.len() {
            self.cells.truncate(cols);
            self.combining.retain(|(index, _)| *index < cols);
        } else if cols > self.cells.len() {
            self.cells.resize(cols, Cell::blank(attrs));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    pub visible: bool,
    pub pending_wrap: bool,
}

impl Default for Cursor {
    fn default() -> Self {
        Self {
            row: 0,
            col: 0,
            visible: true,
            pending_wrap: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Modes {
    pub autowrap: bool,
    pub origin: bool,
    pub cursor_keys_app: bool,
    pub bracketed_paste: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            autowrap: true,
            origin: false,
            cursor_keys_app: false,
            bracketed_paste: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    Bell,
    TitleChanged(String),
    Hyperlink { uri: String },
    ClipboardRequestBlocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<Row>,
    pub cursor: Cursor,
    pub title: String,
    pub alt_screen: bool,
    pub bracketed_paste: bool,
    pub scrollback_len: usize,
    pub modes: Modes,
}

enum ParserState {
    Ground,
    Escape,
    Csi {
        params: Vec<u8>,
        overflow: bool,
    },
    Osc {
        data: Vec<u8>,
        overflow: bool,
        esc: bool,
    },
    StringIgnore {
        esc: bool,
    },
    Charset,
}

struct SavedMainScreen {
    grid: Vec<Row>,
    cursor: Cursor,
    scroll_region: (usize, usize),
}

pub struct TerminalScreen {
    cols: usize,
    rows: usize,
    grid: Vec<Row>,
    cursor: Cursor,
    saved_cursor: Option<Cursor>,
    attrs: Attrs,
    scroll_region: (usize, usize),
    alt_active: bool,
    alt_saved: Option<SavedMainScreen>,
    scrollback: VecDeque<Row>,
    max_scrollback: usize,
    modes: Modes,
    title: String,
    parser: ParserState,
    utf8_pending: Vec<u8>,
    responses: Vec<u8>,
    events: VecDeque<TerminalEvent>,
    unsupported: u64,
    last_unsupported: Option<String>,
}

impl TerminalScreen {
    pub fn new(rows: usize, cols: usize, max_scrollback: usize) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        Self {
            cols,
            rows,
            grid: vec![Row::blank(cols, Attrs::default()); rows],
            cursor: Cursor::default(),
            saved_cursor: None,
            attrs: Attrs::default(),
            scroll_region: (0, rows - 1),
            alt_active: false,
            alt_saved: None,
            scrollback: VecDeque::new(),
            max_scrollback,
            modes: Modes::default(),
            title: String::new(),
            parser: ParserState::Ground,
            utf8_pending: Vec::new(),
            responses: Vec::new(),
            events: VecDeque::new(),
            unsupported: 0,
            last_unsupported: None,
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn bracketed_paste(&self) -> bool {
        self.modes.bracketed_paste
    }

    pub fn alt_screen(&self) -> bool {
        self.alt_active
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    pub fn unsupported_count(&self) -> u64 {
        self.unsupported
    }

    pub fn last_unsupported(&self) -> Option<&str> {
        self.last_unsupported.as_deref()
    }

    pub fn snapshot(&self) -> ScreenSnapshot {
        ScreenSnapshot {
            cols: self.cols,
            rows: self.rows,
            cells: self.grid.clone(),
            cursor: self.cursor,
            title: self.title.clone(),
            alt_screen: self.alt_active,
            bracketed_paste: self.modes.bracketed_paste,
            scrollback_len: self.scrollback.len(),
            modes: self.modes,
        }
    }

    pub fn visible_lines(&self) -> Vec<String> {
        self.grid.iter().map(Row::text).collect()
    }

    pub fn scrollback_lines(&self) -> Vec<String> {
        self.scrollback.iter().map(Row::text).collect()
    }

    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.responses)
    }

    pub fn take_events(&mut self) -> Vec<TerminalEvent> {
        self.events.drain(..).collect()
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.feed_byte(byte);
        }
    }

    pub fn resize(&mut self, rows: usize, cols: usize) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if rows == self.rows && cols == self.cols {
            return;
        }
        let attrs = self.attrs;
        resize_grid(&mut self.grid, rows, cols, attrs);
        if let Some(saved) = self.alt_saved.as_mut() {
            resize_grid(&mut saved.grid, rows, cols, attrs);
            saved.cursor.row = saved.cursor.row.min(rows - 1);
            saved.cursor.col = saved.cursor.col.min(cols - 1);
            saved.scroll_region = (0, rows - 1);
        }
        for row in &mut self.scrollback {
            row.resize(cols, self.attrs);
        }
        self.rows = rows;
        self.cols = cols;
        self.scroll_region = (0, rows - 1);
        self.cursor.row = self.cursor.row.min(rows - 1);
        self.cursor.col = self.cursor.col.min(cols - 1);
        self.cursor.pending_wrap = false;
    }

    fn feed_byte(&mut self, byte: u8) {
        let state = std::mem::replace(&mut self.parser, ParserState::Ground);
        match state {
            ParserState::Ground => {
                if byte == 0x1B {
                    self.flush_utf8_pending();
                    self.parser = ParserState::Escape;
                } else if byte < 0x20 || byte == 0x7F {
                    self.flush_utf8_pending();
                    self.handle_control(byte);
                } else {
                    self.push_utf8(byte);
                }
            }
            ParserState::Escape => self.handle_escape(byte),
            ParserState::Csi {
                mut params,
                mut overflow,
            } => match byte {
                0x1B => self.parser = ParserState::Escape,
                0x18 | 0x1A => {}
                b'0'..=b'9' | b';' | b'?' | b'>' | b'<' | b'=' | b'!' => {
                    if params.len() < 64 {
                        params.push(byte);
                    } else {
                        overflow = true;
                    }
                    self.parser = ParserState::Csi { params, overflow };
                }
                0x20..=0x2F => {
                    self.parser = ParserState::Csi { params, overflow };
                }
                0x40..=0x7E => {
                    if overflow {
                        self.note_unsupported("oversized control sequence");
                    } else {
                        self.dispatch_csi(&params, byte);
                    }
                }
                _ => {
                    self.parser = ParserState::Csi { params, overflow };
                }
            },
            ParserState::Osc {
                mut data,
                mut overflow,
                mut esc,
            } => {
                if esc {
                    if byte == b'\\' {
                        if overflow {
                            self.note_unsupported("oversized operating system command");
                        } else {
                            self.dispatch_osc(&data);
                        }
                    } else {
                        self.note_unsupported("unterminated operating system command");
                        self.parser = ParserState::Escape;
                        self.handle_escape(byte);
                    }
                    return;
                }
                match byte {
                    0x07 => {
                        if overflow {
                            self.note_unsupported("oversized operating system command");
                        } else {
                            self.dispatch_osc(&data);
                        }
                    }
                    0x1B => {
                        esc = true;
                        self.parser = ParserState::Osc {
                            data,
                            overflow,
                            esc,
                        };
                    }
                    0x18 | 0x1A => self.note_unsupported("cancelled operating system command"),
                    _ => {
                        if data.len() < 4096 {
                            data.push(byte);
                        } else {
                            overflow = true;
                        }
                        self.parser = ParserState::Osc {
                            data,
                            overflow,
                            esc,
                        };
                    }
                }
            }
            ParserState::StringIgnore { mut esc } => {
                if esc && byte == b'\\' {
                    return;
                }
                if byte == 0x1B {
                    esc = true;
                } else if esc || byte == 0x18 || byte == 0x1A {
                    esc = false;
                }
                self.parser = ParserState::StringIgnore { esc };
            }
            ParserState::Charset => {}
        }
    }

    fn flush_utf8_pending(&mut self) {
        if self.utf8_pending.is_empty() {
            return;
        }
        self.utf8_pending.clear();
        self.print_char('\u{FFFD}');
    }

    fn push_utf8(&mut self, byte: u8) {
        if byte < 0x80 {
            self.print_char(byte as char);
            return;
        }
        self.utf8_pending.push(byte);
        loop {
            let mut decoded = ['\0'; 4];
            let mut count = 0usize;
            let consume;
            let mut replacement = false;
            match std::str::from_utf8(&self.utf8_pending) {
                Ok(text) => {
                    for ch in text.chars().take(4) {
                        decoded[count] = ch;
                        count += 1;
                    }
                    consume = self.utf8_pending.len();
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    if valid > 0 {
                        if let Ok(text) = std::str::from_utf8(&self.utf8_pending[..valid]) {
                            for ch in text.chars().take(4) {
                                decoded[count] = ch;
                                count += 1;
                            }
                        }
                        consume = valid;
                    } else if let Some(len) = error.error_len() {
                        consume = len;
                        replacement = true;
                    } else {
                        if self.utf8_pending.len() >= 4 {
                            self.utf8_pending.clear();
                            self.print_char('\u{FFFD}');
                        }
                        break;
                    }
                }
            }
            self.utf8_pending.drain(..consume);
            for ch in decoded.iter().take(count) {
                self.print_char(*ch);
            }
            if replacement {
                self.print_char('\u{FFFD}');
            }
            if self.utf8_pending.is_empty() {
                break;
            }
        }
    }

    fn handle_control(&mut self, byte: u8) {
        match byte {
            0x07 => self.events.push_back(TerminalEvent::Bell),
            0x08 => {
                self.cursor.col = self.cursor.col.saturating_sub(1);
                self.cursor.pending_wrap = false;
            }
            0x09 => {
                let next = ((self.cursor.col / 8) + 1) * 8;
                self.cursor.col = next.min(self.cols - 1);
                self.cursor.pending_wrap = false;
            }
            0x0A..=0x0C => self.line_feed(),
            0x0D => {
                self.cursor.col = 0;
                self.cursor.pending_wrap = false;
            }
            _ => {}
        }
    }

    fn handle_escape(&mut self, byte: u8) {
        match byte {
            b'[' => {
                self.parser = ParserState::Csi {
                    params: Vec::new(),
                    overflow: false,
                };
            }
            b']' => {
                self.parser = ParserState::Osc {
                    data: Vec::new(),
                    overflow: false,
                    esc: false,
                };
            }
            b'P' | b'X' | b'^' | b'_' => {
                self.parser = ParserState::StringIgnore { esc: false };
            }
            b'(' | b')' | b'*' | b'+' | b'#' => {
                self.parser = ParserState::Charset;
            }
            b'7' => self.saved_cursor = Some(self.cursor),
            b'8' => {
                if let Some(saved) = self.saved_cursor {
                    self.cursor = saved;
                }
            }
            b'D' => self.line_feed(),
            b'E' => {
                self.cursor.col = 0;
                self.line_feed();
            }
            b'M' => self.reverse_index(),
            b'c' => self.reset(),
            b'=' | b'>' | b'\\' => {}
            0x1B => self.parser = ParserState::Escape,
            _ => self.note_unsupported(&format!("ESC {}", char::from(byte))),
        }
    }

    fn dispatch_csi(&mut self, params: &[u8], final_byte: u8) {
        let (private, body) = match params.first().copied() {
            Some(b'?') => (Some(b'?'), &params[1..]),
            Some(b'>') => (Some(b'>'), &params[1..]),
            Some(b'<') => (Some(b'<'), &params[1..]),
            Some(b'=') => (Some(b'='), &params[1..]),
            _ => (None, params),
        };
        let nums: Vec<u32> = if body.is_empty() {
            Vec::new()
        } else {
            body.split(|&b| b == b';')
                .map(|part| {
                    std::str::from_utf8(part)
                        .ok()
                        .and_then(|text| text.parse::<u32>().ok())
                        .unwrap_or(0)
                })
                .collect()
        };
        let first = nums.first().copied().unwrap_or(0);

        match (private, final_byte) {
            (None, b'A') => self.cursor_up(param_or_one(first)),
            (None, b'B') => self.cursor_down(param_or_one(first)),
            (None, b'C') => self.cursor_right(param_or_one(first)),
            (None, b'D') => self.cursor_left(param_or_one(first)),
            (None, b'E') => {
                self.cursor_down(param_or_one(first));
                self.cursor.col = 0;
            }
            (None, b'F') => {
                self.cursor_up(param_or_one(first));
                self.cursor.col = 0;
            }
            (None, b'G') | (None, b'`') => {
                let col = param_or_one(first).saturating_sub(1) as usize;
                self.cursor.col = col.min(self.cols - 1);
                self.cursor.pending_wrap = false;
            }
            (None, b'H') | (None, b'f') => {
                let row = nums.first().copied().unwrap_or(1).max(1) as usize;
                let col = nums.get(1).copied().unwrap_or(1).max(1) as usize;
                self.move_to(row - 1, col - 1);
            }
            (None, b'J') => self.erase_display(first),
            (None, b'K') => self.erase_line(first),
            (None, b'L') => self.insert_lines(param_or_one(first) as usize),
            (None, b'M') => self.delete_lines(param_or_one(first) as usize),
            (None, b'@') => self.insert_chars(param_or_one(first) as usize),
            (None, b'P') => self.delete_chars(param_or_one(first) as usize),
            (None, b'X') => self.erase_chars(param_or_one(first) as usize),
            (None, b'S') => self.scroll_up(param_or_one(first) as usize),
            (None, b'T') => self.scroll_down(param_or_one(first) as usize),
            (None, b'm') => self.apply_sgr(&nums),
            (None, b'r') => {
                let top = nums.first().copied().unwrap_or(1).max(1) as usize;
                let bottom = nums.get(1).copied().unwrap_or(self.rows as u32) as usize;
                let top = top.saturating_sub(1);
                let bottom = bottom.min(self.rows).saturating_sub(1);
                if top < bottom {
                    self.scroll_region = (top, bottom);
                } else {
                    self.scroll_region = (0, self.rows - 1);
                }
                self.cursor.row = if self.modes.origin {
                    self.scroll_region.0
                } else {
                    0
                };
                self.cursor.col = 0;
                self.cursor.pending_wrap = false;
            }
            (None, b'h') => self.set_standard_modes(&nums, true),
            (None, b'l') => self.set_standard_modes(&nums, false),
            (Some(b'?'), b'h') => self.set_private_modes(&nums, true),
            (Some(b'?'), b'l') => self.set_private_modes(&nums, false),
            (None, b'n') => match first {
                5 => self.responses.extend_from_slice(b"\x1b[0n"),
                6 => {
                    let (row, col) = if self.modes.origin {
                        (
                            self.cursor.row.saturating_sub(self.scroll_region.0) + 1,
                            self.cursor.col + 1,
                        )
                    } else {
                        (self.cursor.row + 1, self.cursor.col + 1)
                    };
                    self.responses
                        .extend_from_slice(format!("\x1b[{row};{col}R").as_bytes());
                }
                _ => self.note_unsupported("device status report"),
            },
            (None, b'c') => self.responses.extend_from_slice(b"\x1b[?1;2c"),
            (None, b's') => self.saved_cursor = Some(self.cursor),
            (None, b'u') => {
                if let Some(saved) = self.saved_cursor {
                    self.cursor = saved;
                }
            }
            (None, b'g' | b'q' | b't' | b'p') => {}
            _ => self.note_unsupported(&format!("CSI {:?} {}", private, char::from(final_byte))),
        }
    }

    fn set_standard_modes(&mut self, nums: &[u32], _enable: bool) {
        for &mode in nums {
            if mode != 4 && mode != 20 {
                self.note_unsupported(&format!("standard mode {mode}"));
            }
        }
    }

    fn set_private_modes(&mut self, nums: &[u32], enable: bool) {
        for &mode in nums {
            match mode {
                1 => self.modes.cursor_keys_app = enable,
                6 => {
                    self.modes.origin = enable;
                    self.cursor.row = if enable { self.scroll_region.0 } else { 0 };
                    self.cursor.col = 0;
                    self.cursor.pending_wrap = false;
                }
                7 => self.modes.autowrap = enable,
                25 => self.cursor.visible = enable,
                47 | 1047 => {
                    if enable {
                        self.enter_alt_screen(false);
                    } else {
                        self.leave_alt_screen();
                    }
                }
                1049 => {
                    if enable {
                        self.enter_alt_screen(true);
                    } else {
                        self.leave_alt_screen();
                    }
                }
                2004 => self.modes.bracketed_paste = enable,
                1000..=1006 | 1015 | 1016 | 12 => {}
                _ => self.note_unsupported(&format!("private mode {mode}")),
            }
        }
    }

    fn dispatch_osc(&mut self, data: &[u8]) {
        let text = String::from_utf8_lossy(data);
        let (code, rest) = match text.split_once(';') {
            Some((code, rest)) => (code, rest),
            None => (text.as_ref(), ""),
        };
        match code {
            "0" | "2" => {
                self.title = rest.to_string();
                self.events
                    .push_back(TerminalEvent::TitleChanged(self.title.clone()));
            }
            "8" => {
                let uri = rest.split_once(';').map(|(_, uri)| uri).unwrap_or(rest);
                if !uri.is_empty() {
                    self.events.push_back(TerminalEvent::Hyperlink {
                        uri: uri.to_string(),
                    });
                }
            }
            // Clipboard requests are never answered and never touch the
            // shared clipboard, even when the child process asks for it.
            "52" => self
                .events
                .push_back(TerminalEvent::ClipboardRequestBlocked),
            _ => self.note_unsupported(&format!("OSC {code}")),
        }
    }

    fn note_unsupported(&mut self, detail: &str) {
        self.unsupported = self.unsupported.saturating_add(1);
        self.last_unsupported = Some(detail.chars().take(80).collect());
    }

    fn print_char(&mut self, ch: char) {
        let width = char_width(ch);
        if width == 0 {
            self.attach_combining(ch);
            return;
        }
        if self.cursor.pending_wrap && self.modes.autowrap {
            self.cursor.col = 0;
            self.line_feed();
        }
        let width = usize::from(width);
        if width == 2 && self.cursor.col + 1 >= self.cols {
            if self.modes.autowrap {
                self.cursor.col = 0;
                self.line_feed();
            } else {
                self.cursor.col = self.cols.saturating_sub(2);
            }
        }
        let row = self.cursor.row;
        let col = self.cursor.col.min(self.cols - 1);
        self.grid[row].set_cell(
            col,
            Cell {
                ch,
                width: width as u8,
                attrs: self.attrs,
            },
        );
        if width == 2 && col + 1 < self.cols {
            self.grid[row].set_cell(
                col + 1,
                Cell {
                    ch: ' ',
                    width: 0,
                    attrs: self.attrs,
                },
            );
        }
        let next = col + width;
        if next >= self.cols {
            self.cursor.col = self.cols - 1;
            self.cursor.pending_wrap = self.modes.autowrap;
        } else {
            self.cursor.col = next;
            self.cursor.pending_wrap = false;
        }
    }

    fn attach_combining(&mut self, mark: char) {
        let row = self.cursor.row;
        let mut col = if self.cursor.pending_wrap {
            Some(self.cols - 1)
        } else if self.cursor.col > 0 {
            Some(self.cursor.col - 1)
        } else if row > 0 {
            self.grid[row - 1].attach_combining(self.cols - 1, mark);
            return;
        } else {
            None
        };
        while let Some(index) = col {
            if self.grid[row].cells[index].width != 0 {
                self.grid[row].attach_combining(index, mark);
                return;
            }
            if index == 0 {
                break;
            }
            col = Some(index - 1);
        }
    }

    fn line_feed(&mut self) {
        self.cursor.pending_wrap = false;
        if self.cursor.row == self.scroll_region.1 {
            self.scroll_up(1);
        } else if self.cursor.row + 1 < self.rows {
            self.cursor.row += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.cursor.pending_wrap = false;
        if self.cursor.row == self.scroll_region.0 {
            self.scroll_down(1);
        } else if self.cursor.row > 0 {
            self.cursor.row -= 1;
        }
    }

    fn scroll_up(&mut self, count: usize) {
        let (top, bottom) = self.scroll_region;
        for _ in 0..count {
            if top > bottom || bottom >= self.rows {
                break;
            }
            let removed = self.grid.remove(top);
            self.grid.insert(bottom, Row::blank(self.cols, self.attrs));
            if top == 0 && bottom == self.rows - 1 && !self.alt_active && self.max_scrollback > 0 {
                self.scrollback.push_back(removed);
                while self.scrollback.len() > self.max_scrollback {
                    self.scrollback.pop_front();
                }
            }
        }
    }

    fn scroll_down(&mut self, count: usize) {
        let (top, bottom) = self.scroll_region;
        for _ in 0..count {
            if top > bottom || bottom >= self.rows {
                break;
            }
            self.grid.remove(bottom);
            self.grid.insert(top, Row::blank(self.cols, self.attrs));
        }
    }

    fn cursor_up(&mut self, count: u32) {
        let (top, bottom) = self.scroll_region;
        let min = if self.cursor.row >= top && self.cursor.row <= bottom {
            top
        } else {
            0
        };
        self.cursor.row = self.cursor.row.saturating_sub(count as usize).max(min);
        self.cursor.pending_wrap = false;
    }

    fn cursor_down(&mut self, count: u32) {
        let (top, bottom) = self.scroll_region;
        let max = if self.cursor.row >= top && self.cursor.row <= bottom {
            bottom
        } else {
            self.rows - 1
        };
        self.cursor.row = (self.cursor.row + count as usize).min(max);
        self.cursor.pending_wrap = false;
    }

    fn cursor_right(&mut self, count: u32) {
        self.cursor.col = (self.cursor.col + count as usize).min(self.cols - 1);
        self.cursor.pending_wrap = false;
    }

    fn cursor_left(&mut self, count: u32) {
        self.cursor.col = self.cursor.col.saturating_sub(count as usize);
        self.cursor.pending_wrap = false;
    }

    fn move_to(&mut self, row: usize, col: usize) {
        let (top, bottom) = self.scroll_region;
        let row = if self.modes.origin {
            (top + row).clamp(top, bottom)
        } else {
            row.min(self.rows - 1)
        };
        self.cursor.row = row;
        self.cursor.col = col.min(self.cols - 1);
        self.cursor.pending_wrap = false;
    }

    fn erase_display(&mut self, mode: u32) {
        match mode {
            0 => {
                self.erase_line(0);
                for row in self.cursor.row + 1..self.rows {
                    self.grid[row] = Row::blank(self.cols, self.attrs);
                }
            }
            1 => {
                for row in 0..self.cursor.row {
                    self.grid[row] = Row::blank(self.cols, self.attrs);
                }
                self.erase_line(1);
            }
            2 => {
                for row in &mut self.grid {
                    *row = Row::blank(self.cols, self.attrs);
                }
            }
            3 => self.scrollback.clear(),
            _ => {}
        }
    }

    fn erase_line(&mut self, mode: u32) {
        let row = self.cursor.row;
        match mode {
            0 => {
                for col in self.cursor.col..self.cols {
                    self.grid[row].set_cell(col, Cell::blank(self.attrs));
                }
            }
            1 => {
                for col in 0..=self.cursor.col.min(self.cols - 1) {
                    self.grid[row].set_cell(col, Cell::blank(self.attrs));
                }
            }
            2 => self.grid[row] = Row::blank(self.cols, self.attrs),
            _ => {}
        }
    }

    fn insert_lines(&mut self, count: usize) {
        let (top, bottom) = self.scroll_region;
        if self.cursor.row < top || self.cursor.row > bottom {
            return;
        }
        for _ in 0..count {
            self.grid.remove(bottom);
            self.grid
                .insert(self.cursor.row, Row::blank(self.cols, self.attrs));
        }
    }

    fn delete_lines(&mut self, count: usize) {
        let (top, bottom) = self.scroll_region;
        if self.cursor.row < top || self.cursor.row > bottom {
            return;
        }
        for _ in 0..count {
            self.grid.remove(self.cursor.row);
            self.grid.insert(bottom, Row::blank(self.cols, self.attrs));
        }
    }

    fn insert_chars(&mut self, count: usize) {
        let row = self.cursor.row;
        let col = self.cursor.col;
        if col >= self.cols {
            return;
        }
        let count = count.min(self.cols - col);
        for _ in 0..count {
            self.grid[row].cells.pop();
            self.grid[row].cells.insert(col, Cell::blank(self.attrs));
        }
        self.grid[row].combining.retain(|(index, _)| *index < col);
    }

    fn delete_chars(&mut self, count: usize) {
        let row = self.cursor.row;
        let col = self.cursor.col;
        if col >= self.cols {
            return;
        }
        let count = count.min(self.cols - col);
        for _ in 0..count {
            self.grid[row].cells.remove(col);
            self.grid[row].cells.push(Cell::blank(self.attrs));
        }
        self.grid[row].combining.retain(|(index, _)| *index < col);
    }

    fn erase_chars(&mut self, count: usize) {
        let row = self.cursor.row;
        let end = (self.cursor.col + count).min(self.cols);
        for col in self.cursor.col..end {
            self.grid[row].set_cell(col, Cell::blank(self.attrs));
        }
    }

    fn apply_sgr(&mut self, nums: &[u32]) {
        if nums.is_empty() {
            self.attrs = Attrs::default();
            return;
        }
        let mut index = 0;
        while index < nums.len() {
            let code = nums[index];
            match code {
                0 => self.attrs = Attrs::default(),
                1 => self.attrs.bold = true,
                2 => self.attrs.dim = true,
                3 => self.attrs.italic = true,
                4 => self.attrs.underline = true,
                5 => self.attrs.blink = true,
                7 => self.attrs.reverse = true,
                8 => self.attrs.hidden = true,
                9 => self.attrs.strikethrough = true,
                22 => {
                    self.attrs.bold = false;
                    self.attrs.dim = false;
                }
                23 => self.attrs.italic = false,
                24 => self.attrs.underline = false,
                25 => self.attrs.blink = false,
                27 => self.attrs.reverse = false,
                28 => self.attrs.hidden = false,
                29 => self.attrs.strikethrough = false,
                30..=37 => self.attrs.fg = Color::Indexed((code - 30) as u8),
                38 => {
                    if let Some((color, used)) = parse_extended_color(&nums[index + 1..]) {
                        self.attrs.fg = color;
                        index += used;
                    }
                }
                39 => self.attrs.fg = Color::Default,
                40..=47 => self.attrs.bg = Color::Indexed((code - 40) as u8),
                48 => {
                    if let Some((color, used)) = parse_extended_color(&nums[index + 1..]) {
                        self.attrs.bg = color;
                        index += used;
                    }
                }
                49 => self.attrs.bg = Color::Default,
                90..=97 => self.attrs.fg = Color::Indexed((code - 90 + 8) as u8),
                100..=107 => self.attrs.bg = Color::Indexed((code - 100 + 8) as u8),
                _ => {}
            }
            index += 1;
        }
    }

    fn enter_alt_screen(&mut self, save_cursor: bool) {
        if self.alt_active {
            return;
        }
        self.alt_saved = Some(SavedMainScreen {
            grid: std::mem::replace(
                &mut self.grid,
                vec![Row::blank(self.cols, self.attrs); self.rows],
            ),
            cursor: self.cursor,
            scroll_region: self.scroll_region,
        });
        self.alt_active = true;
        self.scroll_region = (0, self.rows - 1);
        if save_cursor {
            self.saved_cursor = Some(self.cursor);
        }
        self.cursor = Cursor {
            visible: self.cursor.visible,
            ..Cursor::default()
        };
    }

    fn leave_alt_screen(&mut self) {
        if !self.alt_active {
            return;
        }
        if let Some(saved) = self.alt_saved.take() {
            self.grid = saved.grid;
            self.cursor = saved.cursor;
            self.scroll_region = saved.scroll_region;
        }
        self.alt_active = false;
    }

    fn reset(&mut self) {
        self.grid = vec![Row::blank(self.cols, Attrs::default()); self.rows];
        self.cursor = Cursor::default();
        self.saved_cursor = None;
        self.attrs = Attrs::default();
        self.scroll_region = (0, self.rows - 1);
        self.alt_active = false;
        self.alt_saved = None;
        self.scrollback.clear();
        self.modes = Modes::default();
        self.title.clear();
        self.utf8_pending.clear();
        self.parser = ParserState::Ground;
    }
}

fn param_or_one(value: u32) -> u32 {
    if value == 0 {
        1
    } else {
        value
    }
}

fn resize_grid(grid: &mut Vec<Row>, rows: usize, cols: usize, attrs: Attrs) {
    for row in grid.iter_mut() {
        row.resize(cols, attrs);
    }
    if rows < grid.len() {
        grid.truncate(rows);
    } else if rows > grid.len() {
        grid.resize_with(rows, || Row::blank(cols, attrs));
    }
}

fn parse_extended_color(rest: &[u32]) -> Option<(Color, usize)> {
    match rest.first().copied()? {
        5 => {
            let index = rest.get(1).copied()?.min(255) as u8;
            Some((Color::Indexed(index), 2))
        }
        2 => {
            let red = rest.get(1).copied()?.min(255) as u8;
            let green = rest.get(2).copied()?.min(255) as u8;
            let blue = rest.get(3).copied()?.min(255) as u8;
            Some((Color::Rgb(red, green, blue), 4))
        }
        _ => None,
    }
}

fn char_width(ch: char) -> u8 {
    let code = ch as u32;
    if code == 0 || is_combining(code) {
        return 0;
    }
    if is_wide(code) {
        2
    } else {
        1
    }
}

fn is_combining(code: u32) -> bool {
    matches!(
        code,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
            | 0xFEFF
    )
}

fn is_wide(code: u32) -> bool {
    matches!(
        code,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> TerminalScreen {
        TerminalScreen::new(4, 12, 3)
    }

    #[test]
    fn prints_utf8_and_handles_partial_sequences() {
        let mut screen = screen();
        let bytes = "héllo 芦苇".as_bytes();
        screen.feed(&bytes[..3]);
        screen.feed(&bytes[3..]);
        assert_eq!(screen.visible_lines()[0], "héllo 芦苇");
    }

    #[test]
    fn wide_characters_take_two_columns_and_combining_marks_attach() {
        let mut screen = screen();
        screen.feed("e\u{0301}芦".as_bytes());
        let snapshot = screen.snapshot();
        assert_eq!(snapshot.cells[0].cells[0].ch, 'e');
        assert_eq!(snapshot.cells[0].combining[0].1, vec!['\u{0301}']);
        assert_eq!(snapshot.cells[0].cells[1].ch, '芦');
        assert_eq!(snapshot.cells[0].cells[1].width, 2);
        assert_eq!(snapshot.cells[0].cells[2].width, 0);
        assert_eq!(snapshot.cursor.col, 3);
        assert_eq!(snapshot.cells[0].text(), "e\u{0301}芦");
    }

    #[test]
    fn wraps_at_the_right_margin_and_scrolls_into_bounded_history() {
        let mut screen = screen();
        screen.feed(b"1234567890123456\r\nA\r\nB\r\nC\r\nD\r\nE");
        assert!(screen.scrollback_len() <= 3);
        assert_eq!(screen.scrollback_len(), 3);
        assert_eq!(screen.visible_lines()[3], "E");
        assert_eq!(screen.scrollback_lines()[0], "123456789012");
        assert_eq!(screen.scrollback_lines()[2], "A");
    }

    #[test]
    fn cursor_movement_and_erase_sequences_update_the_grid() {
        let mut screen = screen();
        screen.feed(b"hello world\x1b[1;1H\x1b[K\x1b[2;3H*\x1b[2J");
        assert_eq!(screen.visible_lines()[0], "");
        assert_eq!(screen.visible_lines()[1], "");
        assert_eq!(screen.cursor().row, 1);
        assert_eq!(screen.cursor().col, 3);
    }

    #[test]
    fn sgr_colors_and_attributes_are_recorded_per_cell() {
        let mut screen = screen();
        screen.feed(b"\x1b[1;31mA\x1b[0mB\x1b[38;5;200;48;2;1;2;3mC");
        let snapshot = screen.snapshot();
        assert!(snapshot.cells[0].cells[0].attrs.bold);
        assert_eq!(snapshot.cells[0].cells[0].attrs.fg, Color::Indexed(1));
        assert!(!snapshot.cells[0].cells[1].attrs.bold);
        assert_eq!(snapshot.cells[0].cells[2].attrs.fg, Color::Indexed(200));
        assert_eq!(snapshot.cells[0].cells[2].attrs.bg, Color::Rgb(1, 2, 3));
    }

    #[test]
    fn alternate_screen_keeps_the_main_screen_and_its_history() {
        let mut screen = screen();
        screen.feed(b"main\r\n");
        screen.feed(b"\x1b[?1049hALT");
        assert!(screen.alt_screen());
        assert_eq!(screen.visible_lines()[0], "ALT");
        screen.feed(b"\x1b[?1049l");
        assert!(!screen.alt_screen());
        assert_eq!(screen.visible_lines()[0], "main");
    }

    #[test]
    fn title_hyperlinks_and_clipboard_requests_are_surfaced_without_side_effects() {
        let mut screen = screen();
        screen.feed(b"\x1b]0;build shell\x07");
        screen.feed(b"\x1b]8;;https://example.invalid\x1b\\link\x1b]8;;\x1b\\");
        screen.feed(b"\x1b]52;c;?\x07");
        assert_eq!(screen.title(), "build shell");
        assert!(screen.take_responses().is_empty());
        let events = screen.take_events();
        assert!(events.contains(&TerminalEvent::TitleChanged("build shell".into())));
        assert!(events.contains(&TerminalEvent::Hyperlink {
            uri: "https://example.invalid".into()
        }));
        assert!(events.contains(&TerminalEvent::ClipboardRequestBlocked));
    }

    #[test]
    fn device_status_reports_cursor_position() {
        let mut screen = screen();
        screen.feed(b"\x1b[2;5H\x1b[6n");
        assert_eq!(screen.take_responses(), b"\x1b[2;5R");
    }

    #[test]
    fn unknown_sequences_are_ignored_and_counted() {
        let mut screen = screen();
        screen.feed(b"a\x1b[999;999;999z b");
        assert_eq!(screen.visible_lines()[0], "a b");
        assert!(screen.unsupported_count() >= 1);
        assert!(screen.last_unsupported().is_some());
    }

    #[test]
    fn bracketed_paste_mode_is_tracked() {
        let mut screen = screen();
        assert!(!screen.bracketed_paste());
        screen.feed(b"\x1b[?2004h");
        assert!(screen.bracketed_paste());
        screen.feed(b"\x1b[?2004l");
        assert!(!screen.bracketed_paste());
    }

    #[test]
    fn scroll_region_confines_scrolling() {
        let mut screen = screen();
        screen.feed(b"\x1b[2;3r\x1b[3;1HX\r\nY");
        let lines = screen.visible_lines();
        assert_eq!(lines[0], "");
        assert_eq!(lines[1], "X");
        assert_eq!(lines[2], "Y");
    }

    #[test]
    fn resize_keeps_cursor_inside_and_truncates_rows() {
        let mut screen = screen();
        screen.feed(b"\x1b[4;10HZ");
        screen.resize(2, 6);
        assert_eq!(screen.rows(), 2);
        assert_eq!(screen.cols(), 6);
        assert!(screen.cursor().row < 2);
        assert!(screen.cursor().col < 6);
    }

    #[test]
    fn scrolling_history_is_bounded() {
        let mut screen = TerminalScreen::new(2, 4, 2);
        for _ in 0..10 {
            screen.feed(b"x\r\n");
        }
        assert_eq!(screen.scrollback_len(), 2);
    }
}
