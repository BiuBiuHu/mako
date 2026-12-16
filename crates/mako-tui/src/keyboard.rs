//! Terminal keyboard protocol: make Shift+Enter distinguishable from Enter.
//!
//! Legacy terminals encode both Enter and Shift+Enter as `\r`, so the TUI cannot
//! tell "send" from "new line". Terminals that implement the kitty keyboard
//! protocol (kitty, Ghostty, WezTerm, foot, Alacritty, recent iTerm2) report
//! modified keys as `CSI 13;2u` once the application pushes the
//! "disambiguate escape codes" flag. We push only that flag: it changes how
//! modified/ambiguous keys are encoded but keeps plain text (including IME
//! commits) and unmodified Enter/Tab/Backspace unchanged, and it does not turn
//! on key-release events. Terminals that do not know the sequence ignore it,
//! and Windows consoles report modifiers natively (the push fails there and is
//! ignored). See docs/multiline-input/04-engineering/technical-design.md.
use crossterm::{
    event::{KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags},
    execute,
};
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
};

/// Environment variable that turns the protocol off for terminals that misbehave.
pub(crate) const DISABLE_ENV: &str = "MAKO_DISABLE_KITTY_KEYBOARD";

/// Whether we pushed flags that still have to be popped on exit.
static PUSHED: AtomicBool = AtomicBool::new(false);

fn disabled(value: Option<std::ffi::OsString>) -> bool {
    value.is_some_and(|v| !v.is_empty() && v != "0")
}

/// Ask the terminal to report modified keys unambiguously. Idempotent; errors
/// (unsupported terminal, Windows console) are ignored on purpose.
pub(crate) fn enable() {
    if disabled(std::env::var_os(DISABLE_ENV)) || PUSHED.load(Ordering::SeqCst) {
        return;
    }
    let pushed = execute!(
        io::stdout(),
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    )
    .is_ok();
    PUSHED.store(pushed, Ordering::SeqCst);
}

/// Restore the terminal's previous keyboard mode, only if `enable` pushed one.
pub(crate) fn disable() {
    if PUSHED.swap(false, Ordering::SeqCst) {
        let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn env_switch_accepts_any_non_zero_value() {
        assert!(!disabled(None));
        assert!(!disabled(Some("".into())));
        assert!(!disabled(Some("0".into())));
        assert!(disabled(Some("1".into())));
        assert!(disabled(Some("true".into())));
    }
}
