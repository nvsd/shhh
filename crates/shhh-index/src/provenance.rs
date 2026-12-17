//! Live span-level provenance for Shhh's amber AI drafts (*The HaLLMark Effect*, CHI 2024).
//!
//! Instead of a single boolean `ai: bool`, tracks which exact character slices were written by
//! AI vs. edited by the human — so as you tweak an amber draft in Mini Mode, only the words you
//! rewrite fade smoothly from amber to normal text.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanOrigin {
    AiDraft,
    Human,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvenanceSpan {
    pub origin: SpanOrigin,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvenanceDoc {
    pub spans: Vec<ProvenanceSpan>,
}

impl ProvenanceDoc {
    pub fn from_ai(text: impl Into<String>) -> Self {
        let t = text.into();
        if t.is_empty() {
            Self::default()
        } else {
            Self { spans: vec![ProvenanceSpan { origin: SpanOrigin::AiDraft, text: t }] }
        }
    }

    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for s in &self.spans {
            out.push_str(&s.text);
        }
        out
    }

    /// Fraction of characters still originating from AI (`0.0..=1.0`).
    pub fn ai_ratio(&self) -> f32 {
        let mut total = 0usize;
        let mut ai = 0usize;
        for s in &self.spans {
            let n = s.text.chars().count();
            total += n;
            if s.origin == SpanOrigin::AiDraft {
                ai += n;
            }
        }
        if total == 0 { 0.0 } else { ai as f32 / total as f32 }
    }

    /// Replaces byte range `start..end` with human-typed `replacement`, splitting any AI span cleanly.
    pub fn apply_human_edit(&mut self, start: usize, end: usize, replacement: &str) {
        let full = self.plain_text();
        let len = full.len();
        let start = start.min(len);
        let end = end.min(len).max(start);

        let mut next: Vec<ProvenanceSpan> = Vec::new();
        let mut cursor = 0usize;
        let mut inserted = false;

        for span in &self.spans {
            let s_end = cursor + span.text.len();

            if s_end <= start {
                next.push(span.clone());
            } else if cursor >= end {
                if !inserted {
                    if !replacement.is_empty() {
                        next.push(ProvenanceSpan {
                            origin: SpanOrigin::Human,
                            text: replacement.to_owned(),
                        });
                    }
                    inserted = true;
                }
                next.push(span.clone());
            } else {
                // Prefix before `start`
                if start > cursor {
                    next.push(ProvenanceSpan {
                        origin: span.origin,
                        text: span.text[..(start - cursor)].to_owned(),
                    });
                }
                if !inserted {
                    if !replacement.is_empty() {
                        next.push(ProvenanceSpan {
                            origin: SpanOrigin::Human,
                            text: replacement.to_owned(),
                        });
                    }
                    inserted = true;
                }
                // Suffix after `end`
                if end < s_end {
                    next.push(ProvenanceSpan {
                        origin: span.origin,
                        text: span.text[(end - cursor)..].to_owned(),
                    });
                }
            }
            cursor = s_end;
        }

        if !inserted && !replacement.is_empty() {
            next.push(ProvenanceSpan {
                origin: SpanOrigin::Human,
                text: replacement.to_owned(),
            });
        }

        // Coalesce adjacent spans with identical origin
        self.spans.clear();
        for sp in next {
            if sp.text.is_empty() {
                continue;
            }
            if let Some(last) = self.spans.last_mut() {
                if last.origin == sp.origin {
                    last.text.push_str(&sp.text);
                    continue;
                }
            }
            self.spans.push(sp);
        }
    }
}
