//! Fuzzy name matching for catalog search and jump-to-column: the query's
//! characters must appear in order (ignoring case); matches at the start,
//! at word starts (`order_items`, `orderItems`) and in runs score higher,
//! and shorter names win ties.

/// The score of `name` for `query`, higher is better; `None` when the
/// characters don't all appear in order. An empty query matches everything
/// equally.
pub(crate) fn score(query: &str, name: &str) -> Option<i64> {
    let query: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if query.is_empty() {
        return Some(0);
    }
    let chars: Vec<char> = name.chars().collect();
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let word_start = |i: usize| {
        i == 0
            || !chars[i - 1].is_alphanumeric()
            || (chars[i].is_uppercase() && chars[i - 1].is_lowercase())
    };
    // Leftmost match of each character: good enough for names.
    let mut total = 0i64;
    let mut at = 0usize;
    let mut previous: Option<usize> = None;
    for &q in &query {
        let found = (at..lower.len()).find(|&i| lower[i] == q)?;
        total += 1;
        if found == 0 {
            total += 8;
        } else if word_start(found) {
            total += 5;
        }
        if previous.is_some_and(|p| found == p + 1) {
            total += 4;
        }
        previous = Some(found);
        at = found + 1;
    }
    if lower.len() == query.len() {
        total += 10; // exact (ignoring case)
    }
    Some(total * 100 - chars.len() as i64)
}

/// The indices of `names` matching `query`, best first (ties keep order).
#[allow(dead_code)] // for jump to column (milestone 10.7)
pub(crate) fn rank<'a>(query: &str, names: impl IntoIterator<Item = &'a str>) -> Vec<usize> {
    let mut scored: Vec<(i64, usize)> = names
        .into_iter()
        .enumerate()
        .filter_map(|(i, n)| score(query, n).map(|s| (s, i)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsequence_ignoring_case() {
        assert!(score("oi", "order_items").is_some());
        assert!(score("OI", "orderItems").is_some());
        assert!(score("rit", "order_items").is_some());
        assert!(score("io", "order_items").is_none(), "order matters");
        assert!(score("xyz", "order_items").is_none());
        assert_eq!(score("", "anything"), Some(0));
    }

    #[test]
    fn better_matches_rank_first() {
        let names = ["customer_orders", "orders", "order_items", "big_reorders"];
        let ranked: Vec<&str> = rank("orders", names)
            .into_iter()
            .map(|i| names[i])
            .collect();
        assert_eq!(ranked[0], "orders", "exact first: {ranked:?}");
        let ranked: Vec<&str> = rank("oi", names).into_iter().map(|i| names[i]).collect();
        assert_eq!(ranked[0], "order_items", "word starts: {ranked:?}");
        let ranked: Vec<&str> = rank("ord", names).into_iter().map(|i| names[i]).collect();
        assert_eq!(
            &ranked[..2],
            ["orders", "order_items"],
            "prefix: {ranked:?}"
        );
    }
}
