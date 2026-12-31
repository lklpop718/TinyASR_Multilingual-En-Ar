use arboard::Clipboard;
use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use std::thread;
use std::time::Duration;

/// Injects Unicode text (including Arabic RTL + English mixed phrases)
/// into the currently focused window (Word, Browser, Notepad, etc.).
/// Uses clipboard + Ctrl+V so Arabic ligatures & mixed scripts never drop characters,
/// then restores the previous clipboard content.
pub fn type_into_active_window(text: &str, append_space: bool) -> anyhow::Result<()> {
    let payload = if append_space {
        format!("{} ", text.trim())
    } else {
        text.trim().to_string()
    };
    if payload.trim().is_empty() {
        return Ok(());
    }

    let mut clipboard = Clipboard::new()?;
    let prev = clipboard.get_text().ok();
    clipboard.set_text(payload)?;

    // Allow target app to register updated clipboard content
    thread::sleep(Duration::from_millis(30));

    let mut enigo = Enigo::new(&Settings::default())
        .map_err(|e| anyhow::anyhow!("failed to initialize input injector: {e}"))?;
    enigo
        .key(Key::Control, Direction::Press)
        .map_err(|e| anyhow::anyhow!("key press failed: {e}"))?;
    enigo
        .key(Key::Unicode('v'), Direction::Click)
        .map_err(|e| anyhow::anyhow!("key click failed: {e}"))?;
    enigo
        .key(Key::Control, Direction::Release)
        .map_err(|e| anyhow::anyhow!("key release failed: {e}"))?;

    if let Some(old_text) = prev {
        thread::sleep(Duration::from_millis(120));
        let _ = clipboard.set_text(old_text);
    }
    Ok(())
}
