//! The TERMINAL view: a shell in a pseudo-terminal, drawn from a vt100 screen.
//!
//! The shell starts in the active repository the first time the view shows.
//! A reader thread forwards its output to the UI loop, which feeds the vt100
//! parser; keys typed while the view has the focus go to the shell.

use std::io::Read;
use std::num::NonZeroU16;
use std::path::Path;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Text a program asked to copy (OSC 52), until the app takes it.
#[derive(Default)]
pub struct Clip(Option<String>);

impl vt100::Callbacks for Clip {
    fn copy_to_clipboard(&mut self, _: &mut vt100::Screen, ty: &[u8], data: &[u8]) {
        // Not the X11 primary selection ("p"). Reading the clipboard is never answered.
        if (ty.is_empty() || ty.contains(&b'c') || ty.contains(&b's')) && !data.is_empty() {
            self.0 = unbase64(data).map(|b| String::from_utf8_lossy(&b).into_owned());
        }
    }
}

fn unbase64(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for c in data.iter().take_while(|c| **c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// A place in the text of a terminal: line (0: the oldest of the history), column.
type Spot = (usize, u16);

pub struct Terminal {
    pub parser: vt100::Parser<Clip>,
    pty: pty::Pty,
    pub exited: bool,
    size: (u16, u16),
    /// Lines scrolled back into the history (0: following the output).
    pub scrolled: usize,
    /// Text selected with the mouse: where the drag started, and where it is.
    sel: Option<(Spot, Spot)>,
    /// Output that arrived during the drag: shown after it, so that the text
    /// being selected stays where it is.
    held: Option<Vec<u8>>,
}

/// Output of the shell, or None when it exited.
pub type Chunk = Option<Vec<u8>>;

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).expect("non-zero")
}

/// The shell the TERMINAL view (and "Open in Terminal") starts.
pub fn user_shell() -> String {
    pty::user_shell()
}

/// Short name of the shell for titles: "zsh", "pwsh".
pub fn shell_name() -> String {
    let s = user_shell();
    let p = Path::new(&s);
    p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or(s)
}

/// A program to run in the terminal instead of the user's shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub path: String,
    pub args: Vec<String>,
}

impl Terminal {
    /// Start `program` (the user's shell when None) in `dir`, `rows` x `cols`.
    /// `notify` receives its output.
    pub fn spawn(dir: &Path, rows: u16, cols: u16, program: Option<&Program>, notify: impl Fn(Chunk) + Send + 'static) -> Result<Terminal, String> {
        let (pty, mut reader) = pty::Pty::spawn(dir, rows.max(1), cols.max(1), program)?;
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
        Ok(Terminal { parser: vt100::Parser::new_with_callbacks(nz(rows), nz(cols), 2000, Clip::default()), pty, exited: false, size: (rows, cols), scrolled: 0, sel: None, held: None })
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if let Some(h) = &mut self.held {
            return h.extend_from_slice(bytes);
        }
        self.sel = None;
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
        self.sel = None;
        self.parser.screen_mut().set_size(nz(rows), nz(cols));
        self.pty.resize(rows, cols);
    }

    pub fn write(&mut self, bytes: &[u8]) {
        if self.exited {
            return;
        }
        self.sel = None;
        if self.scrolled > 0 {
            self.scroll(-(self.scrolled as isize));
        }
        self.pty.write(bytes);
    }

    /// Scroll the history: positive goes back in time.
    pub fn scroll(&mut self, d: isize) {
        let want = (self.scrolled as isize + d).max(0) as usize;
        self.parser.screen_mut().set_scrollback(want);
        self.scrolled = self.parser.screen().scrollback();
    }

    /// Text a program asked to copy since the last call.
    pub fn take_copied(&mut self) -> Option<String> {
        self.parser.callbacks_mut().0.take()
    }

    /// Start selecting at `col`, `row` of the screen; output waits until `select_end`.
    pub fn select_start(&mut self, col: u16, row: u16) {
        let at = (self.line_at(row), col);
        self.sel = Some((at, at));
        self.held.get_or_insert_default();
    }

    /// Drag the selection to `col`, `row`; above or below the screen scrolls.
    pub fn select_to(&mut self, col: i32, row: i32) {
        let (rows, cols) = (self.size.0 as i32, self.size.1 as i32);
        if row < 0 {
            self.scroll(1);
        } else if row >= rows {
            self.scroll(-1);
        }
        let at = (self.line_at(row.clamp(0, rows - 1) as u16), col.clamp(0, cols - 1) as u16);
        if let Some(s) = &mut self.sel {
            s.1 = at;
        }
    }

    pub fn selecting(&self) -> bool {
        self.held.is_some()
    }

    /// The drag is over: the selected text (None after a plain click).
    pub fn select_end(&mut self) -> Option<String> {
        let text = self.selected_text();
        if let Some(h) = self.held.take().filter(|h| !h.is_empty()) {
            self.feed(&h);
        }
        text
    }

    /// The cell at `row`, `col` of the screen is selected.
    pub fn is_selected(&self, row: u16, col: u16) -> bool {
        let at = (self.line_at(row), col);
        self.selected().is_some_and(|(a, b)| a <= at && at <= b)
    }

    fn line_at(&self, row: u16) -> usize {
        self.parser.screen().scrollback_len() - self.scrolled + row as usize
    }

    /// First and last cell selected.
    fn selected(&self) -> Option<(Spot, Spot)> {
        self.sel.filter(|(a, b)| a != b).map(|(a, b)| (a.min(b), a.max(b)))
    }

    fn selected_text(&mut self) -> Option<String> {
        let (a, b) = self.selected()?;
        let (cols, back) = (self.size.1, self.scrolled);
        let scr = self.parser.screen_mut();
        let len = scr.scrollback_len();
        let mut out = String::new();
        for line in a.0..=b.0 {
            // Bring the line on screen: history lines at the top.
            scr.set_scrollback(len.saturating_sub(line));
            let row = line.saturating_sub(len) as u16;
            let from = if line == a.0 { a.1 } else { 0 };
            let to = if line == b.0 { b.1 + 1 } else { cols };
            let text = scr.rows(from, to - from).nth(row as usize).unwrap_or_default();
            if line < b.0 && scr.row_wrapped(row) {
                // One long line of the program.
                out.push_str(&text);
            } else {
                out.push_str(text.trim_end());
                if line < b.0 {
                    out.push('\n');
                }
            }
        }
        scr.set_scrollback(back);
        Some(out).filter(|t| !t.is_empty())
    }

    /// A mouse event for a program that asked for the mouse (Claude Code does);
    /// false when it did not. `button`: 0 left, 64/65 wheel up/down. `col` and
    /// `row` count from 0 inside the screen.
    pub fn mouse(&mut self, button: u8, col: u16, row: u16, release: bool, motion: bool) -> bool {
        use vt100::{MouseProtocolEncoding as E, MouseProtocolMode as M};
        let scr = self.parser.screen();
        let mode = scr.mouse_protocol_mode();
        if mode == M::None {
            return false;
        }
        if (release && mode == M::Press) || (motion && !matches!(mode, M::ButtonMotion | M::AnyMotion)) {
            return true;
        }
        let b = button + if motion { 32 } else { 0 };
        let (cx, cy) = (col + 1, row + 1);
        let seq = match scr.mouse_protocol_encoding() {
            E::Sgr => format!("\x1b[<{b};{cx};{cy}{}", if release { 'm' } else { 'M' }).into_bytes(),
            _ if cx > 222 || cy > 222 => return true,
            _ => vec![0x1b, b'[', b'M', 32 + if release { 3 } else { b }, 32 + cx as u8, 32 + cy as u8],
        };
        self.write(&seq);
        true
    }

    /// The mouse wheel: to the program when it asked for the mouse, as arrow
    /// keys on the alternate screen (like other terminals), else the history.
    pub fn wheel(&mut self, up: bool, col: u16, row: u16, lines: usize) {
        if self.scrolled == 0 && self.mouse(if up { 64 } else { 65 }, col, row, false, false) {
            return;
        }
        if self.scrolled == 0 && self.parser.screen().alternate_screen() {
            let app = self.parser.screen().application_cursor();
            let k: &[u8] = match (up, app) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.write(&k.repeat(lines));
            return;
        }
        self.scroll(if up { lines as isize } else { -(lines as isize) });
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

#[cfg(unix)]
mod pty {
    use std::fs::File;
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    pub fn user_shell() -> String {
        std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into())
    }

    /// A shell running in a pseudo-terminal.
    pub struct Pty {
        master: File,
        child: Child,
    }

    fn winsize(rows: u16, cols: u16) -> libc::winsize {
        libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 }
    }

    impl Pty {
        /// Start the program (or the shell); returns the pty and a reader for its output.
        pub fn spawn(dir: &Path, rows: u16, cols: u16, program: Option<&super::Program>) -> Result<(Pty, File), String> {
            let (mut master, mut slave) = (0, 0);
            let mut ws = winsize(rows, cols);
            // SAFETY: openpty writes two fds; the null pointers mean "no name, default termios".
            // Mutable pointers fit both signatures (const on Linux, mut on macOS).
            let rc = unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &mut ws) };
            if rc != 0 {
                return Err(format!("could not open a pseudo-terminal: {}", std::io::Error::last_os_error()));
            }
            // Not inherited by later children: a program that kept another
            // session's master open would never see that session hang up, and
            // would outlive revisor.
            for fd in [master, slave] {
                // SAFETY: fd is open; F_SETFD only changes its flags.
                unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
            }
            // SAFETY: openpty succeeded, so both fds are open and owned by us.
            let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
            let shell = program.map(|p| p.path.clone()).unwrap_or_else(user_shell);
            let io = |fd: &OwnedFd| fd.try_clone().map(Stdio::from).map_err(|e| e.to_string());
            let mut cmd = Command::new(&shell);
            if let Some(p) = program {
                cmd.args(&p.args);
            }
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
            let reader = master.try_clone().map_err(|e| e.to_string())?;
            Ok((Pty { master, child }, reader))
        }

        pub fn resize(&mut self, rows: u16, cols: u16) {
            let ws = winsize(rows, cols);
            // SAFETY: the fd is our open pty master and ws a valid winsize.
            unsafe {
                libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws);
            }
        }

        pub fn write(&mut self, bytes: &[u8]) {
            let _ = self.master.write_all(bytes);
        }
    }

    impl Drop for Pty {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(windows)]
mod pty {
    //! ConPTY: the Windows pseudo console (Windows 10 1809 and later).
    use std::ffi::c_void;
    use std::fs::File;
    use std::io::Write;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use windows_sys::Win32::Foundation::{CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole};
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, INFINITE,
        InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
        STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
    };

    fn on_path(exe: &str) -> Option<PathBuf> {
        std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(exe)).find(|p| p.is_file())
    }

    /// $SHELL when it names a Windows program (Git Bash, nu…), else PowerShell 7,
    /// Windows PowerShell, then cmd.
    pub fn user_shell() -> String {
        if let Ok(s) = std::env::var("SHELL")
            && Path::new(&s).is_file()
        {
            return s;
        }
        for exe in ["pwsh.exe", "powershell.exe"] {
            if let Some(p) = on_path(exe) {
                return p.to_string_lossy().into_owned();
            }
        }
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
    }

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    fn coord(rows: u16, cols: u16) -> COORD {
        COORD { X: cols.min(i16::MAX as u16) as i16, Y: rows.min(i16::MAX as u16) as i16 }
    }

    fn last_err(what: &str) -> String {
        format!("{what}: {}", std::io::Error::last_os_error())
    }

    struct Console(HPCON);
    // SAFETY: an HPCON is a handle; ConPTY calls may come from any thread.
    unsafe impl Send for Console {}

    /// A shell attached to a pseudo console.
    pub struct Pty {
        input: File,
        /// Taken and closed by the waiter thread when the shell exits.
        console: Arc<Mutex<Option<Console>>>,
        process: OwnedHandle,
    }

    fn pipe() -> Result<(OwnedHandle, OwnedHandle), String> {
        let (mut r, mut w): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: CreatePipe writes two handles on success.
        if unsafe { CreatePipe(&mut r, &mut w, std::ptr::null(), 0) } == 0 {
            return Err(last_err("could not create a pipe"));
        }
        // SAFETY: both handles are open and owned by us now.
        Ok(unsafe { (OwnedHandle::from_raw_handle(r), OwnedHandle::from_raw_handle(w)) })
    }

    impl Pty {
        /// Start the program (or the shell); returns the pty and a reader for its output.
        pub fn spawn(dir: &Path, rows: u16, cols: u16, program: Option<&super::Program>) -> Result<(Pty, File), String> {
            let (in_read, in_write) = pipe()?;
            let (out_read, out_write) = pipe()?;
            let mut hpc: HPCON = 0;
            // SAFETY: the pipe handles are valid; the console duplicates them.
            let hr = unsafe { CreatePseudoConsole(coord(rows, cols), in_read.as_raw_handle(), out_write.as_raw_handle(), 0, &mut hpc) };
            if hr != 0 {
                return Err(format!("could not create a pseudo console (HRESULT {hr:#x}); Windows 10 1809 or later is needed"));
            }
            // The console holds its own copies of these ends.
            drop(in_read);
            drop(out_write);
            let console = Console(hpc);

            let line = match program {
                Some(p) => std::iter::once(&p.path).chain(&p.args).map(|a| quote_arg(a)).collect::<Vec<_>>().join(" "),
                None => shell_line(&user_shell()),
            };
            let process = match start(&line, dir, hpc) {
                Ok(p) => p,
                Err(e) => {
                    // SAFETY: hpc is open and nobody else holds it.
                    unsafe { ClosePseudoConsole(console.0) };
                    return Err(e);
                }
            };

            // When the shell exits, close the console so that the reader sees EOF.
            let console = Arc::new(Mutex::new(Some(console)));
            let mut waiter: HANDLE = std::ptr::null_mut();
            // SAFETY: duplicating our own process handle into our own process.
            let dup = unsafe { DuplicateHandle(GetCurrentProcess(), process.as_raw_handle(), GetCurrentProcess(), &mut waiter, 0, 0, DUPLICATE_SAME_ACCESS) };
            if dup != 0 {
                let waiter = SendHandle(waiter);
                let console = Arc::clone(&console);
                std::thread::spawn(move || {
                    let waiter = waiter;
                    // SAFETY: waiter is our own process handle, closed once here.
                    unsafe {
                        WaitForSingleObject(waiter.0, INFINITE);
                        CloseHandle(waiter.0);
                    }
                    if let Some(c) = console.lock().ok().and_then(|mut g| g.take()) {
                        // SAFETY: taken out of the mutex, so closed exactly once.
                        unsafe { ClosePseudoConsole(c.0) };
                    }
                });
            }
            Ok((Pty { input: File::from(in_write), console, process }, File::from(out_read)))
        }

        pub fn resize(&mut self, rows: u16, cols: u16) {
            if let Ok(g) = self.console.lock()
                && let Some(c) = g.as_ref()
            {
                // SAFETY: the console is open while it is in the mutex.
                unsafe { ResizePseudoConsole(c.0, coord(rows, cols)) };
            }
        }

        pub fn write(&mut self, bytes: &[u8]) {
            let _ = self.input.write_all(bytes);
        }
    }

    struct SendHandle(HANDLE);
    // SAFETY: a process handle may be waited on from any thread.
    unsafe impl Send for SendHandle {}

    /// Quote one argument for CreateProcess (the MSVC runtime's parsing rules).
    pub(super) fn quote_arg(a: &str) -> String {
        if !a.is_empty() && !a.contains([' ', '\t', '"']) {
            return a.to_string();
        }
        let mut out = String::from("\"");
        let mut slashes = 0;
        for c in a.chars() {
            match c {
                '\\' => slashes += 1,
                '"' => {
                    out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                    out.push('"');
                    slashes = 0;
                    continue;
                }
                _ => {}
            }
            if c != '\\' {
                out.extend(std::iter::repeat_n('\\', slashes));
                slashes = 0;
                out.push(c);
            }
        }
        out.extend(std::iter::repeat_n('\\', slashes * 2));
        out.push('"');
        out
    }

    /// Command line for the user's shell (PowerShell without its banner).
    fn shell_line(shell: &str) -> String {
        let quoted = if shell.starts_with('"') { shell.to_string() } else { format!("\"{shell}\"") };
        let stem = Path::new(shell).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        if matches!(stem.as_str(), "pwsh" | "powershell") { format!("{quoted} -NoLogo") } else { quoted }
    }

    /// CreateProcess the command `line` in `dir`, attached to the pseudo console `hpc`.
    fn start(line: &str, dir: &Path, hpc: HPCON) -> Result<OwnedHandle, String> {
        let mut size = 0usize;
        // SAFETY: the first call only reports the size of the attribute list.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
        let mut list_buf = vec![0u64; size.div_ceil(8).max(1)];
        let list = list_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        // SAFETY: list points to `size` writable, aligned bytes.
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) } == 0 {
            return Err(last_err("could not set up the pseudo console"));
        }
        struct List(LPPROC_THREAD_ATTRIBUTE_LIST);
        impl Drop for List {
            fn drop(&mut self) {
                // SAFETY: initialized above, deleted once.
                unsafe { DeleteProcThreadAttributeList(self.0) };
            }
        }
        let list = List(list);
        // SAFETY: PSEUDOCONSOLE takes the HPCON value itself as the attribute.
        let ok = unsafe {
            UpdateProcThreadAttribute(list.0, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, hpc as *const c_void, std::mem::size_of::<HPCON>(), std::ptr::null_mut(), std::ptr::null())
        };
        if ok == 0 {
            return Err(last_err("could not attach the pseudo console"));
        }
        // SAFETY: STARTUPINFOEXW is plain data; zero is its documented initial state.
        let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.lpAttributeList = list.0;
        // Do not hand our own (redirected) std handles to the shell.
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        let mut cmdline = wide(std::ffi::OsStr::new(line));
        let dir = wide(dir.as_os_str());
        // SAFETY: PROCESS_INFORMATION is plain data filled by CreateProcessW.
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: every pointer is valid for the call; the command line buffer is mutable.
        let ok = unsafe {
            CreateProcessW(
                std::ptr::null(),
                cmdline.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                std::ptr::null(),
                dir.as_ptr(),
                &si.StartupInfo,
                &mut pi,
            )
        };
        if ok == 0 {
            return Err(last_err(&format!("could not start {line}")));
        }
        // SAFETY: CreateProcessW returned two open handles that we own.
        unsafe { CloseHandle(pi.hThread) };
        Ok(unsafe { OwnedHandle::from_raw_handle(pi.hProcess) })
    }

    impl Drop for Pty {
        fn drop(&mut self) {
            // The waiter thread then closes the console.
            // SAFETY: our own open process handle.
            unsafe { TerminateProcess(self.process.as_raw_handle(), 1) };
        }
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
        let mut t = Terminal::spawn(&dir, 10, 40, None, move |c| {
            let _ = tx.send(c);
        })
        .unwrap();
        // Arithmetic, so the typed line itself cannot match.
        t.write(if cfg!(windows) { b"echo revisor-$(6*7)\r".as_slice() } else { b"echo revisor-$((6*7))\r".as_slice() });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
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

    #[test]
    fn select_and_copy() {
        let mut t = Terminal::spawn(&std::env::temp_dir(), 3, 10, None, |_| {}).unwrap();
        // Six lines on a screen of three; "0123456789abc" wraps at 10 columns.
        t.feed(b"one\r\ntwo  \r\n0123456789abc\r\nfour\r\nfive");
        // A click selects nothing.
        t.select_start(0, 0);
        assert_eq!(t.select_end(), None);
        // Backwards, and output waits meanwhile.
        t.select_start(2, 2);
        t.feed(b"\r\nsix");
        t.select_to(1, 1);
        assert!(t.is_selected(1, 1) && t.is_selected(1, 9) && t.is_selected(2, 2));
        assert!(!t.is_selected(1, 0) && !t.is_selected(2, 3));
        assert_eq!(t.select_end().as_deref(), Some("our\nfiv"));
        assert!(t.parser.screen().contents().contains("six") && !t.is_selected(1, 1));
        // Dragging above the screen reaches the history; wrapped lines stay one.
        t.select_start(9, 1);
        for _ in 0..9 {
            t.select_to(0, -1);
        }
        assert_eq!(t.select_end().as_deref(), Some("one\ntwo\n0123456789abc\nfour\nfive"));
        // Asked by the program itself.
        t.feed(b"\x1b]52;c;Y2lhbyE=\x07");
        assert_eq!(t.take_copied().as_deref(), Some("ciao!"));
        t.feed(b"\x1b]52;p;Y2lhbyE=\x07\x1b]52;c;?\x07");
        assert_eq!(t.take_copied(), None);
    }

    /// The real binary in a real pseudo terminal (ConPTY on Windows):
    ///
    ///   REVISOR_SMOKE_EXE=path/to/revisor REVISOR_SMOKE_DIR=workspace \
    ///   REVISOR_SMOKE_KEYS="SNAP DOWN ENTER SNAP" cargo test smoke -- --ignored --nocapture
    ///
    /// Keys: ENTER ESC TAB UP DOWN LEFT RIGHT F1 ALT-x CTRL-x, SNAP prints the screen, WAIT
    /// waits 2 s more, anything else is typed. The screen is printed at the end.
    #[test]
    #[ignore]
    fn smoke_real_binary() {
        let exe = std::env::var("REVISOR_SMOKE_EXE").expect("REVISOR_SMOKE_EXE");
        let dir = std::env::var("REVISOR_SMOKE_DIR").expect("REVISOR_SMOKE_DIR");
        let keys = std::env::var("REVISOR_SMOKE_KEYS").unwrap_or_default();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut t = Terminal::spawn(Path::new(&dir), 32, 120, None, move |c| {
            let _ = tx.send(c);
        })
        .unwrap();
        let pump = |t: &mut Terminal, ms: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while let Some(left) = end.checked_duration_since(std::time::Instant::now()) {
                match rx.recv_timeout(left) {
                    Ok(Some(b)) => t.feed(&b),
                    Ok(None) => t.exited = true,
                    Err(_) => {}
                }
            }
        };
        let snap = |t: &Terminal, label: &str| {
            println!("----- {label} -----");
            let (_, cols) = t.parser.screen().size();
            for line in t.parser.screen().rows(0, cols.into()) {
                println!("|{}", line.trim_end());
            }
        };
        pump(&mut t, 3000);
        let cmd = if cfg!(windows) { format!("& '{exe}' '{dir}'\r") } else { format!("'{exe}' '{dir}'\r") };
        t.write(cmd.as_bytes());
        pump(&mut t, 5000);
        for k in keys.split_whitespace() {
            let n = KeyModifiers::NONE;
            let ev = |c| Some(KeyEvent::new(c, n));
            let key = match k {
                "SNAP" => {
                    snap(&t, "SNAP");
                    continue;
                }
                "WAIT" => {
                    pump(&mut t, 2000);
                    continue;
                }
                "ENTER" => ev(KeyCode::Enter),
                "ESC" => ev(KeyCode::Esc),
                "TAB" => ev(KeyCode::Tab),
                "UP" => ev(KeyCode::Up),
                "DOWN" => ev(KeyCode::Down),
                "LEFT" => ev(KeyCode::Left),
                "RIGHT" => ev(KeyCode::Right),
                "F1" => ev(KeyCode::F(1)),
                _ if k.starts_with("ALT-") => Some(KeyEvent::new(KeyCode::Char(k[4..].chars().next().unwrap()), KeyModifiers::ALT)),
                _ if k.starts_with("CTRL-") => Some(KeyEvent::new(KeyCode::Char(k[5..].chars().next().unwrap()), KeyModifiers::CONTROL)),
                _ => None,
            };
            match key {
                Some(e) => {
                    t.key(e);
                }
                None => t.write(k.as_bytes()),
            }
            pump(&mut t, 1200);
        }
        snap(&t, "END");
    }
}
