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
