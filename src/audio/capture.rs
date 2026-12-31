use crate::audio::resample::resample_mono;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use crossbeam_channel::Sender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct MicCapture {
    _stream: Stream,
    pub sample_rate: u32,
    pub device_name: String,
}

/// Lists all available microphone / input device names visible to CPAL.
pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for d in devices {
        if let Ok(name) = d.name() {
            if !name.trim().is_empty() {
                names.push(name);
            }
        }
    }
    names
}

impl MicCapture {
    pub fn start(
        device_name: &str,
        target_rate: u32,
        running: Arc<AtomicBool>,
        tx: Sender<Vec<f32>>,
    ) -> anyhow::Result<Self> {
        let host = cpal::default_host();
        let device = if !device_name.trim().is_empty() {
            host.input_devices()?
                .find(|d| d.name().map(|n| n.contains(device_name)).unwrap_or(false))
                .ok_or_else(|| anyhow::anyhow!("input device '{device_name}' not found"))?
        } else {
            host.default_input_device()
                .ok_or_else(|| anyhow::anyhow!("no default microphone found"))?
        };
        let actual_name = device.name().unwrap_or_else(|_| "Default Microphone".into());

        let supported = device.default_input_config()?;
        let src_rate = supported.sample_rate().0;
        let channels = supported.channels() as usize;
        let config: StreamConfig = supported.clone().into();
        let fmt = supported.sample_format();

        let err_fn = |err| eprintln!("Microphone stream error: {err}");

        let stream = match fmt {
            SampleFormat::F32 => {
                let run = running.clone();
                let sender = tx.clone();
                device.build_input_stream(
                    &config,
                    move |data: &[f32], _| {
                        if !run.load(Ordering::Relaxed) {
                            return;
                        }
                        let mono = downmix_f32(data, channels);
                        let out = resample_mono(&mono, src_rate, target_rate);
                        if !out.is_empty() {
                            let _ = sender.try_send(out);
                        }
                    },
                    err_fn,
                    None,
                )?
            }
            SampleFormat::I16 => {
                let run = running.clone();
                let sender = tx.clone();
                device.build_input_stream(
                    &config,
                    move |data: &[i16], _| {
                        if !run.load(Ordering::Relaxed) {
                            return;
                        }
                        let mono: Vec<f32> = data
                            .chunks_exact(channels.max(1))
                            .map(|fr| {
                                fr.iter().map(|&s| s as f32 / 32768.0).sum::<f32>()
                                    / channels.max(1) as f32
                            })
                            .collect();
                        let out = resample_mono(&mono, src_rate, target_rate);
                        if !out.is_empty() {
                            let _ = sender.try_send(out);
                        }
                    },
                    err_fn,
                    None,
                )?
            }
            SampleFormat::U16 => {
                let run = running.clone();
                let sender = tx.clone();
                device.build_input_stream(
                    &config,
                    move |data: &[u16], _| {
                        if !run.load(Ordering::Relaxed) {
                            return;
                        }
                        let mono: Vec<f32> = data
                            .chunks_exact(channels.max(1))
                            .map(|fr| {
                                fr.iter()
                                    .map(|&s| (s as f32 - 32768.0) / 32768.0)
                                    .sum::<f32>()
                                    / channels.max(1) as f32
                            })
                            .collect();
                        let out = resample_mono(&mono, src_rate, target_rate);
                        if !out.is_empty() {
                            let _ = sender.try_send(out);
                        }
                    },
                    err_fn,
                    None,
                )?
            }
            other => anyhow::bail!("unsupported microphone sample format: {other:?}"),
        };

        stream.play()?;
        Ok(Self {
            _stream: stream,
            sample_rate: target_rate,
            device_name: actual_name,
        })
    }
}

fn downmix_f32(samples: &[f32], channels: usize) -> Vec<f32> {
    let ch = channels.max(1);
    if ch == 1 {
        return samples.to_vec();
    }
    samples
        .chunks_exact(ch)
        .map(|fr| (fr.iter().copied().sum::<f32>() / ch as f32).clamp(-1.0, 1.0))
        .collect()
}
