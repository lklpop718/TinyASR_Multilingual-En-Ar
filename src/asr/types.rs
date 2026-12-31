use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Ar,
    En,
    Mix,
    Note,
}

impl Lang {
    pub fn as_str(&self) -> &'static str {
        match self {
            Lang::Ar => "ar",
            Lang::En => "en",
            Lang::Mix => "mix",
            Lang::Note => "note",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordStamp {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub confidence: f32,
    pub lang: Lang,
}

#[derive(Debug, Clone, Default)]
pub struct EngineHypothesis {
    pub text: String,
    pub words: Vec<WordStamp>,
    pub avg_confidence: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LidScores {
    pub p_ar: f32,
    pub p_en: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergedSegment {
    pub text: String,
    pub lang: Lang,
    pub words: Vec<WordStamp>,
    pub duration_ms: u64,
}
