//! What an error lists for a value that named nothing.

use spul_protocol::protocol::Choice;

/// `names` as an error's choices for `name`, the closest first.
pub fn closest(name: &str, mut names: Vec<String>) -> Vec<Choice> {
    names.sort_by_key(|n| distance(n, name));
    names
        .into_iter()
        .map(|value| Choice {
            value,
            detail: None,
        })
        .collect()
}

/// The edit distance between two names, to list the closest first.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (prev + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_closest_first() {
        assert_eq!(distance("badge", "badges"), 1);
        assert_eq!(distance("badge", "badge"), 0);
        assert_eq!(distance("", "abc"), 3);
    }
}
