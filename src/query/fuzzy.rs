//! Allocation-free scoring against a reusable Unicode lower-case cache.
#[derive(Clone, Debug, Default)]
pub struct Candidate(String);
impl Candidate {
    pub fn new(text: &str) -> Self {
        Self(text.to_lowercase())
    }
}

#[derive(Clone, Debug)]
pub struct Pattern(Vec<String>);
impl Pattern {
    pub fn new(text: &str) -> Self {
        Self(text.split_whitespace().map(str::to_lowercase).collect())
    }
    pub fn score(&self, candidate: &Candidate) -> Option<i64> {
        self.0.iter().try_fold(0, |sum, word| {
            score_word(word, &candidate.0).map(|score| sum + score)
        })
    }
    /// Character positions of the same best matches used by the scorer.
    pub fn indices(&self, text: &str) -> Vec<usize> {
        let lower = text.to_lowercase();
        let original = text
            .chars()
            .enumerate()
            .flat_map(|(index, ch)| ch.to_lowercase().map(move |_| index))
            .collect::<Vec<_>>();
        let mut indices = Vec::new();
        for word in &self.0 {
            let Some((_, start)) = best_word(word, &lower) else {
                continue;
            };
            let mut wanted = word.chars().peekable();
            let first = lower[..start].chars().count();
            for (offset, ch) in lower[start..].chars().enumerate() {
                if wanted.peek() == Some(&ch) {
                    indices.push(original[first + offset]);
                    wanted.next();
                    if wanted.peek().is_none() {
                        break;
                    }
                }
            }
        }
        indices.sort_unstable();
        indices.dedup();
        indices
    }
}

fn boundary(previous: Option<char>, current: char) -> bool {
    previous.is_none_or(|previous| {
        matches!(previous, ' ' | '-' | '_' | '.' | '/')
            || (previous.is_alphabetic() && current.is_numeric())
            || (previous.is_numeric() && current.is_alphabetic())
    })
}

fn score_word(word: &str, candidate: &str) -> Option<i64> {
    best_word(word, candidate).map(|(score, _)| score)
}

fn best_word(word: &str, candidate: &str) -> Option<(i64, usize)> {
    let first = word.chars().next()?;
    let mut best = None;
    let mut previous = None;
    // Try each starting position, so an early loose match cannot hide a later
    // consecutive match. Iterators and scoring use no candidate-sized scratch.
    for (offset, current) in candidate.char_indices() {
        if current == first {
            let mut pattern = word.chars();
            pattern.next();
            let mut wanted = pattern.next();
            let mut score = 10 + if boundary(previous, current) { 15 } else { 0 };
            let mut consecutive = true;
            let mut prev = current;
            for ch in candidate[offset + current.len_utf8()..].chars() {
                let Some(next) = wanted else { break };
                if ch == next {
                    score += 10
                        + if consecutive { 20 } else { 0 }
                        + if boundary(Some(prev), ch) { 15 } else { 0 };
                    wanted = pattern.next();
                    consecutive = true;
                } else {
                    consecutive = false;
                }
                prev = ch;
            }
            if wanted.is_none() && best.is_none_or(|(old, _)| score > old) {
                best = Some((score, offset));
            }
        }
        previous = Some(current);
    }
    best.map(|(score, start)| {
        (
            score
                + if candidate.contains(word) { 100 } else { 0 }
                + if candidate == word { 100 } else { 0 },
            start,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn examples_and_unicode() {
        for (pattern, text) in [
            ("abc4", "AtCoder Beginner Contest 400"),
            ("edu170", "Educational Codeforces Round 170"),
            ("edu 170", "Educational Codeforces Round 170"),
            ("ÉT", "Été"),
        ] {
            assert!(Pattern::new(pattern).score(&Candidate::new(text)).is_some());
        }
        let dp = Pattern::new("dp");
        assert!(dp.score(&Candidate::new("dp")) > dp.score(&Candidate::new("deep")));
        assert_eq!(Pattern::new("xyz").score(&Candidate::new("abc")), None);
        assert_eq!(Pattern::new("abc xyz").score(&Candidate::new("abc")), None);
        for delimiter in [" ", "-", "_", ".", "/"] {
            assert!(
                Pattern::new("b").score(&Candidate::new(&format!("a{delimiter}b")))
                    > Pattern::new("b").score(&Candidate::new("ab"))
            );
        }
        assert!(
            Pattern::new("4").score(&Candidate::new("abc4"))
                > Pattern::new("4").score(&Candidate::new("1234"))
        );
    }
    #[test]
    fn highlights_best_contiguous_match_and_original_unicode_characters() {
        assert_eq!(Pattern::new("dp").indices("deep dp"), [5, 6]);
        assert_eq!(Pattern::new("ÉT").indices("Été"), [0, 1]);
        // Unicode folding can expand one original character into two.
        assert_eq!(Pattern::new("İ").indices("İnput"), [0]);
        // String folding also handles the word-final Greek sigma.
        assert_eq!(Pattern::new("ος").indices("ΟΣ"), [0, 1]);
        assert_eq!(
            Pattern::new("dp paths").indices("dp paths"),
            [0, 1, 3, 4, 5, 6, 7]
        );
        assert!(Pattern::new("xyz").indices("abc").is_empty());
    }

    #[test]
    fn ten_thousand_cached_candidates() {
        let candidates = (0..10_000)
            .map(|i| {
                Candidate::new(&format!(
                    "Educational Codeforces Round {i} dynamic programming practice"
                ))
            })
            .collect::<Vec<_>>();
        let pattern = Pattern::new("edu170");
        let count = candidates
            .iter()
            .filter(|item| pattern.score(item).is_some())
            .count();
        assert!(count > 0);
    }
}
