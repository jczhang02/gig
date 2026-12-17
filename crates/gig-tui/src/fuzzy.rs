// Subsequence matching for the command menu (TUI-SPEC section 4): every
// query character in order, case-insensitive. The score prefers a match at
// the start of the text, then matches at word starts and in runs, and costs
// one point per skipped character, so `pa` ranks `paid` over `upload`.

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
    fn positions_mark_the_best_placement() {
        assert_eq!(score("pa", "paid").unwrap().positions, [0, 1]);
        // The word start of `copy link` wins over the `l` of `latest`.
        assert_eq!(score("li", "the latest link").unwrap().positions, [11, 12]);
        assert_eq!(score("ud", "upload").unwrap().positions, [0, 5]);
    }
}
