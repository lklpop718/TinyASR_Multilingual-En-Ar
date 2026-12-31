use auto_launch::{AutoLaunch, AutoLaunchBuilder};

fn build_handle() -> anyhow::Result<AutoLaunch> {
    let exe = std::env::current_exe()?;
    let exe_str = exe
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("executable path is not valid UTF-8"))?;

    let al = AutoLaunchBuilder::new()
        .set_app_name("TinyASR_EnAr")
        .set_app_path(exe_str)
        .set_args(&["--minimized"])
        .build()
        .map_err(|e| anyhow::anyhow!("auto-launch init error: {e}"))?;
    Ok(al)
}

pub fn set_autostart(enabled: bool) -> anyhow::Result<()> {
    let al = build_handle()?;
    if enabled {
        al.enable()
            .map_err(|e| anyhow::anyhow!("failed to enable autostart: {e}"))?;
    } else if al.is_enabled().unwrap_or(false) {
        al.disable()
            .map_err(|e| anyhow::anyhow!("failed to disable autostart: {e}"))?;
    }
    Ok(())
}

pub fn is_autostart_enabled() -> bool {
    build_handle()
        .and_then(|al| al.is_enabled().map_err(|e| anyhow::anyhow!("{e}")))
        .unwrap_or(false)
}
