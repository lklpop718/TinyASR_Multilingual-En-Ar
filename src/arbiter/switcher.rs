use crate::asr::types::{EngineHypothesis, Lang, LidScores, MergedSegment, WordStamp};
use crate::config::ArbiterConfig;

/// Simultaneous dual-engine Arabic + English code-switching arbiter.
/// Combines tinylid probabilities, per-engine confidence, script sanity checks,
/// word-level timestamp alignment, and hysteresis to avoid rapid flipping.
#[derive(Debug, Clone)]
pub struct CodeSwitchArbiter {
    cfg: ArbiterConfig,
    last_lang: Lang,
    last_switch_ms: u64,
}

impl CodeSwitchArbiter {
    pub fn new(cfg: ArbiterConfig) -> Self {
        Self {
            cfg,
            last_lang: Lang::Ar,
            last_switch_ms: 0,
        }
    }

    pub fn merge(
        &mut self,
        ar: &EngineHypothesis,
        en: &EngineHypothesis,
        lid: LidScores,
        duration_ms: u64,
    ) -> MergedSegment {
        let ar_clean = ar.text.trim();
        let en_clean = filter_latin_english(&en.text);

        if ar_clean.is_empty() && en_clean.is_empty() {
            return MergedSegment {
                text: String::new(),
                lang: self.last_lang,
                words: Vec::new(),
                duration_ms,
            };
        }

        if en_clean.is_empty() {
            self.last_lang = Lang::Ar;
            return MergedSegment {
                text: ar_clean.to_string(),
                lang: Lang::Ar,
                words: ar.words.clone(),
                duration_ms,
            };
        }

        if ar_clean.is_empty() {
            self.last_lang = Lang::En;
            let en_words = filter_en_words(&en.words);
            return MergedSegment {
                text: en_clean,
                lang: Lang::En,
                words: en_words,
                duration_ms,
            };
        }

        // If both hypotheses have word-level timestamps and tinylid indicates a mixed utterance,
        // merge non-overlapping windows word-by-word so mid-sentence switching works cleanly.
        let en_words = filter_en_words(&en.words);
        let is_ambiguous_mix = (lid.p_ar - lid.p_en).abs() < 0.28
            && !ar.words.is_empty()
            && !en_words.is_empty();

        if is_ambiguous_mix {
            let merged_words = merge_by_time_window(&ar.words, &en_words, self.last_lang);
            let has_ar = merged_words.iter().any(|w| w.lang == Lang::Ar);
            let has_en = merged_words.iter().any(|w| w.lang == Lang::En);
            let text = join_words(&merged_words);
            let lang = match (has_ar, has_en) {
                (true, true) => Lang::Mix,
                (true, false) => Lang::Ar,
                (false, true) => Lang::En,
                (false, false) => self.last_lang,
            };
            if let Some(last) = merged_words.last() {
                self.last_lang = last.lang;
                self.last_switch_ms = last.end_ms;
            }
            return MergedSegment {
                text,
                lang,
                words: merged_words,
                duration_ms,
            };
        }

        let ar_script_bonus = if has_arabic_chars(ar_clean) { 0.08 } else { -0.15 };
        let en_script_bonus = if has_ascii_letters(&en_clean) { 0.08 } else { -0.15 };

        let score_ar = self.cfg.lid_weight * lid.p_ar
            + self.cfg.confidence_weight * ar.avg_confidence.clamp(0.0, 1.0)
            + ar_script_bonus;
        let score_en = self.cfg.lid_weight * lid.p_en
            + self.cfg.confidence_weight * en.avg_confidence.clamp(0.0, 1.0)
            + en_script_bonus;

        let chosen = if (score_ar - score_en).abs() < self.cfg.switch_margin
            && duration_ms < self.cfg.hysteresis_ms
        {
            self.last_lang
        } else if score_en > score_ar {
            Lang::En
        } else {
            Lang::Ar
        };

        self.last_lang = chosen;
        match chosen {
            Lang::En => MergedSegment {
                text: en_clean,
                lang: Lang::En,
                words: en_words,
                duration_ms,
            },
            _ => MergedSegment {
                text: ar_clean.to_string(),
                lang: Lang::Ar,
                words: ar.words.clone(),
                duration_ms,
            },
        }
    }
}

/// Ensures the English pack (e.g. `en-es-it-pt.tzf`) only passes English ASCII/punctuation tokens.
pub fn filter_latin_english(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let keep = ch.is_ascii_alphanumeric()
            || ch.is_ascii_whitespace()
            || matches!(
                ch,
                '.' | ',' | '?' | '!' | '\'' | '"' | '-' | ':' | ';' | '(' | ')' | '/'
            );
        if keep {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn filter_en_words(words: &[WordStamp]) -> Vec<WordStamp> {
    words
        .iter()
        .filter_map(|w| {
            let cleaned = filter_latin_english(&w.text);
            if cleaned.is_empty() {
                None
            } else {
                Some(WordStamp {
                    text: cleaned,
                    start_ms: w.start_ms,
                    end_ms: w.end_ms,
                    confidence: w.confidence,
                    lang: Lang::En,
                })
            }
        })
        .collect()
}

fn merge_by_time_window(ar_words: &[WordStamp], en_words: &[WordStamp], fallback: Lang) -> Vec<WordStamp> {
    let mut max_end = 0u64;
    for w in ar_words.iter().chain(en_words.iter()) {
        max_end = max_end.max(w.end_ms);
    }
    if max_end == 0 {
        return ar_words.to_vec();
    }

    // Group words into 1.2s buckets and pick the higher-confidence language per bucket.
    let bucket_ms = 1200u64;
    let mut out = Vec::new();
    let mut start = 0u64;
    let mut prev = fallback;

    while start <= max_end {
        let end = start + bucket_ms;
        let ar_slice: Vec<&WordStamp> = ar_words
            .iter()
            .filter(|w| w.start_ms >= start && w.start_ms < end)
            .collect();
        let en_slice: Vec<&WordStamp> = en_words
            .iter()
            .filter(|w| w.start_ms >= start && w.start_ms < end)
            .collect();

        let pick_ar = match (ar_slice.is_empty(), en_slice.is_empty()) {
            (false, true) => true,
            (true, false) => false,
            (true, true) => prev == Lang::Ar,
            (false, false) => {
                let c_ar = ar_slice.iter().map(|w| w.confidence).sum::<f32>() / ar_slice.len() as f32;
                let c_en = en_slice.iter().map(|w| w.confidence).sum::<f32>() / en_slice.len() as f32;
                if (c_ar - c_en).abs() < 0.06 {
                    prev == Lang::Ar
                } else {
                    c_ar > c_en
                }
            }
        };

        if pick_ar {
            prev = Lang::Ar;
            out.extend(ar_slice.into_iter().cloned());
        } else {
            prev = Lang::En;
            out.extend(en_slice.into_iter().cloned());
        }
        start = end;
    }

    out.sort_by_key(|w| w.start_ms);
    out
}

fn join_words(words: &[WordStamp]) -> String {
    words
        .iter()
        .map(|w| w.text.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_arabic_chars(s: &str) -> bool {
    s.chars()
        .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c) || ('\u{0750}'..='\u{077F}').contains(&c))
}

fn has_ascii_letters(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_arabic_when_lid_and_conf_favor_ar() {
        let mut arb = CodeSwitchArbiter::new(ArbiterConfig {
            lid_weight: 0.45,
            confidence_weight: 0.55,
            switch_margin: 0.12,
            hysteresis_ms: 450,
            enable_second_pass: true,
            enable_tinypar: true,
        });
        let ar = EngineHypothesis {
            text: "مرحبا بكم اليوم".into(),
            words: vec![],
            avg_confidence: 0.91,
        };
        let en = EngineHypothesis {
            text: "marhaba".into(),
            words: vec![],
            avg_confidence: 0.30,
        };
        let out = arb.merge(&ar, &en, LidScores { p_ar: 0.92, p_en: 0.08 }, 1500);
        assert_eq!(out.lang, Lang::Ar);
        assert_eq!(out.text, "مرحبا بكم اليوم");
    }

    #[test]
    fn merges_mixed_ar_and_en_by_timestamp() {
        let mut arb = CodeSwitchArbiter::new(ArbiterConfig {
            lid_weight: 0.45,
            confidence_weight: 0.55,
            switch_margin: 0.12,
            hysteresis_ms: 450,
            enable_second_pass: true,
            enable_tinypar: true,
        });
        let ar = EngineHypothesis {
            text: "اليوم عندنا اجتماع".into(),
            words: vec![
                WordStamp { text: "اليوم".into(), start_ms: 0, end_ms: 500, confidence: 0.92, lang: Lang::Ar },
                WordStamp { text: "عندنا".into(), start_ms: 500, end_ms: 1000, confidence: 0.90, lang: Lang::Ar },
                WordStamp { text: "ميتنق".into(), start_ms: 1300, end_ms: 2100, confidence: 0.40, lang: Lang::Ar },
            ],
            avg_confidence: 0.74,
        };
        let en = EngineHypothesis {
            text: "meeting".into(),
            words: vec![
                WordStamp { text: "lyom".into(), start_ms: 0, end_ms: 600, confidence: 0.25, lang: Lang::En },
                WordStamp { text: "meeting".into(), start_ms: 1300, end_ms: 2100, confidence: 0.94, lang: Lang::En },
            ],
            avg_confidence: 0.60,
        };
        let out = arb.merge(&ar, &en, LidScores { p_ar: 0.55, p_en: 0.45 }, 2200);
        assert_eq!(out.lang, Lang::Mix);
        assert_eq!(out.text, "اليوم عندنا meeting");
    }

    #[test]
    fn strips_non_latin_tokens_from_english_stream() {
        assert_eq!(filter_latin_english("Hello Привет world!"), "Hello world!");
    }
}
