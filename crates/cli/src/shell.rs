//! `rhizome shell [--root] [-c COMMAND]`: the daemon's terminal (advanced tier, docs/TERMINAL.md).
//!
//! Interactive (no `-c`, stdin is a console): the local console goes into raw VT mode (Windows:
//! `ENABLE_VIRTUAL_TERMINAL_INPUT` / `_PROCESSING`; unix: cfmakeraw), every key is forwarded
//! as the bytes the console produces (so Ctrl-C reaches the device as 0x03 and the remote pty
//! turns it into SIGINT), window size changes are sent as resizes, and `~.` at the start of a
//! line disconnects (`~~` sends one `~`), like ssh.
//!
//! Non-interactive (`-c`): pipes on the device by default (stdout and stderr merged), local
//! stdin forwarded when it is not a console, and the remote exit code becomes ours (128+N for
//! a signal). `-t` forces a pty for a command; `-T` turns it off for an interactive shell.

use std::io::{self, Read};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::terminal::{self, ClientEvent, TerminalReader, TerminalWriter};
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1;

use crate::{connect, Cli};

#[derive(clap::Args, Debug, Clone, Default)]
pub struct ShellArgs {
    /// Root shell (capability terminal.root) instead of uid 2000 (shell).
    #[arg(long)]
    pub root: bool,
    /// Run this command with `sh -c` and exit with its exit code.
    #[arg(short = 'c', value_name = "COMMAND")]
    pub command: Option<String>,
    /// Allocate a pty even for a command (-c).
    #[arg(short = 't', long = "tty", conflicts_with = "no_tty")]
    pub tty: bool,
    /// No pty, even for an interactive shell (pipes; stdout and stderr merged).
    #[arg(short = 'T', long = "no-tty")]
    pub no_tty: bool,
}

/// Whether the device side gets a pty.
pub fn wants_pty(a: &ShellArgs, stdin_is_console: bool) -> bool {
    if a.no_tty {
        return false;
    }
    a.tty || (a.command.is_none() && stdin_is_console)
}

/// Our exit code for the remote exit: its code, or 128+N for signal N (like a shell).
pub fn exit_code(e: &v1::TerminalExit) -> i32 {
    if e.signal != 0 {
        128 + e.signal as i32
    } else {
        e.exit_code
    }
}

/// The ssh-style local escape: `~.` at the start of a line disconnects, `~~` sends `~`.
#[derive(Debug, Clone)]
pub struct Escape {
    line_start: bool,
    tilde: bool,
}

impl Default for Escape {
    fn default() -> Self {
        Self { line_start: true, tilde: false }
    }
}

impl Escape {
    /// Filters typed bytes: returns what to send, and whether the user asked to disconnect.
    pub fn feed(&mut self, input: &[u8]) -> (Vec<u8>, bool) {
        let mut out = Vec::with_capacity(input.len() + 1);
        for &b in input {
            if self.tilde {
                self.tilde = false;
                match b {
                    b'.' => return (out, true),
                    b'~' => {
                        out.push(b'~');
                        self.line_start = false;
                        continue;
                    }
                    _ => out.push(b'~'),
                }
            } else if self.line_start && b == b'~' {
                self.tilde = true;
                continue;
            }
            out.push(b);
            self.line_start = b == b'\r' || b == b'\n';
        }
        (out, false)
    }
}

/// Incremental UTF-8 decoding for the Windows console: incomplete sequences wait for the next
/// chunk, invalid bytes become U+FFFD (the console API takes text, not bytes).
#[derive(Debug, Default)]
#[cfg_attr(unix, allow(dead_code))] // used by the Windows console only (and tests)
pub struct Utf8Lossy {
    pending: Vec<u8>,
}

#[cfg_attr(unix, allow(dead_code))]
impl Utf8Lossy {
    pub fn push(&mut self, data: &[u8]) -> String {
        self.pending.extend_from_slice(data);
        let mut out = String::new();
        let mut rest: &[u8] = &self.pending;
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.push_str(s);
                    rest = &[];
                    break;
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    out.push_str(std::str::from_utf8(&rest[..good]).expect("validated"));
                    match e.error_len() {
                        Some(n) => {
                            out.push('\u{FFFD}');
                            rest = &rest[good + n..];
                        }
                        None => {
                            rest = &rest[good..]; // incomplete: keep for the next chunk
                            break;
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        out
    }
}

type SharedWriter = Arc<Mutex<TerminalWriter<TcpStream>>>;

/// terminal.enabled / terminal.root as written in the daemon's config file (`settings.get`);
/// empty when the daemon cannot tell (older daemon, no config file).
fn config_values(client: &mut rhizome_core::client::Client<TcpStream>, log: &dyn OperationLog) -> Vec<(String, String)> {
    match client.call("settings.get", Some(v1::request::Body::SettingsGet(v1::SettingsGetRequest {})), log) {
        Ok(v1::response::Result::Settings(l)) => l.settings.into_iter().map(|e| (e.key, e.value)).collect(),
        _ => Vec::new(),
    }
}

/// What to tell someone whose terminal is switched off: only the steps still missing.
pub struct TerminalHelp {
    pub root: bool,
    /// (key, value in the config file) from settings.get.
    pub config: Vec<(String, String)>,
    /// The daemon has daemon.restart (v0.12+); otherwise a reboot applies the config.
    pub can_restart: bool,
    /// The daemon applies settings when saved (v0.13+, it has settings.reload): no restart.
    pub live: bool,
    /// ` --device X` when the user gave one.
    pub device: String,
}

impl TerminalHelp {
    fn keys(&self) -> Vec<&'static str> {
        if self.root {
            vec!["terminal.enabled", "terminal.root"]
        } else {
            vec!["terminal.enabled"]
        }
    }
    /// The settings still off in the config file.
    pub fn to_set(&self) -> Vec<&'static str> {
        self.keys().into_iter().filter(|k| !self.config.iter().any(|(key, v)| key == k && v == "true")).collect()
    }
    fn apply(&self) -> String {
        if self.live {
            format!("rhizome settings reload{}", self.device)
        } else if self.can_restart {
            format!("rhizome daemon restart{}", self.device)
        } else {
            "reboot the phone (this module is older than v0.12, which adds `rhizome daemon restart`)".into()
        }
    }
    pub fn text(&self) -> String {
        let what = if self.root { "The root terminal" } else { "The terminal" };
        let set = self.to_set();
        let mut t = if set.is_empty() && self.live {
            format!("{what} is switched on in the daemon's config file, but the daemon has not applied it yet.\n\n")
        } else if set.is_empty() {
            format!("{what} is switched on in the daemon's config, but the daemon has not restarted since.\n\n")
        } else {
            format!("{what} is turned off on this phone (it is off by default).\n\n")
        };
        if set.is_empty() {
            t += "Apply it:\n";
        } else {
            t += "Turn it on:\n";
            for k in &set {
                t += &format!("  rhizome settings set {k} true --confirm{}\n", self.device);
            }
        }
        if self.live && !set.is_empty() {
            // Applied as soon as it is saved.
        } else if self.live || self.can_restart {
            t += &format!("  {}\n", self.apply());
        } else {
            t += &format!("then {}.\n", self.apply());
        }
        t += "\nThen run this command again. In the manager app the same switches are in More › Settings.";
        if self.root {
            t += "\nThe root terminal is full root access to the phone (docs/TERMINAL.md).";
        }
        t
    }
    pub fn one_line(&self) -> String {
        let set: Vec<_> = self.to_set().iter().map(|k| format!("`rhizome settings set {k} true --confirm`")).collect();
        let what = if self.root { "the root terminal" } else { "the terminal" };
        if set.is_empty() && self.live {
            format!("{what} is on in the config file but not applied yet: {}", self.apply())
        } else if set.is_empty() {
            format!("{what} is on in the config but the daemon has not restarted since: {}", self.apply())
        } else if self.live {
            format!("{what} is off (default): run {} (applies at once)", set.join(" and "))
        } else {
            format!("{what} is off (default): run {}, then {}", set.join(" and "), self.apply())
        }
    }
}

/// An open terminal session: where `rhizome shell` and the desktop app's terminal both start.
/// The connection belongs to the terminal: read it with [`TerminalReader`] and write it with
/// [`TerminalWriter`] over `try_clone`s of [`Session::stream`].
pub struct Session {
    pub serial: String,
    /// The request id of `terminal.open*`.
    pub id: String,
    /// `terminal.open` or `terminal.open.root`.
    pub op: &'static str,
    pub info: v1::TerminalOpenInfo,
    client: rhizome_core::client::Client<TcpStream>,
}

impl Session {
    pub fn stream(&self) -> &TcpStream {
        self.client.stream()
    }
}

/// What [`open`] found.
pub enum Opened {
    Session(Box<Session>),
    /// The terminal is switched off (text mode; with `--json` this is an error instead).
    Off(TerminalHelp),
}

/// Connects, checks that the daemon granted the terminal and opens it. With `--json` a
/// switched-off terminal is a CAPABILITY_UNAVAILABLE error carrying [`TerminalHelp::one_line`].
#[allow(clippy::too_many_arguments)]
pub fn open(cli: &Cli, adb: &AdbServer, root: bool, command: Option<&str>, pty: bool, size: (u16, u16), term: &str, timeout: Duration, log: &dyn OperationLog) -> Result<Opened, ApiError> {
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let cap = if root { "terminal.root" } else { "terminal" };
    let op = terminal::operation(root);
    // device.read too: when the terminal is off, settings.get tells which switches are missing.
    let mut client = connect(cli, adb, &dev.serial, &[cap, "device.read"], timeout)?;
    if !client.hello().granted_capabilities.iter().any(|c| c == cap) {
        let detected = client.hello().capabilities.iter().any(|c| c == cap);
        if detected {
            return Err(ApiError::new(ErrorCode::PermissionDenied, op, format!("the daemon did not grant {cap} to this session")).capability(cap));
        }
        // Whether this daemon has daemon.restart (v0.12+) / settings.reload (v0.13+, settings
        // apply when saved): its registry lists them under grants.manage.
        let ops: Vec<String> = client.describe(log).map(|l| l.capabilities.into_iter().flat_map(|c| c.operations).collect()).unwrap_or_default();
        let can_restart = ops.iter().any(|o| o == "daemon.restart");
        let live = ops.iter().any(|o| o == "settings.reload");
        let config = config_values(&mut client, log);
        let help = TerminalHelp { root, config, can_restart, live, device: crate::settings::device_flag(cli) };
        if cli.json {
            return Err(ApiError::new(ErrorCode::CapabilityUnavailable, op, help.one_line()).capability(cap));
        }
        return Ok(Opened::Off(help));
    }
    let (id, info) = client.open_terminal(root, terminal::open_body(command, pty, size.0, size.1, term), log)?;
    Ok(Opened::Session(Box::new(Session { serial: dev.serial.clone(), id, op, info, client })))
}

pub fn run(cli: &Cli, adb: &AdbServer, a: &ShellArgs, timeout: Duration, log: &dyn OperationLog) -> Result<i32, ApiError> {
    let stdin_console = console::stdin_is_console();
    let pty = wants_pty(a, stdin_console);
    let (rows, cols) = console::size().unwrap_or((terminal::DEFAULT_ROWS, terminal::DEFAULT_COLS));
    let term = std::env::var("TERM").ok().filter(|t| terminal::valid_term(t) && !t.is_empty() && t != "dumb").unwrap_or_else(|| terminal::DEFAULT_TERM.into());
    let s = match open(cli, adb, a.root, a.command.as_deref(), pty, (rows, cols), &term, timeout, log)? {
        Opened::Session(s) => s,
        Opened::Off(help) => {
            eprintln!("{}", help.text());
            return Ok(1);
        }
    };
    let (id, op, info) = (&s.id, s.op, &s.info);
    let tcp = s.stream();
    let transport = |e: io::Error| ApiError::new(ErrorCode::Transport, op, e.to_string());
    // The terminal has its own idle timeout on the device; no local read timeout.
    tcp.set_read_timeout(None).map_err(transport)?;
    let reader_stream = tcp.try_clone().map_err(transport)?;
    let writer = Arc::new(Mutex::new(TerminalWriter::new(tcp.try_clone().map_err(transport)?, id, op)));

    if !cli.json && stdin_console {
        if info.uid == 0 {
            eprintln!("rhizome: ROOT shell on {} (full control of the device). Disconnect: ~. at line start", s.serial);
        } else if pty {
            eprintln!("rhizome: shell (uid {}, {}) on {}. Disconnect: ~. at line start", info.uid, if info.selinux_context.is_empty() { "-" } else { &info.selinux_context }, s.serial);
        }
        if !info.note.is_empty() {
            eprintln!("rhizome: note: {}", info.note);
        }
    }

    let raw = if pty && stdin_console { Some(console::RawMode::enable().map_err(transport)?) } else { None };
    let done = Arc::new(AtomicBool::new(false));
    let disconnected = Arc::new(AtomicBool::new(false));

    // Input: console (raw), piped stdin, or nothing.
    {
        let (w, done, disc) = (writer.clone(), done.clone(), disconnected.clone());
        let interactive = raw.is_some();
        let forward_stdin = !stdin_console;
        if !interactive && !forward_stdin {
            // A command with a console stdin: the command gets no input (like adb exec).
            let _ = w.lock().unwrap_or_else(|p| p.into_inner()).stdin_eof();
        } else {
            std::thread::spawn(move || {
                if interactive {
                    console_input(&w, &done, &disc, (rows, cols));
                } else {
                    piped_input(&w, &done, pty);
                }
            });
        }
    }

    let result = output_loop(reader_stream, id, op, &writer, &done);
    done.store(true, Ordering::SeqCst);
    drop(raw); // restore the console before printing anything
    if disconnected.load(Ordering::SeqCst) {
        if !cli.json {
            eprintln!("\r\nrhizome: disconnected");
        }
        return Ok(255);
    }
    match result {
        Ok(exit) => {
            if !cli.json && exit.reason != "exited" && exit.reason != "signaled" {
                eprintln!("\r\nrhizome: session ended: {}", exit.reason);
            }
            Ok(exit_code(&exit))
        }
        Err(e) => Err(e),
    }
}

/// Writes output until the exit, then acknowledges it with `close`.
fn output_loop(stream: TcpStream, id: &str, op: &str, w: &SharedWriter, done: &AtomicBool) -> Result<v1::TerminalExit, ApiError> {
    let mut r = TerminalReader::new(stream, id, op);
    let mut out = console::Output::new();
    loop {
        match r.next_event() {
            Ok(ClientEvent::Output(d)) => out.write(&d),
            Ok(ClientEvent::Exit(e)) => {
                let _ = w.lock().unwrap_or_else(|p| p.into_inner()).close();
                return Ok(e);
            }
            Err(e) if done.load(Ordering::SeqCst) => return Err(ApiError::new(ErrorCode::Transport, op, format!("disconnected ({})", e.reason))),
            Err(e) => return Err(e),
        }
    }
}

fn console_input(w: &SharedWriter, done: &AtomicBool, disconnected: &AtomicBool, mut size: (u16, u16)) {
    let mut esc = Escape::default();
    let mut input = console::Input::new();
    while !done.load(Ordering::SeqCst) {
        let bytes = match input.read(Duration::from_millis(250)) {
            Ok(b) => b,
            Err(_) => break,
        };
        if let Some(now) = console::size() {
            if now != size {
                size = now;
                if w.lock().unwrap_or_else(|p| p.into_inner()).resize(now.0, now.1).is_err() {
                    break;
                }
            }
        }
        if bytes.is_empty() {
            continue;
        }
        let (send, quit) = esc.feed(&bytes);
        let mut g = w.lock().unwrap_or_else(|p| p.into_inner());
        if !send.is_empty() && g.stdin(&send).is_err() {
            break;
        }
        if quit {
            disconnected.store(true, Ordering::SeqCst);
            let _ = g.close();
            break;
        }
    }
}

fn piped_input(w: &SharedWriter, done: &AtomicBool, pty: bool) {
    let mut stdin = io::stdin().lock();
    let mut buf = vec![0u8; 32 * 1024];
    loop {
        if done.load(Ordering::SeqCst) {
            return;
        }
        match stdin.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if w.lock().unwrap_or_else(|p| p.into_inner()).stdin(&buf[..n]).is_err() {
                    return;
                }
            }
        }
    }
    let mut g = w.lock().unwrap_or_else(|p| p.into_inner());
    // With a pty, EOF is ^D at the start of a line (the remote line discipline decides).
    let _ = if pty { g.stdin(b"\x04") } else { g.stdin_eof() };
}

#[cfg(windows)]
mod console {
    use std::io::{self, Write};
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetConsoleOutputCP, GetConsoleScreenBufferInfo, GetStdHandle, ReadConsoleInputW, SetConsoleMode, SetConsoleOutputCP, CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO,
        DISABLE_NEWLINE_AUTO_RETURN, ENABLE_EXTENDED_FLAGS, ENABLE_INSERT_MODE, ENABLE_PROCESSED_OUTPUT, ENABLE_QUICK_EDIT_MODE, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        ENABLE_WINDOW_INPUT, INPUT_RECORD, KEY_EVENT, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    use super::Utf8Lossy;

    fn handle(which: u32) -> Option<HANDLE> {
        // SAFETY: plain Win32 call.
        let h = unsafe { GetStdHandle(which) };
        (!h.is_null() && h != INVALID_HANDLE_VALUE).then_some(h)
    }

    fn mode(h: HANDLE) -> Option<CONSOLE_MODE> {
        let mut m: CONSOLE_MODE = 0;
        // SAFETY: valid handle and out pointer.
        (unsafe { GetConsoleMode(h, &mut m) } != 0).then_some(m)
    }

    pub fn stdin_is_console() -> bool {
        handle(STD_INPUT_HANDLE).and_then(mode).is_some()
    }

    fn stdout_is_console() -> bool {
        handle(STD_OUTPUT_HANDLE).and_then(mode).is_some()
    }

    /// Visible window (rows, cols) of the console, if stdout is one.
    pub fn size() -> Option<(u16, u16)> {
        let h = handle(STD_OUTPUT_HANDLE)?;
        // SAFETY: zeroed POD out-struct.
        let mut i: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        if unsafe { GetConsoleScreenBufferInfo(h, &mut i) } == 0 {
            return None;
        }
        let rows = (i.srWindow.Bottom - i.srWindow.Top + 1).max(1) as u16;
        let cols = (i.srWindow.Right - i.srWindow.Left + 1).max(1) as u16;
        Some((rows, cols))
    }

    /// Raw VT input + VT output processing; restored on drop.
    pub struct RawMode {
        input: Option<(HANDLE, CONSOLE_MODE)>,
        output: Option<(HANDLE, CONSOLE_MODE)>,
        cp: u32,
    }

    impl RawMode {
        pub fn enable() -> io::Result<Self> {
            let mut r = RawMode { input: None, output: None, cp: unsafe { GetConsoleOutputCP() } };
            if let Some(h) = handle(STD_INPUT_HANDLE) {
                if let Some(old) = mode(h) {
                    let new = ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_WINDOW_INPUT | (old & (ENABLE_EXTENDED_FLAGS | ENABLE_QUICK_EDIT_MODE | ENABLE_INSERT_MODE));
                    // SAFETY: valid console handle.
                    if unsafe { SetConsoleMode(h, new) } == 0 {
                        return Err(io::Error::last_os_error());
                    }
                    r.input = Some((h, old));
                }
            }
            if let Some(h) = handle(STD_OUTPUT_HANDLE) {
                if let Some(old) = mode(h) {
                    // SAFETY: valid console handle.
                    unsafe { SetConsoleMode(h, old | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN) };
                    r.output = Some((h, old));
                }
            }
            // SAFETY: plain Win32 call.
            unsafe { SetConsoleOutputCP(65001) };
            Ok(r)
        }
    }

    impl Drop for RawMode {
        fn drop(&mut self) {
            // SAFETY: restoring the modes saved from the same handles.
            unsafe {
                if let Some((h, m)) = self.input {
                    SetConsoleMode(h, m);
                }
                if let Some((h, m)) = self.output {
                    SetConsoleMode(h, m);
                }
                SetConsoleOutputCP(self.cp);
            }
        }
    }

    /// Console input in VT mode: key events carry the VT sequences as characters.
    pub struct Input {
        high: Option<u16>,
    }

    impl Input {
        pub fn new() -> Self {
            Self { high: None }
        }

        /// Bytes typed within `wait` (empty = nothing; also after window/focus events).
        pub fn read(&mut self, wait: Duration) -> io::Result<Vec<u8>> {
            let h = handle(STD_INPUT_HANDLE).ok_or_else(|| io::Error::other("no console input"))?;
            // SAFETY: valid handle.
            if unsafe { WaitForSingleObject(h, wait.as_millis() as u32) } != WAIT_OBJECT_0 {
                return Ok(Vec::new());
            }
            let mut recs: [INPUT_RECORD; 128] = unsafe { std::mem::zeroed() };
            let mut n = 0u32;
            // SAFETY: buffer of 128 records.
            if unsafe { ReadConsoleInputW(h, recs.as_mut_ptr(), recs.len() as u32, &mut n) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut units: Vec<u16> = Vec::new();
            if let Some(hi) = self.high.take() {
                units.push(hi);
            }
            for r in &recs[..n as usize] {
                if r.EventType as u32 != KEY_EVENT {
                    continue;
                }
                // SAFETY: EventType says this is a key event.
                let k = unsafe { r.Event.KeyEvent };
                let c = unsafe { k.uChar.UnicodeChar };
                if k.bKeyDown == 0 || c == 0 {
                    continue;
                }
                for _ in 0..k.wRepeatCount.max(1) {
                    units.push(c);
                }
            }
            // A high surrogate at the end waits for its pair.
            if units.last().is_some_and(|u| (0xD800..0xDC00).contains(u)) {
                self.high = units.pop();
            }
            Ok(String::from_utf16_lossy(&units).into_bytes())
        }
    }

    /// Output to the console as text (VT processing on), or raw bytes when redirected.
    pub struct Output {
        console: bool,
        dec: Utf8Lossy,
    }

    impl Output {
        pub fn new() -> Self {
            Self { console: stdout_is_console(), dec: Utf8Lossy::default() }
        }
        pub fn write(&mut self, data: &[u8]) {
            let mut o = io::stdout().lock();
            if self.console {
                let s = self.dec.push(data);
                let _ = o.write_all(s.as_bytes());
            } else {
                let _ = o.write_all(data);
            }
            let _ = o.flush();
        }
    }
}

#[cfg(unix)]
mod console {
    use std::io::{self, Write};
    use std::time::Duration;

    pub fn stdin_is_console() -> bool {
        // SAFETY: plain libc call.
        unsafe { libc::isatty(0) == 1 }
    }

    pub fn size() -> Option<(u16, u16)> {
        // SAFETY: zeroed winsize out-struct.
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        let r = unsafe { libc::ioctl(1, libc::TIOCGWINSZ as _, &mut ws) };
        (r == 0 && ws.ws_row > 0 && ws.ws_col > 0).then_some((ws.ws_row, ws.ws_col))
    }

    pub struct RawMode {
        old: libc::termios,
    }

    impl RawMode {
        pub fn enable() -> io::Result<Self> {
            // SAFETY: termios calls on fd 0 with valid structs.
            unsafe {
                let mut t: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(0, &mut t) != 0 {
                    return Err(io::Error::last_os_error());
                }
                let old = t;
                libc::cfmakeraw(&mut t);
                if libc::tcsetattr(0, libc::TCSANOW, &t) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Self { old })
            }
        }
    }

    impl Drop for RawMode {
        fn drop(&mut self) {
            // SAFETY: restoring the saved attributes.
            unsafe { libc::tcsetattr(0, libc::TCSANOW, &self.old) };
        }
    }

    pub struct Input;

    impl Input {
        pub fn new() -> Self {
            Input
        }
        pub fn read(&mut self, wait: Duration) -> io::Result<Vec<u8>> {
            // select(2), not poll(2): macOS poll() does not support devices such as ttys
            // (the BUGS section of its man page); select() works on ttys on Linux and macOS.
            // A signal (SIGWINCH on a resize) interrupts it with EINTR: treated as a timeout,
            // after which the caller re-checks the window size.
            // SAFETY: fd 0 < FD_SETSIZE; zeroed fd_set and timeval are valid inputs.
            let r = unsafe {
                let mut set: libc::fd_set = std::mem::zeroed();
                libc::FD_ZERO(&mut set);
                libc::FD_SET(0, &mut set);
                let mut tv = libc::timeval { tv_sec: wait.as_secs() as _, tv_usec: wait.subsec_micros() as _ };
                libc::select(1, &mut set, std::ptr::null_mut(), std::ptr::null_mut(), &mut tv)
            };
            if r <= 0 {
                return Ok(Vec::new());
            }
            let mut buf = vec![0u8; 4096];
            // SAFETY: buf valid for its length.
            let n = unsafe { libc::read(0, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n < 0 && matches!(io::Error::last_os_error().kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) {
                return Ok(Vec::new());
            }
            if n <= 0 {
                return Err(io::Error::other("stdin closed"));
            }
            buf.truncate(n as usize);
            Ok(buf)
        }
    }

    pub struct Output;

    impl Output {
        pub fn new() -> Self {
            Output
        }
        pub fn write(&mut self, data: &[u8]) {
            let mut o = io::stdout().lock();
            let _ = o.write_all(data);
            let _ = o.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn help(root: bool, config: &[(&str, &str)], can_restart: bool) -> TerminalHelp {
        TerminalHelp { root, config: config.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), can_restart, live: false, device: " --device 127.0.0.1:15555".into() }
    }

    #[test]
    fn terminal_help_on_a_live_daemon_needs_no_restart() {
        let h = TerminalHelp { live: true, ..help(true, &[("terminal.enabled", "true"), ("terminal.root", "false")], true) };
        let t = h.text();
        assert!(t.contains("rhizome settings set terminal.root true --confirm --device 127.0.0.1:15555"), "{t}");
        assert!(!t.contains("restart") && !t.contains("reboot"), "{t}");
        assert!(h.one_line().contains("applies at once"));
        // On in the file but not applied (an invalid edit elsewhere, or no watcher): reload.
        let h = TerminalHelp { live: true, ..help(false, &[("terminal.enabled", "true")], true) };
        assert!(h.text().contains("rhizome settings reload --device 127.0.0.1:15555") && !h.text().contains("restart"), "{}", h.text());
    }

    #[test]
    fn terminal_help_lists_only_missing_steps() {
        let t = help(true, &[("terminal.enabled", "false"), ("terminal.root", "false")], true).text();
        assert!(t.starts_with("The root terminal is turned off"), "{t}");
        assert!(t.contains("rhizome settings set terminal.enabled true --confirm --device 127.0.0.1:15555"));
        assert!(t.contains("rhizome settings set terminal.root true --confirm --device 127.0.0.1:15555"));
        assert!(t.contains("rhizome daemon restart --device 127.0.0.1:15555"));

        // Shell only: terminal.root is not mentioned; enabled already set -> only the restart.
        let t = help(false, &[("terminal.enabled", "true")], true).text();
        assert!(!t.contains("settings set") && !t.contains("terminal.root") && t.contains("switched on in the daemon's config"), "{t}");

        // Old daemon: reboot instead of daemon restart; unknown config -> both keys.
        let h = help(true, &[], false);
        assert_eq!(h.to_set(), vec!["terminal.enabled", "terminal.root"]);
        assert!(h.text().contains("reboot the phone") && !h.text().contains("daemon restart --device"));
        assert!(h.one_line().contains("`rhizome settings set terminal.root true --confirm`"));
    }

    #[test]
    fn escape_sequence() {
        let mut e = Escape::default();
        assert_eq!(e.feed(b"ls\r"), (b"ls\r".to_vec(), false));
        assert_eq!(e.feed(b"~."), (vec![], true), "~. at line start disconnects");
        let mut e = Escape::default();
        assert_eq!(e.feed(b"a~."), (b"a~.".to_vec(), false), "not at line start");
        let mut e = Escape::default();
        assert_eq!(e.feed(b"~~x"), (b"~x".to_vec(), false), "~~ sends one ~");
        let mut e = Escape::default();
        assert_eq!(e.feed(b"~"), (vec![], false), "held");
        assert_eq!(e.feed(b"x"), (b"~x".to_vec(), false), "released with the next key");
        let mut e = Escape::default();
        assert_eq!(e.feed(b"echo\r~"), (b"echo\r".to_vec(), false));
        assert_eq!(e.feed(b"."), (vec![], true), "split across reads");
        let mut e = Escape::default();
        assert_eq!(e.feed(b"\x03~."), (b"\x03~.".to_vec(), false), "Ctrl-C is a byte, not a line start");
    }

    #[test]
    fn utf8_across_chunks_and_invalid_bytes() {
        let mut d = Utf8Lossy::default();
        let euro = "€".as_bytes(); // 3 bytes
        assert_eq!(d.push(&euro[..1]), "");
        assert_eq!(d.push(&euro[1..]), "€");
        assert_eq!(d.push(b"a\xffb"), "a\u{FFFD}b");
        assert_eq!(d.push(b"\x1b[31mred"), "\x1b[31mred");
        assert_eq!(d.push(&[0xF0, 0x9F]), "");
        assert_eq!(d.push(&[0x98, 0x80, b'!']), "😀!");
    }

    #[test]
    fn exit_codes_and_pty_choice() {
        assert_eq!(exit_code(&v1::TerminalExit { exit_code: 3, ..Default::default() }), 3);
        assert_eq!(exit_code(&v1::TerminalExit { exit_code: -1, signal: 9, ..Default::default() }), 137);
        let i = ShellArgs::default();
        assert!(wants_pty(&i, true) && !wants_pty(&i, false));
        let c = ShellArgs { command: Some("id".into()), ..Default::default() };
        assert!(!wants_pty(&c, true));
        assert!(wants_pty(&ShellArgs { tty: true, ..c.clone() }, false));
        assert!(!wants_pty(&ShellArgs { no_tty: true, ..i }, true));
    }
}
