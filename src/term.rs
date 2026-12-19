//! The TERMINAL view: a shell in a pseudo-terminal, drawn from a vt100 screen.
//!
//! The shell starts in the active repository the first time the view shows.
//! A reader thread forwards its output to the UI loop, which feeds the vt100
//! parser; keys typed while the view has the focus go to the shell.

use std::fs::File;
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub struct Terminal {
    pub parser: vt100::Parser,
    master: File,
    child: Child,
    pub exited: bool,
    size: (u16, u16),
    /// Lines scrolled back into the history (0: following the output).
    pub scrolled: usize,
}

/// Output of the shell, or None when it exited.
pub type Chunk = Option<Vec<u8>>;

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).expect("non-zero")
}

fn set_winsize(fd: i32, rows: u16, cols: u16) {
    let ws = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: fd is a valid pty master and ws a valid winsize.
    unsafe {
        libc::ioctl(fd, libc::TIOCSWINSZ, &ws);
    }
}

impl Terminal {
    /// Start the user's shell in `dir`, `rows` x `cols`. `notify` receives its output.
    pub fn spawn(dir: &Path, rows: u16, cols: u16, notify: impl Fn(Chunk) + Send + 'static) -> Result<Terminal, String> {
        let (mut master, mut slave) = (0, 0);
        let mut ws = libc::winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 };
        // SAFETY: openpty writes two fds; the null pointers mean "no name, default termios".
        // Mutable pointers fit both signatures (const on Linux, mut on macOS).
        let rc = unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &mut ws) };
        if rc != 0 {
            return Err(format!("could not open a pseudo-terminal: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: openpty succeeded, so both fds are open and owned by us.
        let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        let io = |fd: &OwnedFd| fd.try_clone().map(Stdio::from).map_err(|e| e.to_string());
        let mut cmd = Command::new(&shell);
        cmd.current_dir(dir).stdin(io(&slave)?).stdout(io(&slave)?).stderr(io(&slave)?).env("TERM", "xterm-256color").env_remove("REVISOR_NO_UPDATE_CHECK");
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // The slave pty (fd 0 now) becomes the controlling terminal.
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().map_err(|e| format!("could not start {shell}: {e}"))?;
        drop(slave);
        let master = File::from(master);
        let mut reader = master.try_clone().map_err(|e| e.to_string())?;
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        notify(None);
                        break;
                    }
                    Ok(n) => notify(Some(buf[..n].to_vec())),
                }
            }
        });
        Ok(Terminal { parser: vt100::Parser::new(nz(rows), nz(cols), 2000), master, child, exited: false, size: (rows, cols), scrolled: 0 })
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
        if self.scrolled > 0 {
            // Keep the same lines on screen while new output arrives.
            self.parser.screen_mut().set_scrollback(self.scrolled);
            self.scrolled = self.parser.screen().scrollback();
        }
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        if (rows, cols) == self.size || rows == 0 || cols == 0 {
            return;
        }
        self.size = (rows, cols);
        self.parser.screen_mut().set_size(nz(rows), nz(cols));
        set_winsize(self.master.as_raw_fd(), rows, cols);
    }

    pub fn write(&mut self, bytes: &[u8]) {
        if self.exited {
            return;
        }
        if self.scrolled > 0 {
            self.scroll(-(self.scrolled as isize));
        }
        let _ = self.master.write_all(bytes);
    }

    /// Scroll the history: positive goes back in time.
    pub fn scroll(&mut self, d: isize) {
        let want = (self.scrolled as isize + d).max(0) as usize;
        self.parser.screen_mut().set_scrollback(want);
        self.scrolled = self.parser.screen().scrollback();
    }

    pub fn paste(&mut self, text: &str) {
        let bracketed = self.parser.screen().bracketed_paste();
        let mut s = String::new();
        if bracketed {
            s.push_str("\x1b[200~");
        }
        s.push_str(&text.replace("\r\n", "\r").replace('\n', "\r"));
        if bracketed {
            s.push_str("\x1b[201~");
        }
        self.write(s.as_bytes());
    }

    /// Send a key; false when the key means nothing to a terminal.
    pub fn key(&mut self, k: KeyEvent) -> bool {
        match encode_key(k, self.parser.screen().application_cursor()) {
            Some(b) => {
                self.write(&b);
                true
            }
            None => false,
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The bytes a terminal sends for a key.
pub fn encode_key(k: KeyEvent, app_cursor: bool) -> Option<Vec<u8>> {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    let shift = k.modifiers.contains(KeyModifiers::SHIFT);
    // xterm modifier parameter: 1 + shift + 2 alt + 4 ctrl.
    let m = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    let csi = |code: &str, fin: char| -> Vec<u8> {
        if m > 1 { format!("\x1b[{code};{m}{fin}").into_bytes() } else { format!("\x1b[{code}{fin}").into_bytes() }
    };
    let arrow = |fin: char| -> Vec<u8> {
        if m > 1 {
            format!("\x1b[1;{m}{fin}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{fin}").into_bytes()
        } else {
            format!("\x1b[{fin}").into_bytes()
        }
    };
    let mut out = match k.code {
        KeyCode::Char(c) if ctrl => {
            let b = match c {
                'a'..='z' => c as u8 - b'a' + 1,
                'A'..='Z' => c as u8 - b'A' + 1,
                '@' | ' ' | '2' => 0,
                '[' | '3' => 27,
                '\\' | '4' => 28,
                ']' | '5' => 29,
                '^' | '6' => 30,
                '_' | '-' | '7' => 31,
                '?' | '8' => 127,
                _ => return None,
            };
            vec![b]
        }
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Backspace => vec![if ctrl { 0x08 } else { 0x7f }],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => arrow('A'),
        KeyCode::Down => arrow('B'),
        KeyCode::Right => arrow('C'),
        KeyCode::Left => arrow('D'),
        KeyCode::Home => arrow('H'),
        KeyCode::End => arrow('F'),
        KeyCode::PageUp => csi("5", '~'),
        KeyCode::PageDown => csi("6", '~'),
        KeyCode::Insert => csi("2", '~'),
        KeyCode::Delete => csi("3", '~'),
        KeyCode::F(n @ 1..=4) => {
            let c = [b'P', b'Q', b'R', b'S'][n as usize - 1] as char;
            if m > 1 { format!("\x1b[1;{m}{c}").into_bytes() } else { format!("\x1bO{c}").into_bytes() }
        }
        KeyCode::F(n @ 5..=12) => {
            let code = [15, 17, 18, 19, 20, 21, 23, 24][n as usize - 5];
            csi(&code.to_string(), '~')
        }
        _ => return None,
    };
    // Alt+key: ESC prefix (for plain characters and control bytes).
    if alt && matches!(k.code, KeyCode::Char(_) | KeyCode::Enter | KeyCode::Backspace) {
        out.insert(0, 0x1b);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, m)
    }

    #[test]
    fn keys() {
        let n = KeyModifiers::NONE;
        assert_eq!(encode_key(k(KeyCode::Char('a'), n), false).unwrap(), b"a");
        assert_eq!(encode_key(k(KeyCode::Char('c'), KeyModifiers::CONTROL), false).unwrap(), [3]);
        assert_eq!(encode_key(k(KeyCode::Char('b'), KeyModifiers::ALT), false).unwrap(), b"\x1bb");
        assert_eq!(encode_key(k(KeyCode::Up, n), false).unwrap(), b"\x1b[A");
        assert_eq!(encode_key(k(KeyCode::Up, n), true).unwrap(), b"\x1bOA");
        assert_eq!(encode_key(k(KeyCode::Right, KeyModifiers::CONTROL), false).unwrap(), b"\x1b[1;5C");
        assert_eq!(encode_key(k(KeyCode::Delete, n), false).unwrap(), b"\x1b[3~");
        assert_eq!(encode_key(k(KeyCode::Enter, n), false).unwrap(), b"\r");
    }

    #[test]
    fn shell_runs_in_a_pty() {
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = std::env::temp_dir();
        let mut t = Terminal::spawn(&dir, 10, 40, move |c| {
            let _ = tx.send(c);
        })
        .unwrap();
        t.write(b"echo revisor-$((6*7))\r");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Ok(Some(b)) = rx.recv_timeout(std::time::Duration::from_millis(100)) {
                t.feed(&b);
            }
            if t.parser.screen().contents().contains("revisor-42") {
                return;
            }
        }
        panic!("no output: {:?}", t.parser.screen().contents());
    }
}
