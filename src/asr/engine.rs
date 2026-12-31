use crate::arbiter::switcher::{filter_latin_english, CodeSwitchArbiter};
use crate::asr::types::{EngineHypothesis, Lang, LidScores, MergedSegment, WordStamp};
use crate::config::AppConfig;
use crossbeam_channel::{bounded, Receiver, Sender};
use std::fs;
use std::sync::Arc;
use std::thread;
use tinyasr::lid::{Model as LidModel, Mode as LidMode};
use tinyasr::{Event, Files, Models, Options, Session, Transcription, Word, DEFAULT_BEAM};

pub struct DualAsrEngine {
    pub ar_models: Arc<Models>,
    pub en_models: Arc<Models>,
    pub lid_model: Option<LidModel>,
    pub cfg: AppConfig,
}

impl DualAsrEngine {
    pub fn load(cfg: &AppConfig) -> anyhow::Result<Self> {
        let ar_bytes = fs::read(cfg.model_path(&cfg.models.ar_pack))?;
        let en_bytes = fs::read(cfg.model_path(&cfg.models.en_pack))?;
        let vad_bytes = fs::read(cfg.model_path(&cfg.models.vad))?;
        let para_bytes = if cfg.arbiter.enable_tinypar {
            fs::read(cfg.model_path(&cfg.models.tinypar)).ok()
        } else {
            None
        };

        let threads = cfg.models.threads.max(1);
        let half_threads = (threads / 2).max(1);

        let mut ar_models = Models::load(Files {
            asr: &ar_bytes,
            vad: &vad_bytes,
        })
        .map_err(|e| anyhow::anyhow!("failed loading Arabic model: {e}"))?;
        ar_models.set_threads(half_threads);
        if let Some(ref p) = para_bytes {
            let _ = ar_models.set_para(Some(p));
        }

        let mut en_models = Models::load(Files {
            asr: &en_bytes,
            vad: &vad_bytes,
        })
        .map_err(|e| anyhow::anyhow!("failed loading English model: {e}"))?;
        en_models.set_threads(half_threads);
        if let Some(ref p) = para_bytes {
            let _ = en_models.set_para(Some(p));
        }

        let lid_model = match fs::read(cfg.model_path(&cfg.models.lid)) {
            Ok(bytes) => {
                let mut m = LidModel::from_bytes(&bytes)
                    .map_err(|e| anyhow::anyhow!("failed loading tinylid: {e}"))?;
                let _ = m.set_vad(&vad_bytes);
                m.set_threads(half_threads);
                Some(m)
            }
            Err(_) => None,
        };

        Ok(Self {
            ar_models: Arc::new(ar_models),
            en_models: Arc::new(en_models),
            lid_model,
            cfg: cfg.clone(),
        })
    }

    pub fn detect_lid(&self, pcm_16k: &[f32]) -> LidScores {
        let Some(ref lid) = self.lid_model else {
            return LidScores { p_ar: 0.5, p_en: 0.5 };
        };
        if pcm_16k.len() < 1600 {
            return LidScores { p_ar: 0.5, p_en: 0.5 };
        }
        let speech_buf = lid.speech(pcm_16k).unwrap_or_default();
        let target = if speech_buf.len() >= 2400 {
            &speech_buf[..]
        } else {
            pcm_16k
        };
        let probs = lid.predict_parallel(target, LidMode::Fast);
        let restricted = lid.restrict(&probs, &["ar", "en"]);
        let mut p_ar = 0.0f32;
        let mut p_en = 0.0f32;
        for (i, code) in lid.languages().iter().enumerate() {
            if let Some(&p) = restricted.get(i) {
                if code.eq_ignore_ascii_case("ar") {
                    p_ar += p;
                } else if code.eq_ignore_ascii_case("en") {
                    p_en += p;
                }
            }
        }
        let sum = p_ar + p_en;
        if sum > 0.0 {
            LidScores {
                p_ar: p_ar / sum,
                p_en: p_en / sum,
            }
        } else {
            LidScores { p_ar: 0.5, p_en: 0.5 }
        }
    }

    /// Transcribes a complete 16 kHz mono recording by segmenting on VAD pauses and running
    /// Arabic, English, and tinylid simultaneously on every speech segment.
    pub fn transcribe_file(&self, pcm_16k: &[f32]) -> MergedSegment {
        let total_ms = (pcm_16k.len() as u64 * 1000) / 16_000;
        if pcm_16k.len() < 800 {
            return MergedSegment {
                text: String::new(),
                lang: Lang::Ar,
                words: Vec::new(),
                duration_ms: total_ms,
            };
        }

        // Segment long recordings by Silero VAD speech ranges so language switching across turns works accurately.
        let ranges = self
            .lid_model
            .as_ref()
            .and_then(|l| l.speech_ranges(pcm_16k))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec![(0, pcm_16k.len())]);

        // Group closely adjacent speech spans (gap < 0.8s, chunk <= 18s) for good context.
        let grouped = group_ranges(&ranges, 12_800, 288_000);
        let mut arbiter = CodeSwitchArbiter::new(self.cfg.arbiter.clone());
        let mut all_words = Vec::new();
        let mut parts = Vec::new();
        let mut saw_ar = false;
        let mut saw_en = false;

        for (s, e) in grouped {
            let seg_audio = &pcm_16k[s..e];
            let offset_ms = (s as u64 * 1000) / 16_000;
            let seg_ms = ((e - s) as u64 * 1000) / 16_000;
            let beam = if self.cfg.arbiter.enable_second_pass {
                DEFAULT_BEAM
            } else {
                1
            };

            let (ar_hyp, en_hyp, lid) = thread::scope(|scope| {
                let h_ar = scope.spawn(|| {
                    let mut words = Vec::new();
                    let tr = Transcription::new(&self.ar_models, seg_audio, &["ar"], beam);
                    for piece in tr {
                        words.extend(piece);
                    }
                    build_hypothesis(words, Lang::Ar, offset_ms, seg_ms)
                });
                let h_en = scope.spawn(|| {
                    let mut words = Vec::new();
                    let tr = Transcription::new(&self.en_models, seg_audio, &["en"], beam);
                    for piece in tr {
                        words.extend(piece);
                    }
                    build_hypothesis(words, Lang::En, offset_ms, seg_ms)
                });
                let lid = self.detect_lid(seg_audio);
                (
                    h_ar.join().unwrap_or_default(),
                    h_en.join().unwrap_or_default(),
                    lid,
                )
            });

            let merged = arbiter.merge(&ar_hyp, &en_hyp, lid, seg_ms);
            if !merged.text.trim().is_empty() {
                if merged.lang == Lang::Ar || merged.lang == Lang::Mix {
                    saw_ar = true;
                }
                if merged.lang == Lang::En || merged.lang == Lang::Mix {
                    saw_en = true;
                }
                parts.push(merged.text);
                all_words.extend(merged.words);
            }
        }

        let lang = match (saw_ar, saw_en) {
            (true, true) => Lang::Mix,
            (false, true) => Lang::En,
            _ => Lang::Ar,
        };

        MergedSegment {
            text: format_paragraphs(&parts),
            lang,
            words: all_words,
            duration_ms: total_ms,
        }
    }

    pub fn new_live_session(&self) -> LiveDualSession<'_> {
        let beam = if self.cfg.arbiter.enable_second_pass {
            DEFAULT_BEAM
        } else {
            1
        };
        let ar_worker = spawn_session_worker(self.ar_models.clone(), "ar", beam);
        let en_worker = spawn_session_worker(self.en_models.clone(), "en", beam);
        LiveDualSession {
            engine: self,
            ar_worker: Some(ar_worker),
            en_worker: Some(en_worker),
            arbiter: CodeSwitchArbiter::new(self.cfg.arbiter.clone()),
            ar_committed: Vec::new(),
            en_committed: Vec::new(),
            ar_partial: Vec::new(),
            en_partial: Vec::new(),
            audio_turn_16k: Vec::new(),
            last_lid: LidScores { p_ar: 0.5, p_en: 0.5 },
            samples_since_lid: 0,
        }
    }
}

enum WorkerCmd {
    Push(Arc<Vec<f32>>),
    Finish,
}

struct SessionWorker {
    tx: Sender<WorkerCmd>,
    rx: Receiver<Vec<Event>>,
    handle: thread::JoinHandle<()>,
}

fn spawn_session_worker(models: Arc<Models>, lang: &'static str, beam: usize) -> SessionWorker {
    let (cmd_tx, cmd_rx) = bounded::<WorkerCmd>(8);
    let (ev_tx, ev_rx) = bounded::<Vec<Event>>(8);
    let handle = thread::spawn(move || {
        let opt = Options {
            beam,
            ..Options::default()
        };
        let mut sess = Session::new(&models, &[lang], opt);
        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                WorkerCmd::Push(chunk) => {
                    let events = sess.push(&chunk);
                    let _ = ev_tx.send(events);
                }
                WorkerCmd::Finish => {
                    let events = sess.finish();
                    let _ = ev_tx.send(events);
                    break;
                }
            }
        }
    });
    SessionWorker {
        tx: cmd_tx,
        rx: ev_rx,
        handle,
    }
}

pub struct LiveDualUpdate {
    pub partial_text: String,
    pub partial_lang: Lang,
    pub committed: Option<MergedSegment>,
}

pub struct LiveDualSession<'m> {
    engine: &'m DualAsrEngine,
    ar_worker: Option<SessionWorker>,
    en_worker: Option<SessionWorker>,
    arbiter: CodeSwitchArbiter,
    ar_committed: Vec<Word>,
    en_committed: Vec<Word>,
    ar_partial: Vec<Word>,
    en_partial: Vec<Word>,
    audio_turn_16k: Vec<f32>,
    last_lid: LidScores,
    samples_since_lid: usize,
}

impl<'m> LiveDualSession<'m> {
    pub fn push(&mut self, pcm_16k: &[f32]) -> LiveDualUpdate {
        self.audio_turn_16k.extend_from_slice(pcm_16k);
        // Keep last 8 seconds for fast incremental language ID
        if self.audio_turn_16k.len() > 16_000 * 8 {
            let drain = self.audio_turn_16k.len() - 16_000 * 8;
            self.audio_turn_16k.drain(..drain);
        }
        self.samples_since_lid += pcm_16k.len();

        let shared = Arc::new(pcm_16k.to_vec());
        if let Some(ref w) = self.ar_worker {
            let _ = w.tx.send(WorkerCmd::Push(shared.clone()));
        }
        if let Some(ref w) = self.en_worker {
            let _ = w.tx.send(WorkerCmd::Push(shared));
        }

        let ev_ar = self
            .ar_worker
            .as_ref()
            .and_then(|w| w.rx.recv().ok())
            .unwrap_or_default();
        let ev_en = self
            .en_worker
            .as_ref()
            .and_then(|w| w.rx.recv().ok())
            .unwrap_or_default();

        let mut turn_ended = false;
        self.apply_events(ev_ar, true, &mut turn_ended);
        self.apply_events(ev_en, false, &mut turn_ended);

        if self.samples_since_lid >= 16_000 || turn_ended {
            self.last_lid = self.engine.detect_lid(&self.audio_turn_16k);
            self.samples_since_lid = 0;
        }

        let partial_ar = build_hypothesis(self.ar_partial.clone(), Lang::Ar, 0, 1000);
        let partial_en = build_hypothesis(self.en_partial.clone(), Lang::En, 0, 1000);
        let partial_merged = self.arbiter.clone().merge(&partial_ar, &partial_en, self.last_lid, 1000);

        let committed = if turn_ended && (!self.ar_committed.is_empty() || !self.en_committed.is_empty()) {
            let ar_w = std::mem::take(&mut self.ar_committed);
            let en_w = std::mem::take(&mut self.en_committed);
            self.ar_partial.clear();
            self.en_partial.clear();
            let dur_ms = (self.audio_turn_16k.len() as u64 * 1000) / 16_000;
            let ar_h = build_hypothesis(ar_w, Lang::Ar, 0, dur_ms);
            let en_h = build_hypothesis(en_w, Lang::En, 0, dur_ms);
            let m = self.arbiter.merge(&ar_h, &en_h, self.last_lid, dur_ms);
            self.audio_turn_16k.clear();
            if m.text.trim().is_empty() { None } else { Some(m) }
        } else {
            None
        };

        LiveDualUpdate {
            partial_text: partial_merged.text,
            partial_lang: partial_merged.lang,
            committed,
        }
    }

    pub fn finish(&mut self) -> Option<MergedSegment> {
        let mut ev_ar = Vec::new();
        let mut ev_en = Vec::new();
        if let Some(ref w) = self.ar_worker {
            let _ = w.tx.send(WorkerCmd::Finish);
        }
        if let Some(ref w) = self.en_worker {
            let _ = w.tx.send(WorkerCmd::Finish);
        }
        if let Some(w) = self.ar_worker.take() {
            ev_ar = w.rx.recv().unwrap_or_default();
            let _ = w.handle.join();
        }
        if let Some(w) = self.en_worker.take() {
            ev_en = w.rx.recv().unwrap_or_default();
            let _ = w.handle.join();
        }

        let mut ended = false;
        self.apply_events(ev_ar, true, &mut ended);
        self.apply_events(ev_en, false, &mut ended);

        // Fallback: if nothing was formally committed, preserve any partial words heard so far.
        if self.ar_committed.is_empty() && !self.ar_partial.is_empty() {
            self.ar_committed = std::mem::take(&mut self.ar_partial);
        }
        if self.en_committed.is_empty() && !self.en_partial.is_empty() {
            self.en_committed = std::mem::take(&mut self.en_partial);
        }

        if self.ar_committed.is_empty() && self.en_committed.is_empty() {
            return None;
        }
        let lid = self.engine.detect_lid(&self.audio_turn_16k);
        let dur_ms = (self.audio_turn_16k.len() as u64 * 1000) / 16_000;
        let ar_h = build_hypothesis(std::mem::take(&mut self.ar_committed), Lang::Ar, 0, dur_ms);
        let en_h = build_hypothesis(std::mem::take(&mut self.en_committed), Lang::En, 0, dur_ms);
        let m = self.arbiter.merge(&ar_h, &en_h, lid, dur_ms);
        if m.text.trim().is_empty() { None } else { Some(m) }
    }

    fn apply_events(&mut self, events: Vec<Event>, is_ar: bool, turn_ended: &mut bool) {
        for ev in events {
            match ev {
                Event::Commit(ws) => {
                    if is_ar {
                        self.ar_committed.extend(ws);
                    } else {
                        self.en_committed.extend(ws);
                    }
                    *turn_ended = true;
                }
                Event::Replace(ws) => {
                    if is_ar {
                        self.ar_committed = ws;
                    } else {
                        self.en_committed = ws;
                    }
                }
                Event::Partial { open, tail } => {
                    let mut combined = open;
                    combined.extend(tail);
                    if is_ar {
                        self.ar_partial = combined;
                    } else {
                        self.en_partial = combined;
                    }
                }
                Event::Eou { p, .. } => {
                    if p > 0.65 {
                        *turn_ended = true;
                    }
                }
                Event::Language(_) => {}
            }
        }
    }
}

fn words_to_string(words: &[Word]) -> String {
    let mut out = String::new();
    for w in words {
        if !out.is_empty() && !w.join && !w.text.starts_with('\n') {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out.trim().to_string()
}

fn build_hypothesis(words: Vec<Word>, lang: Lang, offset_ms: u64, seg_ms: u64) -> EngineHypothesis {
    let raw_text = words_to_string(&words);
    let text = match lang {
        Lang::En => filter_latin_english(&raw_text),
        _ => raw_text,
    };

    let conf = estimate_confidence(&text, lang, seg_ms);
    let stamps: Vec<WordStamp> = words
        .into_iter()
        .filter_map(|w| {
            let cleaned = match lang {
                Lang::En => filter_latin_english(&w.text),
                _ => w.text.trim().to_string(),
            };
            if cleaned.is_empty() {
                return None;
            }
            Some(WordStamp {
                text: cleaned,
                start_ms: offset_ms + (w.start.max(0.0) * 1000.0) as u64,
                end_ms: offset_ms + (w.end.max(0.0) * 1000.0) as u64,
                confidence: conf,
                lang,
            })
        })
        .collect();

    EngineHypothesis {
        text,
        words: stamps,
        avg_confidence: conf,
    }
}

/// Estimates stream confidence from script alignment and speech-rate plausibility.
fn estimate_confidence(text: &str, lang: Lang, seg_ms: u64) -> f32 {
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() {
        return 0.0;
    }
    let matching = chars
        .iter()
        .filter(|&&c| match lang {
            Lang::Ar => ('\u{0600}'..='\u{06FF}').contains(&c) || ('\u{0750}'..='\u{077F}').contains(&c) || c.is_ascii_digit(),
            Lang::En => c.is_ascii_alphanumeric(),
            _ => true,
        })
        .count() as f32;
    let script_ratio = matching / chars.len() as f32;
    let secs = (seg_ms as f32 / 1000.0).max(0.4);
    let cps = chars.len() as f32 / secs;
    // Typical conversational speech is ~4–22 non-space chars/sec
    let rate_score = if (2.5..=26.0).contains(&cps) { 0.9 } else { 0.55 };
    (0.65 * script_ratio + 0.35 * rate_score).clamp(0.0, 1.0)
}

fn group_ranges(ranges: &[(usize, usize)], max_gap: usize, max_len: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &(s, e) in ranges {
        if let Some(last) = out.last_mut() {
            if s.saturating_sub(last.1) <= max_gap && e.saturating_sub(last.0) <= max_len {
                last.1 = e;
                continue;
            }
        }
        out.push((s, e));
    }
    out
}

fn format_paragraphs(parts: &[String]) -> String {
    let mut out = String::new();
    for p in parts {
        let t = p.trim();
        if t.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(t);
    }
    out
}
