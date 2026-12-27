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
}

fn boundary(previous: Option<char>, current: char) -> bool {
    previous.is_none_or(|previous| {
        matches!(previous, ' ' | '-' | '_' | '.' | '/')
            || (previous.is_alphabetic() && current.is_numeric())
            || (previous.is_numeric() && current.is_alphabetic())
    })
}

fn score_word(word: &str, candidate: &str) -> Option<i64> {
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
            if wanted.is_none() {
                best = Some(best.map_or(score, |old: i64| old.max(score)));
            }
        }
        previous = Some(current);
    }
    best.map(|score| {
        score
            + if candidate.contains(word) { 100 } else { 0 }
            + if candidate == word { 100 } else { 0 }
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
