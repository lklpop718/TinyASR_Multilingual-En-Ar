use crate::config::AppConfig;
use flate2::read::GzDecoder;
use serde::Serialize;
use std::fs::{self, File};
use std::io::copy;
use std::path::Path;

const HF_BASE: &str = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models";

#[derive(Debug, Clone, Serialize)]
pub struct ModelFileStatus {
    pub filename: String,
    pub role: String,
    pub present: bool,
    pub size_mb: f64,
}

struct RequiredModel<'a> {
    local_name: &'a str,
    remote_gz: &'a str,
    role: &'a str,
}

fn required_models(cfg: &AppConfig) -> Vec<(&str, String, &str)> {
    vec![
        (
            "ar",
            cfg.models.ar_pack.clone(),
            "Arabic ASR (INT4 Zipformer — Fusha & dialects)",
        ),
        (
            "en",
            cfg.models.en_pack.clone(),
            "English ASR (Latin pack locked strictly to &[\"en\"])",
        ),
        ("vad", cfg.models.vad.clone(), "Silero VAD (speech/silence detection)"),
        ("lid", cfg.models.lid.clone(), "tinylid (~4 MiB, restricted to ar vs en)"),
        (
            "tinypar",
            cfg.models.tinypar.clone(),
            "tinypar (~700 KB, auto paragraph splitting)",
        ),
    ]
}

pub fn inspect_models(cfg: &AppConfig) -> Vec<ModelFileStatus> {
    required_models(cfg)
        .into_iter()
        .map(|(_, filename, role)| {
            let path = cfg.model_path(&filename);
            let meta = fs::metadata(&path).ok();
            ModelFileStatus {
                filename,
                role: role.to_string(),
                present: meta.is_some(),
                size_mb: meta
                    .map(|m| m.len() as f64 / (1024.0 * 1024.0))
                    .unwrap_or(0.0),
            }
        })
        .collect()
}

pub fn download_missing_models(cfg: &AppConfig) -> anyhow::Result<Vec<String>> {
    let models_dir = Path::new(&cfg.models.dir);
    fs::create_dir_all(models_dir)?;

    let specs = vec![
        RequiredModel {
            local_name: &cfg.models.ar_pack,
            remote_gz: "ar.tzf.gz",
            role: "Arabic ASR",
        },
        RequiredModel {
            local_name: &cfg.models.en_pack,
            remote_gz: "en-es-it-pt.tzf.gz",
            role: "English ASR",
        },
        RequiredModel {
            local_name: &cfg.models.vad,
            remote_gz: "silero_vad.onnx.gz",
            role: "Silero VAD",
        },
        RequiredModel {
            local_name: &cfg.models.lid,
            remote_gz: "tinylid.bin.gz",
            role: "tinylid",
        },
        RequiredModel {
            local_name: &cfg.models.tinypar,
            remote_gz: "tinypar.tpar.gz",
            role: "tinypar",
        },
    ];

    let mut downloaded = Vec::new();
    for spec in specs {
        let dest = models_dir.join(spec.local_name);
        if dest.exists() {
            continue;
        }
        let url = format!("{HF_BASE}/{}", spec.remote_gz);
        println!("Downloading {} from {} ...", spec.role, url);

        let resp = ureq::get(&url).call()?;
        let tmp = models_dir.join(format!("{}.tmp", spec.local_name));
        let mut decoder = GzDecoder::new(resp.into_reader());
        let mut out = File::create(&tmp)?;
        copy(&mut decoder, &mut out)?;
        drop(out);
        fs::rename(&tmp, &dest)?;
        downloaded.push(spec.local_name.to_string());
        println!("Saved {}", dest.display());
    }

    Ok(downloaded)
}
