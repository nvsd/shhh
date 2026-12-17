//! `nucleo-matcher` Smith-Waterman fuzzy matcher for Shhh's 60fps Mini Mode `/` & `@` dropdown.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteKind {
    Command,
    Person,
    Thread,
}

#[derive(Clone, Debug)]
pub struct PaletteItem {
    pub id: String,
    pub kind: PaletteKind,
    pub label: String,
    pub subtitle: String,
}

#[derive(Clone, Debug)]
pub struct PaletteHit {
    pub id: String,
    pub kind: PaletteKind,
    pub label: String,
    pub subtitle: String,
    pub score: u32,
}

/// Fast fuzzy command & thread palette backed by Helix/Zed's `nucleo-matcher`.
pub struct MiniPalette {
    items: Vec<PaletteItem>,
    matcher: Matcher,
}

impl Default for MiniPalette {
    fn default() -> Self {
        Self::new()
    }
}

impl MiniPalette {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            matcher: Matcher::new(Config::DEFAULT),
        }
    }

    pub fn set_items(&mut self, items: Vec<PaletteItem>) {
        self.items = items;
    }

    pub fn push(&mut self, item: PaletteItem) {
        self.items.push(item);
    }

    /// Fuzzy-filters the palette, optionally scoped by `/` (Command) or `@` (Person) prefix.
    pub fn query(&mut self, raw: &str, limit: usize) -> Vec<PaletteHit> {
        if limit == 0 {
            return Vec::new();
        }
        let trimmed = raw.trim();
        let (kind_filter, needle) = if let Some(rest) = trimmed.strip_prefix('/') {
            (Some(PaletteKind::Command), rest.trim())
        } else if let Some(rest) = trimmed.strip_prefix('@') {
            (Some(PaletteKind::Person), rest.trim())
        } else {
            (None, trimmed)
        };

        if needle.is_empty() {
            return self
                .items
                .iter()
                .filter(|it| kind_filter.map_or(true, |k| it.kind == k))
                .take(limit)
                .map(|it| PaletteHit {
                    id: it.id.clone(),
                    kind: it.kind,
                    label: it.label.clone(),
                    subtitle: it.subtitle.clone(),
                    score: 1,
                })
                .collect();
        }

        let pattern = Pattern::parse(needle, CaseMatching::Ignore, Normalization::Smart);
        let mut buf = Vec::new();
        let mut hits: Vec<PaletteHit> = Vec::new();

        for it in &self.items {
            if let Some(k) = kind_filter {
                if it.kind != k {
                    continue;
                }
            }
            let haystack = format!("{} {}", it.label, it.subtitle);
            let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut self.matcher);
            if let Some(score) = score {
                hits.push(PaletteHit {
                    id: it.id.clone(),
                    kind: it.kind,
                    label: it.label.clone(),
                    subtitle: it.subtitle.clone(),
                    score,
                });
            }
        }

        hits.sort_by(|a, b| b.score.cmp(&a.score));
        hits.truncate(limit);
        hits
    }
}
