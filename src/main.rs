#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod arbiter;
mod asr;
mod audio;
mod config;
mod daemon;
mod output;
mod setup;
mod storage;

use crate::asr::engine::DualAsrEngine;
use crate::audio::capture::MicCapture;
use crate::audio::denoise::NoiseSuppressor;
use crate::audio::file_import::decode_audio_file;
use crate::audio::flac_store::save_flac;
use crate::audio::resample::resample_mono;
use crate::config::{AppConfig, ConfigPatch};
use crate::daemon::autostart;
use crate::daemon::hotkey::register_default_hotkey;
use crate::daemon::tray::{build_tray, update_tray_recording};
use crate::daemon::window::open_app_window;
use crate::output::exporter::{export_jsonl, export_txt};
use crate::output::injector::type_into_active_window;
use crate::setup::downloader::{download_missing_models, inspect_models};
use crate::storage::history::HistoryStore;
use crossbeam_channel::{bounded, unbounded};
use global_hotkey::GlobalHotKeyEvent;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
use tray_icon::menu::MenuEvent;
use uuid::Uuid;

const EMBEDDED_UI: &str = include_str!("../ui/index.html");
const CONFIG_PATH: &str = "config/default.toml";

struct SharedState {
    config: AppConfig,
    config_path: PathBuf,
    history: HistoryStore,
    engine: Option<Arc<DualAsrEngine>>,
    recording: Arc<AtomicBool>,
    active_session_id: Option<String>,
    partial_text: String,
    partial_lang: String,
    stop_tx: Option<crossbeam_channel::Sender<()>>,
    rec_thread: Option<thread::JoinHandle<()>>,
}

#[derive(Deserialize)]
struct CreateSessionBody {
    title: Option<String>,
}

#[derive(Deserialize)]
struct RenameSessionBody {
    title: String,
}

#[derive(Deserialize)]
struct NoteBody {
    text: String,
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let minimized = args.iter().any(|a| a == "--minimized");

    let cfg_path = PathBuf::from(CONFIG_PATH);
    let mut cfg = AppConfig::load_or_default(&cfg_path);
    cfg.daemon.autostart = autostart::is_autostart_enabled();
    let _ = cfg.save(&cfg_path);

    let history = HistoryStore::open(
        Path::new(&cfg.storage.history_db),
        Path::new(&cfg.storage.sessions_dir),
    )?;

    let engine = match DualAsrEngine::load(&cfg) {
        Ok(e) => {
            println!("TinyASR En+Ar dual engine loaded locally.");
            Some(Arc::new(e))
        }
        Err(e) => {
            eprintln!("Models not loaded yet ({e}). Use UI button to download the 5 local models.");
            None
        }
    };

    let addr = format!("{}:{}", cfg.daemon.ui_host, cfg.daemon.ui_port);
    let ui_url = format!("http://{addr}");
    let server = match Server::http(&addr) {
        Ok(s) => s,
        Err(_) => {
            // Single instance already running — simply focus/open its window.
            open_app_window(&ui_url, 1100, 740);
            return Ok(());
        }
    };

    let recording_flag = Arc::new(AtomicBool::new(false));
    let state = Arc::new(Mutex::new(SharedState {
        config: cfg.clone(),
        config_path: cfg_path,
        history,
        engine,
        recording: recording_flag,
        active_session_id: None,
        partial_text: String::new(),
        partial_lang: String::new(),
        stop_tx: None,
        rec_thread: None,
    }));

    // Start local HTTP API thread
    let http_state = state.clone();
    thread::spawn(move || {
        for req in server.incoming_requests() {
            let st = http_state.clone();
            thread::spawn(move || {
                if let Err(err) = handle_request(req, st) {
                    eprintln!("HTTP handler error: {err}");
                }
            });
        }
    });

    // Open standalone app window (fixed desktop size, no browser toolbar)
    if !minimized {
        open_app_window(&ui_url, 1100, 740);
    }

    // Build System Tray & Global Hotkey (`Ctrl+Shift+Space`)
    let tray = build_tray(
        cfg.typing.direct_typing,
        cfg.audio.denoise_enabled,
        cfg.daemon.autostart,
    )
    .ok();
    let hotkey = register_default_hotkey().ok();
    let menu_rx = MenuEvent::receiver();
    let hk_rx = GlobalHotKeyEvent::receiver();

    // Win32 message loop pumping Tray & Global Hotkey events
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
        };
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        let mut last_rec = false;
        let mut last_dt = cfg.typing.direct_typing;
        let mut last_dn = cfg.audio.denoise_enabled;
        let mut last_as = cfg.daemon.autostart;
        loop {
            unsafe {
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            if let Ok(ev) = menu_rx.try_recv() {
                if let Some(ref th) = tray {
                    let id = &ev.id.0;
                    if id == &th.open_id {
                        open_app_window(&ui_url, 1100, 740);
                    } else if id == &th.record_id {
                        let now_rec = toggle_recording(&state);
                        update_tray_recording(th, now_rec);
                        last_rec = now_rec;
                    } else if id == &th.direct_type_id {
                        let checked = th.direct_type_item.is_checked();
                        apply_config_patch(&state, ConfigPatch {
                            direct_typing: Some(checked),
                            denoise_enabled: None,
                            autostart: None,
                            save_denoised: None,
                        });
                    } else if id == &th.denoise_id {
                        let checked = th.denoise_item.is_checked();
                        apply_config_patch(&state, ConfigPatch {
                            direct_typing: None,
                            denoise_enabled: Some(checked),
                            autostart: None,
                            save_denoised: None,
                        });
                    } else if id == &th.autostart_id {
                        let checked = th.autostart_item.is_checked();
                        apply_config_patch(&state, ConfigPatch {
                            direct_typing: None,
                            denoise_enabled: None,
                            autostart: Some(checked),
                            save_denoised: None,
                        });
                    } else if id == &th.quit_id {
                        stop_recording(&state);
                        break;
                    }
                }
            }

            if let Ok(ev) = hk_rx.try_recv() {
                if let Some(ref hk) = hotkey {
                    if ev.id == hk.toggle_id && ev.state == global_hotkey::HotKeyState::Pressed {
                        let now_rec = toggle_recording(&state);
                        if let Some(ref th) = tray {
                            update_tray_recording(th, now_rec);
                        }
                        last_rec = now_rec;
                    }
                }
            }

            if let Some(ref th) = tray {
                let (dt, dn, aus, rec) = {
                    let st = state.lock().unwrap();
                    (
                        st.config.typing.direct_typing,
                        st.config.audio.denoise_enabled,
                        st.config.daemon.autostart,
                        st.recording.load(Ordering::Relaxed),
                    )
                };
                if dt != last_dt {
                    th.direct_type_item.set_checked(dt);
                    last_dt = dt;
                }
                if dn != last_dn {
                    th.denoise_item.set_checked(dn);
                    last_dn = dn;
                }
                if aus != last_as {
                    th.autostart_item.set_checked(aus);
                    last_as = aus;
                }
                if rec != last_rec {
                    update_tray_recording(th, rec);
                    last_rec = rec;
                }
            }

            thread::sleep(Duration::from_millis(40));
        }
    }

    #[cfg(not(windows))]
    loop {
        thread::sleep(Duration::from_secs(1));
    }

    Ok(())
}

fn apply_config_patch(state: &Arc<Mutex<SharedState>>, patch: ConfigPatch) -> AppConfig {
    let mut st = state.lock().unwrap();
    if let Some(auto) = patch.autostart {
        let _ = autostart::set_autostart(auto);
    }
    st.config.apply_patch(patch);
    let _ = st.config.save(&st.config_path);
    st.config.clone()
}

fn ensure_active_session(state: &Arc<Mutex<SharedState>>) -> anyhow::Result<String> {
    let mut st = state.lock().unwrap();
    if let Some(ref id) = st.active_session_id {
        return Ok(id.clone());
    }
    let sessions = st.history.list_sessions()?;
    if let Some(first) = sessions.first() {
        st.active_session_id = Some(first.id.clone());
        return Ok(first.id.clone());
    }
    let created = st.history.create_session("محادثة جديدة")?;
    st.active_session_id = Some(created.id.clone());
    Ok(created.id)
}

fn toggle_recording(state: &Arc<Mutex<SharedState>>) -> bool {
    let is_rec = {
        let st = state.lock().unwrap();
        st.recording.load(Ordering::Relaxed)
    };
    if is_rec {
        stop_recording(state);
        false
    } else {
        if let Ok(sid) = ensure_active_session(state) {
            let _ = start_recording(state, sid);
        }
        let st = state.lock().unwrap();
        st.recording.load(Ordering::Relaxed)
    }
}

fn start_recording(state: &Arc<Mutex<SharedState>>, session_id: String) -> anyhow::Result<()> {
    stop_recording(state);
    let (cfg, engine, rec_flag) = {
        let st = state.lock().unwrap();
        (st.config.clone(), st.engine.clone(), st.recording.clone())
    };
    let Some(engine) = engine else {
        anyhow::bail!("models are not loaded yet");
    };

    let (stop_tx, stop_rx) = bounded::<()>(1);
    rec_flag.store(true, Ordering::SeqCst);

    let state_clone = state.clone();
    let sid_clone = session_id.clone();
    let handle = thread::spawn(move || {
        let (pcm_tx, pcm_rx) = unbounded::<Vec<f32>>();
        let capture = match MicCapture::start(
            &cfg.audio.input_device,
            cfg.audio.capture_sample_rate,
            rec_flag.clone(),
            pcm_tx,
        ) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("Mic capture failed: {e}");
                rec_flag.store(false, Ordering::SeqCst);
                return;
            }
        };

        let mut denoiser = NoiseSuppressor::new();
        let mut live = engine.new_live_session();
        let mut turn_48k: Vec<f32> = Vec::new();
        let mut keep_running = true;

        while keep_running {
            crossbeam_channel::select! {
                recv(stop_rx) -> _ => {
                    keep_running = false;
                }
                recv(pcm_rx) -> msg => {
                    if let Ok(raw_48k) = msg {
                        let denoise_on = state_clone.lock().unwrap().config.audio.denoise_enabled;
                        let processed_48k = if denoise_on {
                            denoiser.process_48k(&raw_48k)
                        } else {
                            raw_48k.clone()
                        };
                        if processed_48k.is_empty() {
                            continue;
                        }
                        if state_clone.lock().unwrap().config.audio.save_denoised {
                            turn_48k.extend_from_slice(&processed_48k);
                        } else {
                            turn_48k.extend_from_slice(&raw_48k);
                        }

                        let pcm_16k = resample_mono(&processed_48k, cfg.audio.capture_sample_rate, 16_000);
                        let upd = live.push(&pcm_16k);
                        {
                            let mut st = state_clone.lock().unwrap();
                            st.partial_text = upd.partial_text;
                            st.partial_lang = upd.partial_lang.as_str().to_string();
                        }
                        if let Some(seg) = upd.committed {
                            persist_and_type(&state_clone, &sid_clone, "mic", seg, &turn_48k, cfg.audio.capture_sample_rate);
                            turn_48k.clear();
                        }
                    }
                }
                default(Duration::from_millis(40)) => {}
            }
        }

        drop(capture);
        let tail = denoiser.flush();
        if !tail.is_empty() {
            let tail_16k = resample_mono(&tail, cfg.audio.capture_sample_rate, 16_000);
            let _ = live.push(&tail_16k);
            turn_48k.extend_from_slice(&tail);
        }
        if let Some(seg) = live.finish() {
            persist_and_type(&state_clone, &sid_clone, "mic", seg, &turn_48k, cfg.audio.capture_sample_rate);
        }

        let mut st = state_clone.lock().unwrap();
        st.partial_text.clear();
        st.partial_lang.clear();
        rec_flag.store(false, Ordering::SeqCst);
    });

    let mut st = state.lock().unwrap();
    st.active_session_id = Some(session_id);
    st.stop_tx = Some(stop_tx);
    st.rec_thread = Some(handle);
    Ok(())
}

fn stop_recording(state: &Arc<Mutex<SharedState>>) {
    let (tx, handle) = {
        let mut st = state.lock().unwrap();
        st.recording.store(false, Ordering::SeqCst);
        (st.stop_tx.take(), st.rec_thread.take())
    };
    if let Some(s) = tx {
        let _ = s.send(());
    }
    if let Some(h) = handle {
        let _ = h.join();
    }
}

fn persist_and_type(
    state: &Arc<Mutex<SharedState>>,
    session_id: &str,
    source: &str,
    seg: crate::asr::types::MergedSegment,
    audio_samples: &[f32],
    sample_rate: u32,
) {
    let (audio_dir, direct_typing, append_space) = {
        let st = state.lock().unwrap();
        (
            st.history.session_audio_dir(session_id),
            st.config.typing.direct_typing,
            st.config.typing.append_trailing_space,
        )
    };

    let filename = if !audio_samples.is_empty() {
        let name = format!("{}.flac", Uuid::new_v4());
        let path = audio_dir.join(&name);
        if save_flac(&path, audio_samples, sample_rate).is_ok() {
            Some(name)
        } else {
            None
        }
    } else {
        None
    };

    {
        let st = state.lock().unwrap();
        let _ = st.history.append_message(
            session_id,
            source,
            seg.lang.as_str(),
            &seg.text,
            filename.as_deref(),
            seg.duration_ms,
            &seg.words,
        );
    }

    if direct_typing {
        let _ = type_into_active_window(&seg.text, append_space);
    }
}

fn handle_request(mut req: Request, state: Arc<Mutex<SharedState>>) -> anyhow::Result<()> {
    let method = req.method().clone();
    let full_url = req.url().to_string();
    let (path, query) = split_query(&full_url);

    match (method, path.as_str()) {
        (Method::Get, "/") | (Method::Get, "/index.html") => {
            respond_html(req, EMBEDDED_UI)?;
        }
        (Method::Get, "/api/status") => {
            let body = {
                let st = state.lock().unwrap();
                let models = inspect_models(&st.config);
                json!({
                    "config": st.config,
                    "recording": st.recording.load(Ordering::Relaxed),
                    "engine_ready": st.engine.is_some(),
                    "active_session_id": st.active_session_id,
                    "partial_text": st.partial_text,
                    "partial_lang": st.partial_lang,
                    "models": models,
                })
            };
            respond_json(req, &body)?;
        }
        (Method::Post, "/api/config") => {
            let patch: ConfigPatch = read_json(&mut req)?;
            let updated = apply_config_patch(&state, patch);
            respond_json(req, &updated)?;
        }
        (Method::Post, "/api/models/download") => {
            let cfg = state.lock().unwrap().config.clone();
            let downloaded = download_missing_models(&cfg)?;
            if let Ok(e) = DualAsrEngine::load(&cfg) {
                state.lock().unwrap().engine = Some(Arc::new(e));
            }
            respond_json(
                req,
                &json!({
                    "downloaded": downloaded,
                    "message": format!("تم التحقق وتنزيل {} ملفات جديدة", downloaded.len())
                }),
            )?;
        }
        (Method::Get, "/api/sessions") => {
            let sessions = state.lock().unwrap().history.list_sessions()?;
            respond_json(req, &sessions)?;
        }
        (Method::Post, "/api/sessions") => {
            let body: CreateSessionBody = read_json(&mut req).unwrap_or(CreateSessionBody { title: None });
            let created = state
                .lock()
                .unwrap()
                .history
                .create_session(body.title.as_deref().unwrap_or("محادثة جديدة"))?;
            state.lock().unwrap().active_session_id = Some(created.id.clone());
            respond_json(req, &created)?;
        }
        (Method::Get, p) if p.starts_with("/api/sessions/") => {
            let id = p.trim_start_matches("/api/sessions/");
            let detail = state.lock().unwrap().history.get_session(id)?;
            respond_json(req, &detail)?;
        }
        (Method::Patch, p) if p.starts_with("/api/sessions/") => {
            let id = p.trim_start_matches("/api/sessions/");
            let body: RenameSessionBody = read_json(&mut req)?;
            state.lock().unwrap().history.rename_session(id, &body.title)?;
            respond_json(req, &json!({ "ok": true }))?;
        }
        (Method::Delete, p) if p.starts_with("/api/sessions/") => {
            let id = p.trim_start_matches("/api/sessions/");
            state.lock().unwrap().history.delete_session(id)?;
            respond_json(req, &json!({ "ok": true }))?;
        }
        (Method::Post, p) if p.starts_with("/api/sessions/") && p.ends_with("/notes") => {
            let id = p
                .trim_start_matches("/api/sessions/")
                .trim_end_matches("/notes");
            let body: NoteBody = read_json(&mut req)?;
            let msg = state.lock().unwrap().history.append_message(
                id,
                "note",
                "note",
                body.text.trim(),
                None,
                0,
                &[],
            )?;
            respond_json(req, &msg)?;
        }
        (Method::Post, "/api/record/start") => {
            let sid = query
                .get("session")
                .cloned()
                .unwrap_or_else(|| ensure_active_session(&state).unwrap_or_default());
            match start_recording(&state, sid) {
                Ok(_) => respond_json(req, &json!({ "recording": true }))?,
                Err(e) => respond_err(req, 400, &e.to_string())?,
            }
        }
        (Method::Post, "/api/record/stop") => {
            stop_recording(&state);
            respond_json(req, &json!({ "recording": false }))?;
        }
        (Method::Post, "/api/upload") => {
            let session_id = query
                .get("session")
                .cloned()
                .unwrap_or_else(|| ensure_active_session(&state).unwrap_or_default());
            let name = query.get("name").cloned().unwrap_or_else(|| "audio.flac".into());
            let ext = Path::new(&name)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("flac");

            let mut raw = Vec::new();
            req.as_reader().read_to_end(&mut raw)?;
            if raw.is_empty() {
                respond_err(req, 400, "empty file upload")?;
                return Ok(());
            }

            let tmp_path = std::env::temp_dir().join(format!("tinyasr_upload_{}.{}", Uuid::new_v4(), ext));
            fs::write(&tmp_path, &raw)?;

            let (cfg, engine) = {
                let st = state.lock().unwrap();
                (st.config.clone(), st.engine.clone())
            };
            let Some(engine) = engine else {
                let _ = fs::remove_file(&tmp_path);
                respond_err(req, 400, "models are not loaded yet")?;
                return Ok(());
            };

            let (mut pcm_48k, _) = decode_audio_file(&tmp_path, 48_000)?;
            let _ = fs::remove_file(&tmp_path);

            if cfg.audio.denoise_enabled {
                let mut ns = NoiseSuppressor::new();
                let mut clean = ns.process_48k(&pcm_48k);
                clean.extend(ns.flush());
                pcm_48k = clean;
            }

            let pcm_16k = resample_mono(&pcm_48k, 48_000, 16_000);
            let seg = engine.transcribe_file(&pcm_16k);
            let summary = format!("تم تفريغ الملف ({}) وحفظه بصيغة FLAC", seg.lang.as_str().to_uppercase());
            persist_and_type(&state, &session_id, "upload", seg, &pcm_48k, 48_000);
            respond_json(req, &json!({ "ok": true, "note": summary }))?;
        }
        (Method::Get, "/api/audio") => {
            let sid = query.get("session").cloned().unwrap_or_default();
            let file = query.get("file").cloned().unwrap_or_default();
            if file.contains("..") || file.contains('/') || file.contains('\\') || sid.contains("..") {
                respond_err(req, 400, "invalid audio path")?;
                return Ok(());
            }
            let path = state.lock().unwrap().history.session_audio_dir(&sid).join(&file);
            if !path.exists() {
                respond_err(req, 404, "audio file not found")?;
                return Ok(());
            }
            let data = fs::read(path)?;
            let ct = Header::from_bytes("Content-Type", "audio/flac").unwrap();
            let ar = Header::from_bytes("Accept-Ranges", "bytes").unwrap();
            req.respond(Response::from_data(data).with_header(ct).with_header(ar))?;
        }
        (Method::Get, p) if p.starts_with("/api/export/") => {
            let id = p.trim_start_matches("/api/export/");
            let fmt = query.get("format").map(|s| s.as_str()).unwrap_or("txt");
            let detail = state.lock().unwrap().history.get_session(id)?;
            if fmt == "jsonl" {
                let text = export_jsonl(&detail)?;
                let hdr = Header::from_bytes("Content-Type", "application/x-ndjson; charset=utf-8").unwrap();
                let disp = Header::from_bytes(
                    "Content-Disposition",
                    format!("attachment; filename=\"session-{}.jsonl\"", &id[..id.len().min(8)]),
                )
                .unwrap();
                req.respond(Response::from_string(text).with_header(hdr).with_header(disp))?;
            } else {
                let text = export_txt(&detail);
                let hdr = Header::from_bytes("Content-Type", "text/plain; charset=utf-8").unwrap();
                let disp = Header::from_bytes(
                    "Content-Disposition",
                    format!("attachment; filename=\"session-{}.txt\"", &id[..id.len().min(8)]),
                )
                .unwrap();
                req.respond(Response::from_string(text).with_header(hdr).with_header(disp))?;
            }
        }
        _ => {
            respond_err(req, 404, "not found")?;
        }
    }
    Ok(())
}

fn read_json<T: for<'de> Deserialize<'de>>(req: &mut Request) -> anyhow::Result<T> {
    let mut s = String::new();
    req.as_reader().read_to_string(&mut s)?;
    Ok(serde_json::from_str(&s)?)
}

fn respond_html(req: Request, html: &str) -> anyhow::Result<()> {
    let hdr = Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap();
    req.respond(Response::from_string(html).with_header(hdr))?;
    Ok(())
}

fn respond_json<T: serde::Serialize>(req: Request, val: &T) -> anyhow::Result<()> {
    let hdr = Header::from_bytes("Content-Type", "application/json; charset=utf-8").unwrap();
    req.respond(Response::from_string(serde_json::to_string(val)?).with_header(hdr))?;
    Ok(())
}

fn respond_err(req: Request, code: u16, msg: &str) -> anyhow::Result<()> {
    req.respond(Response::from_string(msg).with_status_code(StatusCode(code)))?;
    Ok(())
}

fn split_query(url: &str) -> (String, HashMap<String, String>) {
    let mut map = HashMap::new();
    if let Some((p, q)) = url.split_once('?') {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                map.insert(k.to_string(), percent_decode(v));
            }
        }
        (p.to_string(), map)
    } else {
        (url.to_string(), map)
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                    if let Ok(val) = u8::from_str_radix(hex, 16) {
                        out.push(val);
                        i += 3;
                        continue;
                    }
                }
                out.push(bytes[i]);
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}
