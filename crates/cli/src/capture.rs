//! Output capture for library users (the desktop app, crates/desktop).
//!
//! Every command module prints with `println!` / `print!` / `eprintln!` / `eprint!`. In this crate
//! those names are the macros defined at the top of lib.rs, which forward to [`write`]: on a
//! thread that is inside [`capture`], the text goes to that capture's [`Sink`]; on any other
//! thread (the CLI binary always) they expand to the standard macros, so the CLI prints exactly
//! what it printed before the split into library + binary.
//!
//! The capture is per thread: concurrent commands on different threads do not mix their output.
//! Text written straight to `std::io::stdout()` (the interactive shell, `fs pull ... -`,
//! `report -o -`, perf's live redraw) is not captured; the desktop app does not use those paths.

use std::cell::RefCell;

/// Where captured text goes.
pub trait Sink {
    /// Text the command printed to standard output (its result; JSON with `--json`).
    fn out(&mut self, text: &str);
    /// Text the command printed to standard error (progress, warnings, notes).
    fn err(&mut self, text: &str);
}

/// Collects standard output into a string and passes standard error on to a callback.
pub struct Collect<F: FnMut(&str)> {
    pub out: String,
    pub on_err: F,
}

impl<F: FnMut(&str)> Sink for Collect<F> {
    fn out(&mut self, text: &str) {
        self.out.push_str(text);
    }
    fn err(&mut self, text: &str) {
        (self.on_err)(text);
    }
}

/// A sink with its type erased, so [`capture`] can hand the caller's own sink back.
trait Erased {
    fn sink(&mut self) -> &mut dyn Sink;
    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any>;
}

impl<S: Sink + 'static> Erased for S {
    fn sink(&mut self) -> &mut dyn Sink {
        self
    }
    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
        self
    }
}

thread_local! {
    static SINK: RefCell<Option<Box<dyn Erased>>> = const { RefCell::new(None) };
}

/// Runs `f` with this thread's output going to `sink`; returns `f`'s result and the sink.
/// A nested capture replaces the outer one until it ends (also when `f` panics).
pub fn capture<S: Sink + 'static, R>(sink: S, f: impl FnOnce() -> R) -> (R, S) {
    struct Restore(Option<Box<dyn Erased>>, Option<Box<dyn Erased>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let prev = self.0.take();
            // Ours, taken back out; the previous sink (if any) goes back in.
            self.1 = SINK.with(|s| std::mem::replace(&mut *s.borrow_mut(), prev));
        }
    }
    let prev = SINK.with(|s| s.borrow_mut().replace(Box::new(sink)));
    let mut guard = Restore(prev, None);
    let r = f();
    let prev = guard.0.take();
    let ours = SINK.with(|s| std::mem::replace(&mut *s.borrow_mut(), prev));
    std::mem::forget(guard);
    let ours = ours.expect("capture sink present").into_any().downcast::<S>().expect("capture sink has its own type");
    (r, *ours)
}

/// Whether this thread is capturing.
pub fn active() -> bool {
    SINK.with(|s| s.borrow().is_some())
}

/// Sends text to this thread's sink. Returns false (and does nothing) when not capturing.
#[doc(hidden)]
pub fn write(stderr: bool, text: &str) -> bool {
    SINK.with(|s| match s.borrow_mut().as_mut() {
        Some(sink) => {
            if stderr {
                sink.sink().err(text);
            } else {
                sink.sink().out(text);
            }
            true
        }
        None => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_only_inside_and_only_this_thread() {
        let (r, c) = capture(Collect { out: String::new(), on_err: |_: &str| {} }, || {
            println!("a {}", 1);
            print!("b");
            println!();
            let other = std::thread::spawn(active).join().unwrap();
            assert!(!other, "another thread is not captured");
            42
        });
        assert_eq!(r, 42);
        assert_eq!(c.out, "a 1\nb\n");
        assert!(!active());
    }

    #[test]
    fn stderr_goes_to_the_callback_and_nesting_restores() {
        use std::sync::{Arc, Mutex};
        let errs = Arc::new(Mutex::new(String::new()));
        let e2 = errs.clone();
        let (_, outer) = capture(Collect { out: String::new(), on_err: move |t: &str| e2.lock().unwrap().push_str(t) }, || {
            eprint!("progress");
            eprintln!(" {}", "done");
            let (_, inner) = capture(Collect { out: String::new(), on_err: |_: &str| {} }, || println!("inner"));
            assert_eq!(inner.out, "inner\n");
            println!("outer");
        });
        assert_eq!(outer.out, "outer\n");
        assert_eq!(*errs.lock().unwrap(), "progress done\n");
    }
}
