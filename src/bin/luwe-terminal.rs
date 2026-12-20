use std::ffi::OsString;
use std::io::Write;
use std::sync::mpsc;

use luwe_terminal::pty::{self, ExitStatus, ShellCommand, SpawnRequest, WorkingDirectory};

fn main() {
    let code = run();
    std::process::exit(code);
}

fn run() -> i32 {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|arg| arg.to_str()) {
        Some("--version") | Some("-V") => {
            println!("luwe-terminal {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some("--help") | Some("-h") => {
            print_help();
            0
        }
        None => i32::from(luwe_terminal::ui::run()),
        Some("headless") => run_headless(&args[1..]),
        Some(other) => {
            eprintln!("luwe-terminal: unknown command `{other}`\n");
            print_help();
            2
        }
    }
}

fn print_help() {
    println!(
        "luwe-terminal {version}\n\
         \n\
         LUWE terminal emulator. Opens a GTK 4 window with a tab per local PTY.\n\
         \n\
         USAGE:\n\
           luwe-terminal\n\
           luwe-terminal --version\n\
           luwe-terminal headless [--rows N] [--cols N] [-- PROGRAM [ARGS...]]\n\
         \n\
         `headless` runs a command (the user's shell by default) in a fresh PTY\n\
         attached to the current terminal without opening the GTK 4 window. It\n\
         is a diagnostic entry, not the desktop window.",
        version = env!("CARGO_PKG_VERSION")
    );
}

fn run_headless(args: &[OsString]) -> i32 {
    let mut rows = pty::DEFAULT_ROWS;
    let mut cols = pty::DEFAULT_COLS;
    let mut index = 0;
    let mut program: Option<OsString> = None;
    let mut program_args: Vec<OsString> = Vec::new();

    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            index += 1;
            if let Some(value) = args.get(index) {
                program = Some(value.clone());
                program_args.extend(args[index + 1..].iter().cloned());
            }
            break;
        }
        match arg.to_str() {
            Some("--rows") => {
                index += 1;
                rows = parse_size(args.get(index)).unwrap_or(rows);
            }
            Some("--cols") => {
                index += 1;
                cols = parse_size(args.get(index)).unwrap_or(cols);
            }
            _ => {
                eprintln!(
                    "luwe-terminal: unexpected argument `{}`",
                    arg.to_string_lossy()
                );
                return 2;
            }
        }
        index += 1;
    }

    if let Some((tty_rows, tty_cols)) = terminal_size(0) {
        rows = tty_rows;
        cols = tty_cols;
    }

    let command = match program {
        Some(program) => ShellCommand::new(program, program_args),
        None => ShellCommand::user_shell(),
    };

    let (tap, output_rx) = mpsc::sync_channel::<Vec<u8>>(32);
    let mut request = SpawnRequest::new(command, WorkingDirectory::Inherit);
    request.rows = rows;
    request.cols = cols;
    request.output_tap = Some(tap);

    let mut child = match pty::spawn(request) {
        Ok(child) => child,
        Err(error) => {
            eprintln!("luwe-terminal: {error}");
            return 1;
        }
    };

    let output_thread = std::thread::spawn(move || {
        let mut stdout = std::io::stdout();
        while let Ok(chunk) = output_rx.recv() {
            if stdout.write_all(&chunk).is_err() {
                break;
            }
            let _ = stdout.flush();
        }
    });

    let _raw = RawMode::enable_if_tty();
    let mut stdin_open = true;
    let mut exit = None;

    while exit.is_none() {
        if stdin_open {
            let mut poll_fd = libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: poll_fd is a valid single pollfd value.
            let rc = unsafe { libc::poll(&mut poll_fd, 1, 50) };
            if rc > 0 {
                if poll_fd.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                    let mut buf = [0u8; 4096];
                    // SAFETY: buf is writable and fd 0 is standard input.
                    let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
                    if n > 0 {
                        let _ = child.write_input(&buf[..n as usize]);
                    } else if n == 0 {
                        stdin_open = false;
                    } else {
                        let errno = last_errno();
                        if errno != libc::EINTR && errno != libc::EAGAIN {
                            stdin_open = false;
                        }
                    }
                }
                if poll_fd.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                    stdin_open = false;
                }
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        exit = child.try_wait();
        if let Some((tty_rows, tty_cols)) = terminal_size(0) {
            if child.size() != (tty_rows, tty_cols) {
                let _ = child.resize(tty_rows, tty_cols);
            }
        }
    }

    drop(child);
    let _ = output_thread.join();
    match exit {
        Some(ExitStatus::Exited(code)) => code,
        Some(ExitStatus::Signaled(signal)) => 128 + signal,
        None => 1,
    }
}

fn parse_size(value: Option<&OsString>) -> Option<u16> {
    value?
        .to_str()?
        .parse::<u16>()
        .ok()
        .filter(|size| *size > 0)
}

fn terminal_size(fd: i32) -> Option<(u16, u16)> {
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: size is a valid writable winsize buffer.
    let rc = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut size) };
    if rc == 0 && size.ws_row > 0 && size.ws_col > 0 {
        Some((size.ws_row, size.ws_col))
    } else {
        None
    }
}

fn last_errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

struct RawMode {
    original: Option<libc::termios>,
}

impl RawMode {
    fn enable_if_tty() -> Self {
        // SAFETY: isatty has no preconditions.
        if unsafe { libc::isatty(0) } != 1 {
            return Self { original: None };
        }
        let mut original: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: original is writable and fd 0 is a terminal.
        if unsafe { libc::tcgetattr(0, &mut original) } != 0 {
            return Self { original: None };
        }
        let mut raw = original;
        // SAFETY: raw is a valid termios initialized from tcgetattr.
        unsafe {
            libc::cfmakeraw(&mut raw);
        }
        // SAFETY: raw is valid and fd 0 is a terminal.
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw) } != 0 {
            return Self { original: None };
        }
        Self {
            original: Some(original),
        }
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        if let Some(original) = &self.original {
            // SAFETY: original came from tcgetattr on fd 0.
            unsafe {
                libc::tcsetattr(0, libc::TCSANOW, original);
            }
        }
    }
}
