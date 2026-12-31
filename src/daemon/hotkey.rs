use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::GlobalHotKeyManager;

pub struct HotkeyHandle {
    pub _manager: GlobalHotKeyManager,
    pub toggle_id: u32,
}

/// Registers the global recording toggle hotkey (`Ctrl+Shift+Space`).
pub fn register_default_hotkey() -> anyhow::Result<HotkeyHandle> {
    let manager = GlobalHotKeyManager::new()?;
    let hk = HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Space);
    manager.register(hk)?;
    Ok(HotkeyHandle {
        toggle_id: hk.id(),
        _manager: manager,
    })
}
