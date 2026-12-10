//! Query terms and bounded spelling alternatives over the live FTS vocabulary.
use anyhow::Result;
use rapidfuzz::distance::osa;
use rusqlite::Connection;
use std::collections::BTreeSet;

const VOCABS: &[&str] = &[
    "tracks_terms",
    "artist_names_terms",
    "discs_terms",
    "playlists_terms",
    "roots_terms",
];
const MAX_CHARS: usize = 48;

pub(super) struct Terms {
    pub words: Vec<String>,
    alternatives: Vec<Vec<String>>,
}

impl Terms {
    pub fn new(text: &str) -> Self {
        // Preserve canonical equivalents through tokenization, including an
        // accent supplied as a separate combining character.
        let normalized = icu_normalizer::ComposingNormalizer::new_nfc().normalize(text);
        let words: Vec<_> = normalized
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .take(16)
            .map(|w| {
                w.chars()
                    .take(MAX_CHARS)
                    .flat_map(char::to_lowercase)
                    .collect()
            })
            .collect();
        Self {
            alternatives: vec![Vec::new(); words.len()],
            words,
        }
    }

    pub fn expand(&mut self, db: &Connection) -> Result<bool> {
        for (word, alternatives) in self.words.iter().zip(&mut self.alternatives) {
            let chars: Vec<_> = word.chars().collect();
            if chars.len() < 4 || chars.iter().all(|c| c.is_numeric()) {
                continue;
            }
            // Keep a known word intact when another part of a mixed query
            // needs correction. This also keeps similar real names apart.
            let mut observed = false;
            for vocab in VOCABS {
                if db
                    .prepare_cached(&format!("SELECT 1 FROM {vocab} WHERE term=?1"))?
                    .exists([word])?
                {
                    observed = true;
                    break;
                }
            }
            if observed {
                continue;
            }
            let prefix: String = chars[..2].iter().collect();
            let end = format!("{prefix}{}", char::MAX);
            let scorer = osa::BatchComparator::new(word.chars());
            let tolerance = if chars.len() >= 7 { 2 } else { 1 };
            let cutoff = osa::Args::default().score_cutoff(tolerance);
            let mut candidates = BTreeSet::new();
            for vocab in VOCABS {
                let mut stmt = db.prepare_cached(&format!(
                    "SELECT term FROM {vocab} WHERE term>=?1 AND term<?2 ORDER BY term LIMIT 384"
                ))?;
                for value in stmt.query_map((&prefix, &end), |r| r.get::<_, String>(0))? {
                    let value = value?;
                    if value.starts_with(word) || value.len() > MAX_CHARS * 4 {
                        continue;
                    }
                    if let Some(cost) = scorer.distance_with_args(value.chars(), &cutoff) {
                        candidates.insert((cost, value));
                    }
                }
            }
            // The prefix range cannot see an edit in its first two letters.
            // Seek the corresponding complete spellings through the vocabulary
            // key. Adjacent words can also be one remembered punctuated name.
            let mut probes = BTreeSet::new();
            if candidates.first().is_none_or(|(cost, _)| *cost > 1) {
                for index in 0..2 {
                    let mut omitted = chars.clone();
                    omitted.remove(index);
                    probes.insert(omitted.iter().collect::<String>());
                    let mut swapped = chars.clone();
                    swapped.swap(index, index + 1);
                    probes.insert(swapped.iter().collect());
                    if chars[index].is_ascii_alphabetic() {
                        for letter in 'a'..='z' {
                            let mut changed = chars.clone();
                            changed[index] = letter;
                            probes.insert(changed.iter().collect());
                            changed = chars.clone();
                            changed.insert(index, letter);
                            probes.insert(changed.iter().collect());
                        }
                    }
                }
            }
            probes.remove(word);
            let mut splits = Vec::new();
            for at in 1..chars.len() {
                let (left, right) = (
                    chars[..at].iter().collect::<String>(),
                    chars[at..].iter().collect::<String>(),
                );
                probes.insert(left.clone());
                probes.insert(right.clone());
                splits.push((left, right));
            }
            let arg = serde_json::to_string(&probes)?;
            let mut known = BTreeSet::new();
            for vocab in VOCABS {
                let mut stmt = db.prepare_cached(&format!(
                    "SELECT term FROM {vocab} WHERE term IN (SELECT value FROM json_each(?1))"
                ))?;
                for term in stmt.query_map([&arg], |r| r.get::<_, String>(0))? {
                    known.insert(term?);
                }
            }
            for term in &known {
                if scorer.distance_with_args(term.chars(), &osa::Args::default().score_cutoff(1))
                    == Some(1)
                {
                    candidates.insert((1, term.clone()));
                }
            }
            for (left, right) in splits {
                if known.contains(&left) && known.contains(&right) {
                    candidates.insert((1, format!("{left} {right}")));
                }
            }
            alternatives.extend(candidates.into_iter().take(6).map(|(_, word)| word));
        }
        Ok(self.alternatives.iter().any(|a| !a.is_empty()))
    }

    pub fn credit_spellings(&self, range: std::ops::Range<usize>) -> Vec<String> {
        let mut keys = BTreeSet::new();
        let words = &self.words[range.clone()];
        let mut add = |words: &[String]| {
            keys.insert(words.join(" "));
            if words.len() > 1 {
                keys.insert(words.join("-"));
                keys.insert(words.concat());
            }
        };
        add(words);
        for (i, index) in range.enumerate() {
            for correction in &self.alternatives[index] {
                let mut changed = words.to_vec();
                changed[i] = correction.clone();
                add(&changed);
            }
        }
        keys.into_iter().collect()
    }
    pub fn expression(&self, range: std::ops::Range<usize>) -> String {
        range
            .map(|i| {
                let mut terms = vec![format!("\"{}\"*", self.words[i])];
                terms.extend(
                    self.alternatives[i]
                        .iter()
                        .map(|s| format!("\"{}\"", s.replace('"', "\"\""))),
                );
                format!("({})", terms.join(" OR "))
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    }

    /// The field tier is comparable between different FTS tables. BM25 then
    /// orders rows from the same index with identical field evidence.
    pub fn field_tier(&self, column: &str) -> String {
        let groups: Vec<_> = self
            .words
            .iter()
            .zip(&self.alternatives)
            .map(|(w, alts)| {
                let matches: Vec<_> = std::iter::once(w)
                    .chain(alts)
                    .map(|s| format!("instr(lower({column}),'{}')>0", s.replace('\'', "''")))
                    .collect();
                format!("({})", matches.join(" OR "))
            })
            .collect();
        // A remembered run of words at the start of a name is stronger
        // evidence than the same words scattered across that name.
        let phrase = if self.words.len() > 1 {
            format!("WHEN instr(lower({column}),lower(?2))=1 THEN 40 + min(40,length({column})/4)")
        } else {
            String::new()
        };
        format!(
            "CASE WHEN {column}=?2 COLLATE NOCASE THEN 0 {phrase} WHEN {} THEN 100 + min(80,length({column})/4) WHEN {} THEN 200 ELSE 300 END",
            groups.join(" AND "),
            groups.join(" OR ")
        )
    }
}
