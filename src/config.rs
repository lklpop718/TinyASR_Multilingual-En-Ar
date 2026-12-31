use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub models: ModelsConfig,
    pub audio: AudioConfig,
    pub arbiter: ArbiterConfig,
    pub typing: TypingConfig,
    pub daemon: DaemonConfig,
    pub storage: StorageConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelsConfig {
    pub dir: String,
    pub ar_pack: String,
    pub en_pack: String,
    pub vad: String,
    pub lid: String,
    pub tinypar: String,
    pub threads: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioConfig {
    pub format: String,
    pub capture_sample_rate: u32,
    pub asr_sample_rate: u32,
    pub denoise_enabled: bool,
    pub save_denoised: bool,
    pub vad_threshold: f32,
    pub input_device: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArbiterConfig {
    pub lid_weight: f32,
    pub confidence_weight: f32,
    pub switch_margin: f32,
    pub hysteresis_ms: u64,
    pub enable_second_pass: bool,
    pub enable_tinypar: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypingConfig {
    pub direct_typing: bool,
    pub typing_method: String,
    pub append_trailing_space: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    pub autostart: bool,
    pub start_minimized: bool,
    pub hotkey: String,
    pub ui_host: String,
    pub ui_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    pub data_dir: String,
    pub history_db: String,
    pub sessions_dir: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConfigPatch {
    pub direct_typing: Option<bool>,
    pub denoise_enabled: Option<bool>,
    pub autostart: Option<bool>,
    pub save_denoised: Option<bool>,
    pub input_device: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            models: ModelsConfig {
                dir: "models".into(),
                ar_pack: "ar.tzf".into(),
                en_pack: "en-es-it-pt.tzf".into(),
                vad: "silero_vad.onnx".into(),
                lid: "tinylid.bin".into(),
                tinypar: "tinypar.tpar".into(),
                threads: 4,
            },
            audio: AudioConfig {
                format: "flac".into(),
                capture_sample_rate: 48_000,
                asr_sample_rate: 16_000,
                denoise_enabled: true,
                save_denoised: true,
                vad_threshold: 0.5,
                input_device: String::new(),
            },
            arbiter: ArbiterConfig {
                lid_weight: 0.45,
                confidence_weight: 0.55,
                switch_margin: 0.12,
                hysteresis_ms: 450,
                enable_second_pass: true,
                enable_tinypar: true,
            },
            typing: TypingConfig {
                direct_typing: false,
                typing_method: "clipboard_paste".into(),
                append_trailing_space: true,
            },
            daemon: DaemonConfig {
                autostart: false,
                start_minimized: false,
                hotkey: "Ctrl+Shift+Space".into(),
                ui_host: "127.0.0.1".into(),
                ui_port: 17845,
            },
            storage: StorageConfig {
                data_dir: "data".into(),
                history_db: "data/history.db".into(),
                sessions_dir: "data/sessions".into(),
            },
        }
    }
}

impl AppConfig {
    pub fn load_or_default(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(content) => toml::from_str(&content).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = toml::to_string_pretty(self)?;
        fs::write(path, body)?;
        Ok(())
    }

    pub fn apply_patch(&mut self, patch: ConfigPatch) {
        if let Some(v) = patch.direct_typing {
            self.typing.direct_typing = v;
        }
        if let Some(v) = patch.denoise_enabled {
            self.audio.denoise_enabled = v;
        }
        if let Some(v) = patch.autostart {
            self.daemon.autostart = v;
        }
        if let Some(v) = patch.save_denoised {
            self.audio.save_denoised = v;
        }
        if let Some(v) = patch.input_device {
            self.audio.input_device = v;
        }
    }

    pub fn model_path(&self, filename: &str) -> PathBuf {
        Path::new(&self.models.dir).join(filename)
    }
}
