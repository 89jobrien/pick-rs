//! Case-insensitive fuzzy matching, scoring, and stable choice ranking.

/// Fuzzy matching and scoring, ported from pick's `min_match`/`strcasechr`/`choicecmp`.
///
/// Operates on `char` slices rather than bytes; positions are char indices
/// rather than byte offsets, which keeps the algorithm's shape identical to
/// the original C while staying correct for Unicode.
pub struct Choice {
    pub string: String,
    pub description: String,
    pub chars: Vec<char>,
    pub match_start: Option<usize>,
    pub match_end: Option<usize>,
    pub score: f64,
    /// Original input order, used as a stable tie-breaker (mirrors sorting
    /// on the address of `string` in the C implementation).
    pub order: usize,
}

impl Choice {
    /// Creates an unmatched choice and caches its characters for repeated scoring.
    pub fn new(string: String, description: String, order: usize) -> Self {
        let chars = string.chars().collect();
        Choice {
            string,
            description,
            chars,
            match_start: None,
            match_end: None,
            score: 0.0,
            order,
        }
    }
}

/// Length, in chars, of a CSI (`ESC [ ... final`) or OSC (`ESC ] ... BEL`)
/// escape sequence starting at `i`, if any. Mirrors `skipescseq`.
pub fn skip_escseq(chars: &[char], i: usize) -> Option<usize> {
    if i + 1 >= chars.len() || chars[i] != '\u{1b}' {
        return None;
    }
    let csi = chars[i + 1] == '[';
    let osc = chars[i + 1] == ']';
    if !csi && !osc {
        return None;
    }
    let mut j = i + 2;
    while j < chars.len() {
        let c = chars[j];
        if csi && ('@'..='~').contains(&c) {
            return Some(j - i + 1);
        }
        if osc && c == '\u{7}' {
            return Some(j - i + 1);
        }
        j += 1;
    }
    Some(chars.len() - i)
}

fn char_eq_ci(a: char, b: char) -> bool {
    a.to_lowercase().eq(b.to_lowercase())
}

/// Find the first occurrence of `target` (case-insensitive) at or after
/// `start`, skipping over escape sequences. Mirrors `strcasechr`.
fn strcasechr(chars: &[char], start: usize, target: char) -> Option<usize> {
    let mut i = start;
    while i < chars.len() {
        if let Some(len) = skip_escseq(chars, i) {
            i += len;
            continue;
        }
        if char_eq_ci(chars[i], target) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Find the shortest, left-most fuzzy match of `query` in `chars` starting
/// the search for the first query char at or after `offset`. Mirrors
/// `min_match`, including its recursive "is there a shorter match starting
/// one character later" search.
pub fn min_match(chars: &[char], query: &[char], offset: usize) -> Option<(usize, usize)> {
    if query.is_empty() {
        return None;
    }

    let s = strcasechr(chars, offset, query[0])?;
    let mut e = s;
    for &qc in &query[1..] {
        e = strcasechr(chars, e + 1, qc)?;
    }
    e += 1;

    let length = e - s;
    if length == query.len() {
        return Some((s, e));
    }

    if let Some((s2, e2)) = min_match(chars, query, s + 1) {
        if e2 - s2 <= length {
            return Some((s2, e2));
        }
    }
    Some((s, e))
}

/// Re-score and re-sort every choice against the current query. Mirrors
/// `filter_choices` + `choicecmp` (the incremental "only reconsider choices
/// that previously matched" optimization is skipped for simplicity).
pub fn filter_choices(choices: &mut [Choice], query: &[char], sort_enabled: bool) {
    for c in choices.iter_mut() {
        match min_match(&c.chars, query, 0) {
            None => {
                c.match_start = None;
                c.match_end = None;
                c.score = 0.0;
            }
            Some((s, e)) => {
                c.match_start = Some(s);
                c.match_end = Some(e);
                if !sort_enabled {
                    c.score = 1.0;
                } else {
                    let match_length = (e - s) as f64;
                    let len = c.chars.len().max(1) as f64;
                    c.score = query.len() as f64 / match_length / len;
                }
            }
        }
    }

    choices.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.order.cmp(&b.order))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    fn match_str(haystack: &str, query: &str) -> Option<String> {
        let h = chars(haystack);
        let q = chars(query);
        min_match(&h, &q, 0).map(|(s, e)| h[s..e].iter().collect())
    }

    #[test]
    fn min_match_finds_leftmost_shortest_subsequence() {
        // "everyday": 'e' at 0 and 2, 'y' at 4 and 7. The shortest span
        // containing an 'e' followed by a 'y' is "ery" (indices 2..5), not
        // "every" (0..5) or anything reaching the later 'y'.
        assert_eq!(match_str("everyday", "ey"), Some("ery".to_string()));
    }

    #[test]
    fn min_match_is_case_insensitive() {
        assert_eq!(match_str("HELLO", "he"), Some("HE".to_string()));
        assert_eq!(match_str("hello", "HE"), Some("he".to_string()));
    }

    #[test]
    fn min_match_prefers_the_shortest_span() {
        // "aXXXa" vs starting later at "a" immediately followed by nothing:
        // for query "aa", the tightest span in "aXaXa" is the last two "a"s
        // ("aXa"), not the first-to-last ("aXaXa").
        assert_eq!(match_str("aXaXa", "aa"), Some("aXa".to_string()));
    }

    #[test]
    fn min_match_no_match_returns_none() {
        assert_eq!(match_str("hello", "z"), None);
        assert_eq!(match_str("hello", "helloz"), None);
    }

    #[test]
    fn min_match_empty_query_never_matches() {
        // Mirrors the C implementation: an empty query is treated as "no
        // match" by min_match itself; filter_choices relies on the caller
        // (ui.rs) special-casing an empty query to show everything.
        assert_eq!(match_str("hello", ""), None);
    }

    #[test]
    fn min_match_skips_escape_sequences() {
        // A color code embedded in the haystack must not itself be
        // matchable, nor break matching of the surrounding text.
        let colored = "\u{1b}[31mred\u{1b}[0m";
        assert_eq!(match_str(colored, "red"), Some("red".to_string()));
        // The escape sequence's letters ('3', '1', 'm', ...) must not be
        // reachable as match targets.
        assert_eq!(match_str(colored, "31m"), None);
    }

    #[test]
    fn skip_escseq_recognizes_csi_and_osc() {
        let csi = chars("\u{1b}[1;31mtext");
        assert_eq!(skip_escseq(&csi, 0), Some(7)); // "\x1b[1;31m"

        let osc = chars("\u{1b}]0;title\u{7}text");
        assert_eq!(skip_escseq(&osc, 0), Some(10)); // "\x1b]0;title\x07"

        let plain = chars("plain text");
        assert_eq!(skip_escseq(&plain, 0), None);
    }

    #[test]
    fn skip_escseq_consumes_rest_of_string_when_unterminated() {
        let unterminated = chars("\u{1b}[1;31");
        assert_eq!(skip_escseq(&unterminated, 0), Some(unterminated.len()));
    }

    fn choice(s: &str, order: usize) -> Choice {
        Choice::new(s.to_string(), String::new(), order)
    }

    #[test]
    fn filter_choices_ranks_tighter_matches_first() {
        let mut choices = vec![choice("xaxbx", 0), choice("ab", 1)];
        let query = chars("ab");
        filter_choices(&mut choices, &query, true);

        assert_eq!(choices[0].string, "ab");
        assert_eq!(choices[1].string, "xaxbx");
        assert!(choices[0].score > choices[1].score);
    }

    #[test]
    fn filter_choices_breaks_score_ties_by_original_order() {
        let mut choices = vec![choice("ab", 2), choice("ab", 0), choice("ab", 1)];
        let query = chars("ab");
        filter_choices(&mut choices, &query, true);

        let orders: Vec<usize> = choices.iter().map(|c| c.order).collect();
        assert_eq!(orders, vec![0, 1, 2]);
    }

    #[test]
    fn filter_choices_marks_non_matches_with_zero_score() {
        let mut choices = vec![choice("abc", 0), choice("xyz", 1)];
        let query = chars("ab");
        filter_choices(&mut choices, &query, true);

        let xyz = choices.iter().find(|c| c.string == "xyz").unwrap();
        assert_eq!(xyz.score, 0.0);
        assert_eq!(xyz.match_start, None);
        assert_eq!(xyz.match_end, None);
    }

    #[test]
    fn filter_choices_with_sort_disabled_gives_every_match_equal_score() {
        let mut choices = vec![choice("xaxbx", 0), choice("ab", 1)];
        let query = chars("ab");
        filter_choices(&mut choices, &query, false);

        assert_eq!(choices[0].score, 1.0);
        assert_eq!(choices[1].score, 1.0);
        // Order is preserved (stable tie-break on `order`) rather than
        // re-ranked by match tightness.
        assert_eq!(choices[0].order, 0);
        assert_eq!(choices[1].order, 1);
    }

    proptest::proptest! {
        /// For any haystack/query pair, `min_match` must never panic, and
        /// whenever it reports a match, that match must be a well-formed,
        /// in-bounds span whose length is exactly what filter_choices'
        /// scoring formula assumes it can divide by.
        #[test]
        fn min_match_result_is_always_a_valid_span(
            haystack in ".{0,40}",
            query in ".{0,8}",
        ) {
            let h = chars(&haystack);
            let q = chars(&query);
            if let Some((s, e)) = min_match(&h, &q, 0) {
                proptest::prop_assert!(s < e);
                proptest::prop_assert!(e <= h.len());
            }
        }

        /// filter_choices must never panic or produce a NaN/negative score,
        /// regardless of query or choice content.
        #[test]
        fn filter_choices_never_panics_or_produces_invalid_scores(
            choice_strs in proptest::collection::vec(".{0,20}", 0..8),
            query in ".{0,8}",
            sort_enabled: bool,
        ) {
            let query_chars = chars(&query);
            let mut choices: Vec<Choice> = choice_strs
                .into_iter()
                .enumerate()
                .map(|(i, s)| choice(&s, i))
                .collect();

            filter_choices(&mut choices, &query_chars, sort_enabled);

            for c in &choices {
                proptest::prop_assert!(c.score >= 0.0);
                proptest::prop_assert!(!c.score.is_nan());
            }
        }
    }
}
