use tray_icon::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

pub struct TrayHandles {
    pub _tray: TrayIcon,
    pub open_id: String,
    pub record_id: String,
    pub direct_type_id: String,
    pub denoise_id: String,
    pub autostart_id: String,
    pub quit_id: String,
    pub record_item: MenuItem,
    pub direct_type_item: CheckMenuItem,
    pub denoise_item: CheckMenuItem,
    pub autostart_item: CheckMenuItem,
}

fn make_icon_rgba(recording: bool) -> Icon {
    let size = 32u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let cx = 15.5f32;
    let cy = 15.5f32;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * size + x) * 4) as usize;
            if dist <= 13.0 {
                // Dark slate circle with cyan/green or red core
                let (r, g, b) = if dist <= 6.2 {
                    if recording { (239, 68, 68) } else { (56, 189, 248) }
                } else {
                    (22, 27, 34)
                };
                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = 255;
            }
        }
    }
    Icon::from_rgba(rgba, size, size).expect("valid tray icon RGBA")
}

pub fn build_tray(
    direct_typing: bool,
    denoise: bool,
    autostart: bool,
) -> anyhow::Result<TrayHandles> {
    let menu = Menu::new();
    let open_item = MenuItem::new("فتح TinyASR En·Ar", true, None);
    let record_item = MenuItem::new("● بدء التسجيل (Ctrl+Shift+Space)", true, None);
    let direct_type_item = CheckMenuItem::new("الكتابة المباشرة في النافذة النشطة", true, direct_typing, None);
    let denoise_item = CheckMenuItem::new("إلغاء الضوضاء (RNNoise)", true, denoise, None);
    let autostart_item = CheckMenuItem::new("التشغيل التلقائي مع Windows", true, autostart, None);
    let quit_item = MenuItem::new("إغلاق البرنامج", true, None);

    menu.append(&open_item)?;
    menu.append(&record_item)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&direct_type_item)?;
    menu.append(&denoise_item)?;
    menu.append(&autostart_item)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&quit_item)?;

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("TinyASR En·Ar — 100% محلي")
        .with_icon(make_icon_rgba(false))
        .build()?;

    Ok(TrayHandles {
        open_id: open_item.id().0.clone(),
        record_id: record_item.id().0.clone(),
        direct_type_id: direct_type_item.id().0.clone(),
        denoise_id: denoise_item.id().0.clone(),
        autostart_id: autostart_item.id().0.clone(),
        quit_id: quit_item.id().0.clone(),
        record_item,
        direct_type_item,
        denoise_item,
        autostart_item,
        _tray: tray,
    })
}

pub fn update_tray_recording(handles: &TrayHandles, recording: bool) {
    let label = if recording {
        "■ إيقاف التسجيل (Ctrl+Shift+Space)"
    } else {
        "● بدء التسجيل (Ctrl+Shift+Space)"
    };
    handles.record_item.set_text(label);
    let _ = handles._tray.set_icon(Some(make_icon_rgba(recording)));
}
