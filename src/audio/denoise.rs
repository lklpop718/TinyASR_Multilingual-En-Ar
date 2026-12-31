use nnnoiseless::DenoiseState;

/// Pure-Rust RNNoise denoiser operating on 48 kHz mono audio in 480-sample frames.
/// Note: RNNoise operates in i16 amplitude scale [-32768.0, 32767.0].
pub struct NoiseSuppressor {
    state: Box<DenoiseState<'static>>,
    pending: Vec<f32>,
}

impl NoiseSuppressor {
    pub fn new() -> Self {
        Self {
            state: DenoiseState::new(),
            pending: Vec::with_capacity(DenoiseState::FRAME_SIZE * 2),
        }
    }

    /// Feeds normalized [-1.0, 1.0] 48 kHz mono samples and returns denoised [-1.0, 1.0] samples.
    pub fn process_48k(&mut self, input: &[f32]) -> Vec<f32> {
        self.pending.extend_from_slice(input);
        let frame_len = DenoiseState::FRAME_SIZE;
        let mut out = Vec::with_capacity(self.pending.len());
        let mut scaled_in = [0.0f32; DenoiseState::FRAME_SIZE];
        let mut scaled_out = [0.0f32; DenoiseState::FRAME_SIZE];

        let mut offset = 0;
        while offset + frame_len <= self.pending.len() {
            for i in 0..frame_len {
                scaled_in[i] = (self.pending[offset + i] * 32768.0).clamp(-32768.0, 32767.0);
            }
            self.state.process_frame(&mut scaled_out, &scaled_in);
            for &s in &scaled_out {
                out.push((s / 32768.0).clamp(-1.0, 1.0));
            }
            offset += frame_len;
        }
        self.pending.drain(0..offset);
        out
    }

    pub fn flush(&mut self) -> Vec<f32> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        let valid_len = self.pending.len();
        let pad = DenoiseState::FRAME_SIZE - valid_len;
        self.pending.extend(std::iter::repeat_n(0.0, pad));
        let mut out = self.process_48k(&[]);
        out.truncate(valid_len);
        out
    }
}
