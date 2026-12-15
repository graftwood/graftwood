//! Matching one path component against a pattern.
//!
//! `*` matches any run of characters (including none) and `?` any one
//! character. Nothing else is special. Path-level rules, such as what `**`
//! means or how components are walked, belong to the callers: searching the
//! tree on the server and ignore rules on the client.

/// Whether `text` matches `pattern`, comparing by characters.
///
/// Runs in time proportional to the product of the lengths in the worst
/// case, with no backtracking blow-up, so hostile patterns cost little.
pub fn component_matches(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn examples() {
        for (p, t, expected) in [
            ("*.rs", "main.rs", true),
            ("*.rs", "main.rsx", false),
            ("m?in.rs", "main.rs", true),
            ("m?in.rs", "min.rs", false),
            ("*", "anything", true),
            ("*", "", true),
            ("", "", true),
            ("", "x", false),
            ("a*b*c", "aXXbYYc", true),
            ("a*b*c", "aXXbYY", false),
            ("exact", "exact", true),
            ("exact", "Exact", false),
            ("*é*", "café", true),
            ("?", "é", true),
            ("**", "x", true),
            ("a**b", "ab", true),
        ] {
            assert_eq!(component_matches(p, t), expected, "{p:?} vs {t:?}");
        }
    }

    /// The obvious recursive definition.
    fn naive(p: &[char], t: &[char]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some(('*', rest)) => (0..=t.len()).any(|i| naive(rest, &t[i..])),
            Some((c, rest)) => t
                .split_first()
                .is_some_and(|(x, tail)| (*c == '?' || c == x) && naive(rest, tail)),
        }
    }

    proptest! {
        #[test]
        fn agrees_with_the_recursive_definition(p in "[ab*?]{0,8}", t in "[ab]{0,10}") {
            let (pc, tc): (Vec<char>, Vec<char>) = (p.chars().collect(), t.chars().collect());
            prop_assert_eq!(component_matches(&p, &t), naive(&pc, &tc));
        }
    }

    #[test]
    fn a_hostile_pattern_is_fast() {
        let pattern = "a*".repeat(200) + "b";
        let text = "a".repeat(2000);
        assert!(!component_matches(&pattern, &text));
    }
}
