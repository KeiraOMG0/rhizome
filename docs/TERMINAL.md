# Terminal (advanced tier)

A shell on the device through the daemon: `rhizome shell` on a computer, the Terminal screen of
Rhizome Desktop (xterm.js over the same `shell::open` session code, [DESKTOP](DESKTOP.md)),
More › Terminal in the manager. Two capabilities, both **dangerous**, both tier **advanced**, both **off unless the
daemon config enables them**, and neither can ever be granted to an ordinary app (the manager
gets them only through manager advanced mode, by name):

| Capability | Operation | Runs as |
|---|---|---|
| `terminal` | `terminal.open` | uid 2000 (`shell`) with the `adb shell` groups, SELinux domain `u:r:shell:s0` |
| `terminal.root` | `terminal.open.root` | uid 0 in the daemon's (root provider's) domain |

This is the only way to run a command of your choosing through Rhizome. Every other operation
is an enumerated, typed request (docs/SECURITY.md). The registry still has no general
`shell.exec`-style operation (`core::registry` test `no_general_command_execution`).

## Turning it on

From a computer (v0.13 module: applies at once, no restart):

```
rhizome settings set terminal.enabled true --confirm
rhizome settings set terminal.root true --confirm   # only for the root shell
```

Or in the manager: More › Settings, switch them on. A v0.12 module applies settings only when
its daemon restarts (`--restart`, or **Restart daemon now**); a v0.11 module has no restart:
reboot instead. `rhizome shell` explains which of these steps are still missing when the
terminal is off. A hand edit of the file applies by itself too (or `rhizome settings reload`;
[SETTINGS](SETTINGS.md#applying-changes)). The keys, as written in `/data/adb/rhizome/config`:

```
terminal.enabled = true        # offers `terminal` (uid 2000)
terminal.root = true           # also offers `terminal.root` (needs terminal.enabled)
terminal.max_sessions = 4      # concurrent sessions, 1..16
terminal.idle_timeout = 3600   # seconds without input or output; 0 = never, max 7 days
```

Without these lines nothing changes: the capabilities are not detected, `rhizome
capabilities` lists them as unavailable with the reason (`advanced tier, off by default: set
terminal.enabled = true ...`), and the operations answer `CAPABILITY_UNAVAILABLE`. They are
also only detected when the daemon runs as root (it needs root to change uid). An invalid
value at start falls back to the default (off), like every config key; an invalid hand edit
while the daemon runs keeps the running value.

**Switching off closes sessions.** Turning `terminal.enabled` off (or `terminal.root`) while the
daemon runs closes every open session of that level at once (HUP, then KILL after 1 s); the
client gets the usual `TerminalExit` with the reason `closed: terminal.enabled was switched off`
(or `terminal.root`), and daemon.log has `audit terminal.close ... reason=...`. Lowering
`terminal.max_sessions` closes nothing but refuses new sessions until enough have ended; a new
`terminal.idle_timeout` applies to sessions opened afterwards.

## Who may use it

| Peer | `terminal` / `terminal.root` |
|---|---|
| host CLI over adb (adbd), root | yes, when enabled and named in `Hello` |
| uid 2000 that is not adbd (adb shell, Shizuku) | no (`device.read` only) |
| the manager app | only while **manager advanced mode** is on and lists `terminal` / `terminal.root` **by name** (`rhizome manager advanced on --caps terminal`, or More › Advanced mode); "all" leaves them out; and still only when enabled in the config |
| any other app | no: `is_app_grantable()` is false; `grants.set` / `rhizome grant` refuse them |

Like every dangerous capability, it is never granted by an empty request: the client names
it in `Hello` (`rhizome shell` asks for exactly the one it needs).

So on a stock install the manager's Terminal screen ends in the standard refusal ("The daemon
does not give the manager app the dangerous capability ...") with **Copy command**
(`rhizome shell` / `rhizome shell --root`) and, when the terminal is enabled in the config,
**Turn on advanced mode**. Once the owner ticks `terminal` (or `terminal.root`) in More ›
Advanced mode (device credential required, like every advanced-mode change), the screen
connects. The terminal entries are never ticked by default and are not part of "all"
(`core::advanced::default_list`): they must be chosen one by one.

## CLI

```
rhizome shell                  # interactive uid 2000 shell (pty)
rhizome shell --root           # interactive root shell
rhizome shell -c 'id; exit 3'  # one command on pipes, exits 3
rhizome shell -t -c top        # a command on a pty
echo hi | rhizome shell -c cat # local stdin is forwarded when it is not a console
```

* Interactive mode puts the local console in raw mode: on Windows,
  `ENABLE_VIRTUAL_TERMINAL_INPUT` + `ENABLE_WINDOW_INPUT` on stdin, `ENABLE_VIRTUAL_TERMINAL_PROCESSING`
  and code page 65001 on stdout (restored on exit); on Linux/macOS, `cfmakeraw`.
* Every key goes to the device as the bytes the console produces. **Ctrl-C is the byte 0x03**:
  the remote pty turns it into SIGINT for the foreground job; it does not end `rhizome`.
* The window size is sent at open and whenever it changes (polled every 250 ms).
* **`~.` at the start of a line disconnects** (the device kills the shell's process group);
  `~~` types one `~`. As in ssh.
* `-c` runs `sh -c COMMAND` on pipes (stdout and stderr merged, no pty), and `rhizome` exits with
  the remote exit code, or 128+N when the command died of signal N. With a console as stdin the
  command gets no input (stdin is closed at once); otherwise local stdin is forwarded, then EOF.
  `-t` forces a pty for a command; `-T` gives an interactive shell without a pty.
* A warning is printed for root, and the session's note when the uid-2000 shell did not get the
  adb shell SELinux domain (see below).

## Manager (More › Terminal)

Shell / Root selector (root asks for confirmation and shows a red warning banner the whole
time), Connect / Disconnect, a monospace terminal view, and an extra keys row: Esc, Tab, Ctrl
(applies to the next key), arrows (application cursor mode aware), ^C, ^D, `|`, `~`, `/`, `-`.
The soft keyboard sends text without suggestions; hardware keyboards work (Ctrl+letter, arrows,
Home/End, PgUp/PgDn, Del). Rotation and the keyboard resize the view (`adjustResize`), which
sends a resize. Drag vertically to scroll back (2000 lines; not on the alternate screen). The
session keeps running while other screens are shown and ends when the activity is destroyed.

The emulator (`android/apps/manager/src/dev/rhizome/manager/term/VtScreen.java`, pure Java,
host-tested) implements a compact VT100/xterm subset: UTF-8; C0 controls; ESC 7 8 D E M H c;
CSI cursor movement, CUP, ED/EL (erasing with the current background), IL/DL, ICH/DCH/ECH,
SU/SD, DECSTBM scroll region, SGR (bold, underline, reverse, 16/256 colors, true color mapped
to the 256-color cube), DECSC/DECRC, DSR 6 and DA answers, modes ?1 (application cursor
keys), ?7 (autowrap), ?25 (cursor), ?47/?1047/?1049 (alternate screen), 4 (insert); xterm's
deferred wrap; OSC and charset designations are skipped. Not supported: double-width and
combining characters, mouse reporting, line-drawing character sets.

## How a session is started (daemon)

`android/daemon/src/terminal.rs`. No `su`, `run-as` or other wrapper: std `Command` (fork +
exec) with a `pre_exec` hook that only makes async-signal-safe syscalls on data prepared before
the fork.

1. **Terminal**: `posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC)`, `grantpt`, `unlockpt`,
   `ptsname_r`, the slave opened and sized with `TIOCSWINSZ`. Non-interactive commands get
   `pipe2(O_CLOEXEC)` pipes instead (stdout and stderr share one).
2. **Session**: `setsid()`, then `TIOCSCTTY` on the pty slave (stdin), so the shell is a session
   and process-group leader with a controlling terminal: job control and ^C work.
3. **uid 2000 only**, in this order:
   * write `u:r:shell:s0` to `/proc/self/attr/exec` (the domain for the coming exec);
   * drop every capability from the bounding set except CAP_SETGID, CAP_SETUID and CAP_SYS_NICE,
     like adbd does for `adb shell`;
   * `setgroups` to adbd's groups for `adb shell`: AID_ADB 1011, LOG 1007, INPUT 1004, INET 3003,
     NET_BT_ADMIN 3002, NET_BT 3001, SDCARD_R 1028, SDCARD_RW 1015, NET_BW_STATS 3006, READPROC
     3009, UHID 3011, EXT_DATA_RW 1078, EXT_OBB_RW 1079, READTRACEFS 3012;
   * `setresgid(2000)`, `setresuid(2000)` (a non-root uid keeps no effective capabilities).
4. **exec** `/system/bin/sh -` (interactive, the same argv adbd uses) or `/system/bin/sh -c CMD`.
5. **Environment** built from scratch, never the daemon's own: the Android runtime variables
   init sets for every service (`ANDROID_ROOT`, `ANDROID_DATA`, `BOOTCLASSPATH`, ...), `PATH`
   (init's default; root sessions put the root provider's tool directory in front when it
   exists: `/data/adb/ksu/bin`, `/data/adb/ap/bin`, `/data/adb/magisk`), `HOME` (`/data/local/tmp`
   for uid 2000, `<state dir>/home` for root), `TMPDIR=/data/local/tmp`, `USER`/`LOGNAME`
   (`shell`/`root`), `SHELL=/system/bin/sh`, `TERM` (validated, default `xterm-256color`).
   Root's `HOME` is `/` without a state dir. Working directory: `/`.

After the spawn the daemon checks `/proc/<pid>/attr/current` and the shell's uid. The result is
reported in `TerminalOpenInfo`: `uid`, `selinux_context`, `shell_sandbox` and `note`.

### SELinux: why the transition should work, and the fallback

AOSP lets `adbd` start the shell with `domain_auto_trans(adbd, shell_exec, shell)`, and `shell`
has `shell_exec:file entrypoint` and `devpts:chr_file rw`, so a pty is fine. Whether *our*
domain may transition depends on the root provider's policy:

* **KernelSU** (`kernel/selinux/rules.c`): the `ksu` domain is permissive and has `allow ksu * * *`,
  plus `allow domain ksu fd use` so the new domain can use the inherited pty fds.
* **Magisk** (`native/src/sepolicy/rules.rs`): `magisk` is permissive, `allow domain magisk fd use`.
* **APatch**: a smaller policy; the transition may be refused.

If `attr/exec` cannot be written, or the shell ends up in another domain, the shell still runs
as uid 2000 with the groups above, but in the root provider's domain. That is **not the adb
shell sandbox** (the domain is far more privileged than `shell`), so the session says so:
`shell_sandbox = false` and a `note`, which the CLI prints and the manager shows in amber. With
SELinux disabled no transition is attempted (note says so). There is no silent fallback to
root: if uid 2000 itself cannot be set, the open fails.

## Closing, limits and timeouts

* The host ends a session with `TerminalInput{close}`; a vanished host (EOF, reset) does the
  same. The daemon sends SIGHUP + SIGCONT to the shell's session (every process whose session
  id is the shell's, found in /proc), escalates to SIGKILL after 1 s, and gives up waiting after
  6 s (the child is reaped in the background). Output still buffered is drained for up to 500 ms.
* Idle timeout (`terminal.idle_timeout`, default 1 h): no input and no output for that long
  ends the session with reason `idle timeout`. The connection's own 300 s idle timeout is off
  during a session.
* At most `terminal.max_sessions` (default 4) at once; more answer `DAEMON_UNAVAILABLE`.
* stdin frames are at most 64 KiB (clients split larger input); a write that the shell does not
  consume within 5 s is dropped, so a stuck shell cannot wedge the connection thread. Output is
  forwarded as read, at most 1 MiB per chunk, with transport backpressure.
* Window sizes are clamped to 1..1000; 0 means 24x80.

`TerminalExit.reason`: `exited` (with `exit_code`), `signaled` (with `signal`), `closed` (the host
closed first), `client gone` (the connection broke), `idle timeout`, `violation` (a malformed
input frame; the connection is closed too) or `internal error`.

## Audit

`daemon.log` gets one line when a session starts (or is refused) and one when it ends:

```
audit terminal.open session=t3 peer=host level=root uid=0 pid=4242 context=u:r:su:s0 sandbox=false pty=true interactive result=ok
audit terminal.end session=t3 peer=host level=root duration_ms=81234 exit_code=0 signal=0 reason=exited
```

Never logged: keystrokes, output, or the command text (`-c` sessions log only `command (<n>
bytes)`).

## Protocol

See [PROTOCOL.md](PROTOCOL.md#duplex-streams): `terminal.open` / `terminal.open.root` are the
first **duplex** operations. Clients: `rhizome_core::client::Client::open_terminal` +
`terminal::{TerminalReader, TerminalWriter}` (Rust), `DaemonClient.openTerminal` →
`TerminalStream` (Java).

## Tests

* `crates/core`: state machine, input validation, window/TERM checks, client reader/writer
  (unit); `tests/terminal.rs`: end-to-end duplex sessions with a fake shell backend over a real
  socket (echo, exit code, host close, vanished host, idle timeout, protocol violations,
  refusals).
* `android/daemon`: env/argv building, config keys, slot limits, audit text (all platforms);
  `#[cfg(unix)]` pty tests that spawn a real shell on a pty and on pipes (echo, exit codes,
  window size seen by `stty size`, signals reach the foreground command, terminate kills the
  process group, stdin EOF with merged stderr, session limit and config switches).
* `crates/cli`: escape state machine, incremental UTF-8 decoding, exit-code mapping, pty
  choice, argument parsing.
* Java host tests (run by `scripts/build_apks.py`): `TerminalStreamTest` (fake daemon over
  pipes) and `VtScreenTest` (the emulator).
