use flacenc::bitsink::ByteSink;
use flacenc::component::BitRepr;
use flacenc::error::Verify;
use std::fs;
use std::path::Path;

/// Encodes mono normalized f32 PCM samples [-1.0, 1.0] into a lossless 16-bit FLAC file.
pub fn save_flac(path: &Path, samples: &[f32], sample_rate: u32) -> anyhow::Result<()> {
    if samples.is_empty() {
        anyhow::bail!("cannot save empty FLAC audio");
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let pcm_i32: Vec<i32> = samples
        .iter()
        .map(|&s| (s.clamp(-1.0, 1.0) * 32767.0).round() as i32)
        .collect();

    let cfg = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, e)| anyhow::anyhow!("flacenc config verify failed: {e:?}"))?;
    let source = flacenc::source::MemSource::from_samples(
        &pcm_i32,
        1,
        16,
        sample_rate as usize,
    );
    let stream = flacenc::encode_with_fixed_block_size(&cfg, source, cfg.block_size)
        .map_err(|e| anyhow::anyhow!("flacenc encode failed: {e:?}"))?;

    let mut sink = ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|e| anyhow::anyhow!("flacenc write failed: {e:?}"))?;
    fs::write(path, sink.as_slice())?;
    Ok(())
}
