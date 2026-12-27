//! BM25 retrieval over knowledge units.
//!
//! The index maps documents by position in the store's unit vector, so it is
//! rebuilt whenever the vector changes. It is persisted to disk as a cache and
//! rebuilt from scratch if it does not match the current unit count.

use std::collections::BTreeMap;

use cortex_core::error::{Error, Result};
use cortex_core::json::Json;
use cortex_core::unit::KnowledgeUnit;

use crate::text::tokenize;

const K1: f64 = 1.2;
const B: f64 = 0.75;

#[derive(Debug, Clone, Default)]
pub struct Index {
    pub postings: BTreeMap<String, Vec<(usize, u32)>>,
    pub doc_len: Vec<u32>,
    pub avg_len: f64,
}

pub struct ScoredHit<'a> {
    pub unit: &'a KnowledgeUnit,
    pub score: f64,
}

impl Index {
    pub fn build(units: &[KnowledgeUnit]) -> Index {
        let mut postings: BTreeMap<String, Vec<(usize, u32)>> = BTreeMap::new();
        let mut doc_len: Vec<u32> = Vec::with_capacity(units.len());
        let mut total: u64 = 0;
        for (i, u) in units.iter().enumerate() {
            let mut tokens = tokenize(&u.title);
            tokens.extend(tokenize(&u.body));
            tokens.extend(tokenize(&u.tags.join(" ")));
            let mut tf: BTreeMap<String, u32> = BTreeMap::new();
            for t in &tokens {
                *tf.entry(t.clone()).or_insert(0) += 1;
            }
            doc_len.push(tokens.len() as u32);
            total += tokens.len() as u64;
            for (term, count) in tf {
                postings.entry(term).or_default().push((i, count));
            }
        }
        let avg_len = if units.is_empty() {
            0.0
        } else {
            total as f64 / units.len() as f64
        };
        Index {
            postings,
            doc_len,
            avg_len,
        }
    }

    /// Add one document without rebuilding the whole index.
    pub fn push(&mut self, unit: &KnowledgeUnit) {
        let i = self.doc_len.len();
        let mut tokens = tokenize(&unit.title);
        tokens.extend(tokenize(&unit.body));
        tokens.extend(tokenize(&unit.tags.join(" ")));
        let mut tf: BTreeMap<String, u32> = BTreeMap::new();
        for t in &tokens {
            *tf.entry(t.clone()).or_insert(0) += 1;
        }
        self.doc_len.push(tokens.len() as u32);
        let total: u64 = self.doc_len.iter().map(|&d| d as u64).sum();
        self.avg_len = total as f64 / self.doc_len.len() as f64;
        for (term, count) in tf {
            self.postings.entry(term).or_default().push((i, count));
        }
    }

    pub fn is_compatible(&self, units: &[KnowledgeUnit]) -> bool {
        self.doc_len.len() == units.len()
    }

    pub fn search<'a>(
        &self,
        units: &'a [KnowledgeUnit],
        query: &str,
        limit: usize,
    ) -> Vec<ScoredHit<'a>> {
        let terms = tokenize(query);
        if terms.is_empty() || units.is_empty() {
            return Vec::new();
        }
        let n = units.len() as f64;
        let mut scores: Vec<f64> = vec![0.0; units.len()];
        for term in terms {
            let Some(posting) = self.postings.get(&term) else {
                continue;
            };
            let df = posting.len() as f64;
            let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
            for &(doc, tf) in posting {
                let dl = self.doc_len.get(doc).copied().unwrap_or(0) as f64;
                let denom = tf as f64
                    + K1 * (1.0 - B + B * (if self.avg_len > 0.0 { dl / self.avg_len } else { 0.0 }));
                if denom == 0.0 {
                    continue;
                }
                scores[doc] += idf * (tf as f64 * (K1 + 1.0)) / denom;
            }
        }
        let mut hits: Vec<ScoredHit<'a>> = scores
            .iter()
            .enumerate()
            .filter(|(_, s)| **s > 0.0)
            .map(|(i, s)| ScoredHit {
                unit: &units[i],
                score: *s,
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        hits.truncate(limit);
        hits
    }

    pub fn to_json(&self) -> Json {
        let mut pairs: Vec<Json> = Vec::new();
        for (term, posting) in &self.postings {
            let docs: Vec<Json> = posting
                .iter()
                .map(|(d, tf)| Json::arr(vec![Json::u(*d as u64), Json::u(*tf as u64)]))
                .collect();
            pairs.push(Json::arr(vec![Json::s(term.clone()), Json::arr(docs)]));
        }
        Json::obj(vec![
            (
                "postings",
                Json::arr(pairs),
            ),
            (
                "doc_len",
                Json::arr(self.doc_len.iter().map(|d| Json::u(*d as u64)).collect()),
            ),
            ("avg_len", Json::f(self.avg_len)),
        ])
    }

    pub fn from_json(v: &Json) -> Result<Index> {
        let mut postings: BTreeMap<String, Vec<(usize, u32)>> = BTreeMap::new();
        if let Some(arr) = v.get("postings").and_then(|x| x.as_arr()) {
            for pair in arr {
                let parts = pair.as_arr().ok_or_else(|| Error::Json("bad posting".into()))?;
                if parts.len() != 2 {
                    return Err(Error::Json("bad posting arity".into()));
                }
                let term = parts[0]
                    .as_str()
                    .ok_or_else(|| Error::Json("bad posting term".into()))?
                    .to_string();
                let docs = parts[1]
                    .as_arr()
                    .ok_or_else(|| Error::Json("bad posting docs".into()))?;
                let mut list = Vec::new();
                for d in docs {
                    let dp = d.as_arr().ok_or_else(|| Error::Json("bad doc pair".into()))?;
                    if dp.len() != 2 {
                        return Err(Error::Json("bad doc pair arity".into()));
                    }
                    list.push((
                        dp[0].as_usize().ok_or_else(|| Error::Json("bad doc idx".into()))?,
                        dp[1].as_u32().ok_or_else(|| Error::Json("bad doc tf".into()))?,
                    ));
                }
                postings.insert(term, list);
            }
        }
        let doc_len: Vec<u32> = v
            .get("doc_len")
            .and_then(|x| x.as_arr())
            .map(|a| a.iter().filter_map(|d| d.as_u32()).collect())
            .unwrap_or_default();
        let avg_len = v.get("avg_len").and_then(|x| x.as_f64()).unwrap_or(0.0);
        Ok(Index {
            postings,
            doc_len,
            avg_len,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::tokenize;
    use cortex_core::id::Id;
    use cortex_core::provenance::{OriginKind, Provenance};
    use cortex_core::unit::{KnowledgeKind, KnowledgeUnit};

    fn mk(title: &str, body: &str) -> KnowledgeUnit {
        let mut u = KnowledgeUnit::new(
            Id("p".into()),
            KnowledgeKind::Fact,
            title,
            body,
            Provenance::new(OriginKind::UserInput, "user", title, "test"),
        );
        u.tags = vec!["rust".into()];
        u
    }

    #[test]
    fn ranks_relevant_first() {
        let units = vec![
            mk("Cooking pasta", "Boil water, add salt, drain."),
            mk("Rust borrow checker", "The borrow checker enforces ownership at compile time."),
            mk("Rust async", "Async tasks are polled by an executor."),
        ];
        let idx = Index::build(&units);
        let hits = idx.search(&units, "rust borrow", 2);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].unit.title, "Rust borrow checker");
        assert!(hits[0].score > hits[1].score);
    }

    #[test]
    fn empty_query_returns_nothing() {
        let units = vec![mk("a", "b")];
        let idx = Index::build(&units);
        assert!(idx.search(&units, "the of", 5).is_empty());
    }

    #[test]
    fn index_roundtrip() {
        let units = vec![mk("alpha", "beta gamma"), mk("delta", "epsilon")];
        let idx = Index::build(&units);
        let back = Index::from_json(&idx.to_json()).unwrap();
        assert!(back.is_compatible(&units));
        assert_eq!(back.search(&units, "gamma", 5).len(), 1);
    }

    #[test]
    fn tokenize_is_pure() {
        assert_eq!(tokenize("Rust"), tokenize("rust"));
    }
}
