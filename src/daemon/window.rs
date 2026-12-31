use std::path::Path;
use std::process::Command;

/// Opens the local web UI in a dedicated standalone application window (no browser tabs/address bar)
/// at a fixed desktop app size (`1100x740`), using built-in Windows Edge App Mode / WebView2 runtime.
/// Falls back to default browser if Edge is absent.
pub fn open_app_window(url: &str, width: u32, height: u32) {
    let edge_candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ];
    let profile_dir = std::env::current_dir()
        .unwrap_or_default()
        .join("data")
        .join("app_window_profile");

    for edge in edge_candidates {
        if Path::new(edge).exists() {
            let status = Command::new(edge)
                .arg(format!("--app={url}"))
                .arg(format!("--window-size={width},{height}"))
                .arg(format!("--user-data-dir={}", profile_dir.display()))
                .arg("--no-first-run")
                .arg("--disable-sync")
                .arg("--disable-extensions")
                .arg("--disable-background-networking")
                .arg("--disable-features=Translate,TranslateUI,msEdgeTranslate")
                .arg("--disable-translate")
                .spawn();
            if status.is_ok() {
                return;
            }
        }
    }

    // Fallback: open default handler on Windows
    let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
}
