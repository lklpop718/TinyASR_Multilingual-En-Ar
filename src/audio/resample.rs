/// Simple, zero-dependency, low-allocation linear resampler with anti-aliasing box filter
/// for downsampling 48 kHz -> 16 kHz (exact 3:1 ratio) and arbitrary file sample rates -> 16 kHz.
pub fn resample_mono(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if input.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return input.to_vec();
    }

    // Fast path: 48 kHz -> 16 kHz uses a clean 3-tap average (anti-aliasing downsampler).
    if src_rate == 48_000 && dst_rate == 16_000 {
        let out_len = input.len() / 3;
        let mut out = Vec::with_capacity(out_len);
        for chunk in input.chunks_exact(3) {
            out.push((chunk[0] + chunk[1] + chunk[2]) / 3.0);
        }
        return out;
    }

    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((input.len() as f64) / ratio).ceil() as usize;
    let mut out = Vec::with_capacity(out_len);

    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        if idx >= input.len() {
            break;
        }
        let frac = (pos - idx as f64) as f32;
        let s0 = input[idx];
        let s1 = *input.get(idx + 1).unwrap_or(&s0);
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsamples_48k_to_16k_exact_ratio() {
        let inp = vec![0.5f32; 4800];
        let out = resample_mono(&inp, 48_000, 16_000);
        assert_eq!(out.len(), 1600);
        assert!((out[0] - 0.5).abs() < 1e-5);
    }
}
