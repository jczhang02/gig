// Matching for the command menu (TUI-SPEC section 4), case-insensitive.
// Names match as a subsequence: every query character in order, the score
// preferring a match at the start, then at word starts and in runs, and
// costing one point per skipped character, so `pa` ranks `paid` over
// `upload`. Descriptions match only where a word starts with the query.

const MATCH: i32 = 10;
const START: i32 = 30;
const WORD: i32 = 20;
const RUN: i32 = 15;
const GAP: i32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    // Char indices into the text, one per query character.
    pub positions: Vec<usize>,
}

pub fn score(query: &str, text: &str) -> Option<Match> {
    let q: Vec<char> = query.chars().map(lower).collect();
    if q.is_empty() {
        return Some(Match {
            score: 0,
            positions: Vec::new(),
        });
    }
    let t: Vec<char> = text.chars().collect();
    let low: Vec<char> = t.iter().copied().map(lower).collect();
    let n = t.len();
    // best[i][j]: the best score with q[i] on t[j]; from[i][j]: where q[i-1]
    // sat for it. The texts are command names and one-line descriptions, so
    // the cubic search stays far below a millisecond.
    let mut best = vec![vec![None::<i32>; n]; q.len()];
    let mut from = vec![vec![0usize; n]; q.len()];
    for j in 0..n {
        if low[j] == q[0] {
            best[0][j] = Some(bonus(&t, j) - GAP * j as i32);
        }
    }
    for i in 1..q.len() {
        for j in i..n {
            if low[j] != q[i] {
                continue;
            }
            let mut top: Option<(i32, usize)> = None;
            for (k, prev) in best[i - 1].iter().enumerate().take(j).skip(i - 1) {
                let Some(prev) = *prev else { continue };
                let step = if k + 1 == j {
                    RUN
                } else {
                    -GAP * (j - k - 1) as i32
                };
                if top.is_none_or(|(s, _)| prev + step > s) {
                    top = Some((prev + step, k));
                }
            }
            if let Some((s, k)) = top {
                best[i][j] = Some(s + bonus(&t, j));
                from[i][j] = k;
            }
        }
    }
    let last = q.len() - 1;
    let (mut j, score) = (0..n)
        .filter_map(|j| best[last][j].map(|s| (j, s)))
        .max_by_key(|&(j, s)| (s, std::cmp::Reverse(j)))?;
    let mut positions = vec![0; q.len()];
    for i in (0..q.len()).rev() {
        positions[i] = j;
        if i > 0 {
            j = from[i][j];
        }
    }
    Some(Match { score, positions })
}

// Descriptions are sentences: a subsequence over them finds letters in
// unrelated words (`/pa` in "Pick a theme"), so they match only where a
// word starts with the query, read on as typed.
pub fn word_prefix(query: &str, text: &str) -> Option<Match> {
    let q: Vec<char> = query.chars().map(lower).collect();
    let t: Vec<char> = text.chars().collect();
    if q.is_empty() {
        return Some(Match {
            score: 0,
            positions: Vec::new(),
        });
    }
    let n = q.len();
    let start = (0..t.len().saturating_sub(n - 1)).find(|&j| {
        let word_start = j == 0 || !t[j - 1].is_alphanumeric();
        word_start && t[j..j + n].iter().map(|c| lower(*c)).eq(q.iter().copied())
    })?;
    let run = RUN * (n as i32 - 1) + MATCH * n as i32;
    Some(Match {
        score: bonus(&t, start) + run - GAP * start as i32,
        positions: (start..start + n).collect(),
    })
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn bonus(t: &[char], j: usize) -> i32 {
    let mut b = MATCH;
    if j == 0 {
        b += START;
    }
    if j == 0 || !t[j - 1].is_alphanumeric() {
        b += WORD;
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(q: &str, t: &str) -> Option<i32> {
        score(q, t).map(|m| m.score)
    }

    #[test]
    fn every_query_character_in_order() {
        assert!(s("pd", "paid").is_some());
        assert!(s("dp", "paid").is_none());
        assert!(s("PAID", "paid").is_some(), "case-insensitive");
        assert!(s("paidx", "paid").is_none());
        assert_eq!(s("", "anything"), Some(0));
        assert!(s("x", "").is_none());
    }

    #[test]
    fn a_prefix_beats_word_starts_beats_scattered_letters() {
        let prefix = s("pa", "paid").unwrap();
        let word = s("pa", "a paid order").unwrap();
        let scattered = s("pa", "upload").unwrap();
        assert!(prefix > word, "{prefix} {word}");
        assert!(word > scattered, "{word} {scattered}");
        // A run beats the same count of letters apart.
        assert!(s("pa", "paid").unwrap() > s("pi", "paid").unwrap());
        assert!(s("rec", "price").is_none());
    }

    #[test]
    fn word_prefixes_start_at_a_word_and_run_on() {
        let w = |q: &str, t: &str| word_prefix(q, t).map(|m| m.positions);
        assert_eq!(w("pa", "Upload a checked package"), Some(vec![17, 18]));
        assert_eq!(w("pa", "Pick a theme"), None, "scattered over words");
        assert_eq!(w("LINK", "the latest link"), Some(vec![11, 12, 13, 14]));
        assert_eq!(w("ink", "the latest link"), None, "inside a word");
        assert_eq!(w("a pay", "Record a payment"), Some(vec![7, 8, 9, 10, 11]));
        assert_eq!(w("", "x").map(|p| p.len()), Some(0));
        // Earlier words score higher, as the menu's ties need.
        let first = word_prefix("re", "Record a revision").unwrap().score;
        let later = word_prefix("re", "a revision").unwrap().score;
        assert!(first > later, "{first} {later}");
    }

    #[test]
    fn positions_mark_the_best_placement() {
        assert_eq!(score("pa", "paid").unwrap().positions, [0, 1]);
        // The word start of `copy link` wins over the `l` of `latest`.
        assert_eq!(score("li", "the latest link").unwrap().positions, [11, 12]);
        assert_eq!(score("ud", "upload").unwrap().positions, [0, 5]);
    }
}
