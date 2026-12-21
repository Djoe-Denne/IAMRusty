//! Bounded, query-biased extractive summarization. Sentence embeddings are
//! sparse binary vectors in a message-local vocabulary. No external model,
//! shared vocabulary or plaintext index survives the operation.
use super::{invalid, unavailable, ApplicationError};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize as _, Zeroizing};

const MAX_TERMS: usize = 128;
const MAX_SENTENCES: usize = 24;

#[derive(Serialize, Deserialize)]
pub(super) struct Index(Vec<String>);

#[derive(Serialize, Deserialize)]
pub(super) struct Embedding(Vec<Vec<u8>>);

impl Drop for Index {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl Drop for Embedding {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

fn sentences(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive(['.', '!', '?', '\n', '。', '！', '？'])
        .map(str::trim)
        .filter(|s| s.chars().any(char::is_alphanumeric))
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
}

impl Index {
    fn position(&self, word: &str) -> Option<u8> {
        self.0
            .iter()
            .position(|term| term == word)
            .and_then(|pos| u8::try_from(pos).ok())
    }

    pub(super) fn matches(&self, query: &str) -> Result<bool, ApplicationError> {
        let mut terms = words(query).peekable();
        if terms.peek().is_none() {
            return Err(invalid());
        }
        Ok(terms.all(|word| self.position(&Zeroizing::new(word)).is_some()))
    }
}

pub(super) fn analyze(text: &str) -> Result<(Index, Embedding), ApplicationError> {
    let mut index = Index(Vec::new());
    let mut vectors = Embedding(Vec::new());
    let mut count = 0;
    for sentence in sentences(text) {
        if vectors.0.len() == MAX_SENTENCES {
            return Err(invalid());
        }
        let mut vector = Vec::new();
        for word in words(sentence) {
            let mut word = Zeroizing::new(word);
            count += 1;
            if count > MAX_TERMS {
                return Err(invalid());
            }
            let id = if let Some(id) = index.position(&word) {
                id
            } else {
                let id = u8::try_from(index.0.len()).map_err(|_| invalid())?;
                index.0.push(std::mem::take(&mut *word));
                id
            };
            vector.push(id);
        }
        vector.sort_unstable();
        vector.dedup();
        vectors.0.push(vector);
    }
    if vectors.0.is_empty() {
        return Err(invalid());
    }
    Ok((index, vectors))
}

fn overlap(left: &[u8], right: &[u8]) -> f64 {
    left.iter()
        .filter(|term| right.contains(term))
        .fold(0.0, |sum, _| sum + 1.0)
}

fn normalize(weights: &mut [f64]) {
    let total: f64 = weights.iter().sum();
    if total > 0.0 {
        for weight in weights {
            *weight /= total;
        }
    }
}

// Weighted sentence graph with personalized teleportation. A disconnected
// sentence redistributes its mass according to the same query prior.
fn rank(vectors: &[Vec<u8>], query: &[u8]) -> usize {
    let mut prior = Zeroizing::new(
        vectors
            .iter()
            .map(|v| 4.0_f64.mul_add(overlap(v, query), 1.0))
            .collect::<Vec<_>>(),
    );
    normalize(&mut prior);
    let mut edges = Zeroizing::new(Vec::new());
    for (i, vector) in vectors.iter().enumerate() {
        let mut row: Vec<_> = vectors
            .iter()
            .enumerate()
            .map(
                |(j, other)| {
                    if i == j {
                        0.0
                    } else {
                        overlap(vector, other)
                    }
                },
            )
            .collect();
        if row.iter().all(|weight| *weight == 0.0) {
            row.copy_from_slice(&prior);
        }
        normalize(&mut row);
        edges.push(row);
    }
    let mut scores = prior.clone();
    for _ in 0..20 {
        let mut next = Zeroizing::new(prior.iter().map(|p| p * 0.15).collect::<Vec<_>>());
        for (row, score) in edges.iter().zip(scores.iter()) {
            for (dest, weight) in next.iter_mut().zip(row) {
                *dest += 0.85 * score * weight;
            }
        }
        scores = next;
    }
    (1..scores.len()).fold(0, |best, i| if scores[i] > scores[best] { i } else { best })
}

pub(super) fn summarize(
    text: &str,
    index: &Index,
    embedding: &Embedding,
    question: &str,
) -> Result<String, ApplicationError> {
    let candidates: Vec<_> = sentences(text).collect();
    let vectors = &embedding.0;
    if !(1..=MAX_SENTENCES).contains(&candidates.len())
        || !(1..=MAX_TERMS).contains(&index.0.len())
        || candidates.len() != vectors.len()
        || vectors.iter().any(|row| {
            row.is_empty()
                || row.windows(2).any(|p| p[0] >= p[1])
                || row.iter().any(|v| usize::from(*v) >= index.0.len())
        })
    {
        return Err(unavailable());
    }
    let query = Zeroizing::new(
        words(question)
            .filter_map(|word| index.position(&Zeroizing::new(word)))
            .collect::<Vec<_>>(),
    );
    Ok(candidates[rank(vectors, &query)].to_owned())
}

#[cfg(test)]
mod tests {
    use super::{analyze, summarize, MAX_SENTENCES, MAX_TERMS};

    #[test]
    fn a_private_vocabulary_handles_case_and_rejects_empty_or_oversized_input() {
        let (index, _) = analyze("Une Équipe. Travail partagé.").unwrap();
        assert!(index.matches("équipe TRAVAIL").unwrap());
        assert!(!index.matches("équipe privée").unwrap());
        assert!(index.matches("?!").is_err());
        assert!(analyze("...").is_err());
        assert!(analyze(&"a.".repeat(MAX_SENTENCES)).is_ok());
        assert!(analyze(&"a.".repeat(MAX_SENTENCES + 1)).is_err());
        assert!(analyze(&"a ".repeat(MAX_TERMS + 1)).is_err());
    }

    #[test]
    fn query_and_graph_weights_select_existing_sentences_and_reject_wrong_dimensions() {
        let text = "The sentinel arrived. Blue flowers opened. Birds left.";
        let (index, mut vectors) = analyze(text).unwrap();
        assert_eq!(
            summarize(text, &index, &vectors, "flowers").unwrap(),
            "Blue flowers opened."
        );
        assert_eq!(
            summarize(text, &index, &vectors, "birds").unwrap(),
            "Birds left."
        );
        vectors.0[1].push(u8::MAX);
        assert!(summarize(text, &index, &vectors, "birds").is_err());
        vectors.0.clear();
        assert!(summarize(text, &index, &vectors, "birds").is_err());
        let connected = "Rain falls. Rain feeds rivers. Rivers flow.";
        let (index, embedding) = analyze(connected).unwrap();
        assert_eq!(
            summarize(connected, &index, &embedding, "water").unwrap(),
            "Rain feeds rivers."
        );
    }
}
