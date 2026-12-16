//! Ignore rules (task 5.6, ADR 0033).
//!
//! `.gwignore` files say which untracked files a working copy should pretend
//! not to see, so build output and editor litter do not show up in status or
//! get committed by accident. The syntax is the commonly used subset of
//! gitignore:
//!
//! * a blank line or one starting with `#` is skipped; `\#` and `\!` at the
//!   start match a literal `#` or `!`;
//! * `!` at the start un-ignores what an earlier rule ignored;
//! * a trailing `/` makes the rule match directories only;
//! * a rule with a `/` in it (other than a trailing one) is anchored to the
//!   directory holding the `.gwignore`; one without matches a name at any
//!   depth below it;
//! * `*` and `?` match within one path component, and a component of exactly
//!   `**` matches any number of components.
//!
//! The last matching rule wins, and rules in deeper `.gwignore` files come
//! after those in shallower ones. A file inside an ignored directory is
//! ignored, and cannot be brought back by a rule of its own. Tracked files are
//! never affected: ignoring only hides files that are not in the base tree.
//! Character classes (`[abc]`) are not supported and match literally.

use graftwood_core::glob::component_matches;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    /// The pattern's components, `**` kept as is.
    components: Vec<String>,
    negated: bool,
    dir_only: bool,
    anchored: bool,
}

/// All the rules in force, from every `.gwignore` loaded.
#[derive(Clone, Debug, Default)]
pub struct IgnoreRules {
    /// (the directory a file was in, "" for the root; its rules), in the
    /// order they were added.
    sets: Vec<(String, Vec<Rule>)>,
}

fn parse_line(line: &str) -> Option<Rule> {
    let line = line.trim_end_matches(['\r', '\n']);
    let mut line = line.trim_end_matches(' ');
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut negated = false;
    if let Some(rest) = line.strip_prefix('!') {
        negated = true;
        line = rest;
    } else if line.starts_with("\\!") || line.starts_with("\\#") {
        line = &line[1..];
    }
    let dir_only = line.ends_with('/');
    let line = line.trim_end_matches('/');
    if line.is_empty() {
        return None;
    }
    let anchored = line.trim_start_matches('/').contains('/') || line.starts_with('/');
    let line = line.trim_start_matches('/');
    let components: Vec<String> = line
        .split('/')
        .filter(|c| !c.is_empty())
        .map(str::to_owned)
        .collect();
    if components.is_empty() {
        return None;
    }
    Some(Rule {
        components,
        negated,
        dir_only,
        anchored,
    })
}

/// Whether `pattern` (components) matches `path` (components) exactly, with
/// `**` standing for any number of components.
fn matches(pattern: &[String], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((p, rest)) if p == "**" => (0..=path.len()).any(|skip| matches(rest, &path[skip..])),
        Some((p, rest)) => match path.split_first() {
            Some((c, tail)) => component_matches(p, c) && matches(rest, tail),
            None => false,
        },
    }
}

impl Rule {
    fn applies(&self, relative: &[&str], is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        if self.anchored {
            matches(&self.components, relative)
        } else {
            // A rule without a slash names one component, found anywhere.
            relative
                .last()
                .is_some_and(|name| matches(&self.components, &[name]))
        }
    }
}

impl IgnoreRules {
    pub fn new() -> Self {
        Self::default()
    }

    /// The rules every working copy has: its own metadata directory is never
    /// part of the work.
    pub fn with_defaults() -> Self {
        let mut rules = Self::new();
        rules.add_file("", ".gw/\n");
        rules
    }

    /// Add the rules from a `.gwignore` found in directory `dir` (relative to
    /// the working copy root, `""` for the root).
    pub fn add_file(&mut self, dir: &str, text: &str) {
        let rules: Vec<Rule> = text.lines().filter_map(parse_line).collect();
        self.sets.push((dir.trim_matches('/').to_owned(), rules));
    }

    /// Whether `path` (relative, `/`-separated) is ignored, given whether it
    /// is a directory. A path is ignored if it, or any directory above it, is.
    pub fn is_ignored(&self, path: &str, is_dir: bool) -> bool {
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        for end in 1..=parts.len() {
            let dir = end < parts.len() || is_dir;
            if self.decide(&parts[..end], dir) {
                return true;
            }
        }
        false
    }

    /// The verdict of the rules on exactly this path, ignoring its parents.
    fn decide(&self, parts: &[&str], is_dir: bool) -> bool {
        let mut ignored = false;
        for (dir, rules) in &self.sets {
            let base: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
            if parts.len() <= base.len() || parts[..base.len()] != base[..] {
                continue;
            }
            let relative = &parts[base.len()..];
            for rule in rules {
                if rule.applies(relative, is_dir) {
                    ignored = !rule.negated;
                }
            }
        }
        ignored
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn rules(text: &str) -> IgnoreRules {
        let mut r = IgnoreRules::new();
        r.add_file("", text);
        r
    }

    fn check(rules: &IgnoreRules, cases: &[(&str, bool, bool)]) {
        for (path, is_dir, expected) in cases {
            assert_eq!(
                rules.is_ignored(path, *is_dir),
                *expected,
                "{path} (dir: {is_dir})"
            );
        }
    }

    #[test]
    fn a_plain_name_matches_at_any_depth() {
        let r = rules("target\n*.log\n");
        check(
            &r,
            &[
                ("target", true, true),
                ("target", false, true),
                ("a/b/target", true, true),
                ("a/mytarget", false, false),
                ("build.log", false, true),
                ("a/b/build.log", false, true),
                ("build.logs", false, false),
                ("src/main.rs", false, false),
            ],
        );
    }

    #[test]
    fn a_trailing_slash_means_directories_only() {
        let r = rules("build/\n");
        check(
            &r,
            &[
                ("build", true, true),
                ("build", false, false),
                ("build/out.o", false, true),
                ("src/build", true, true),
                ("src/build", false, false),
            ],
        );
    }

    #[test]
    fn a_slash_in_the_middle_anchors_the_rule() {
        let r = rules("docs/*.tmp\n/top.txt\n");
        check(
            &r,
            &[
                ("docs/a.tmp", false, true),
                ("docs/sub/a.tmp", false, false),
                ("other/docs/a.tmp", false, false),
                ("top.txt", false, true),
                ("sub/top.txt", false, false),
            ],
        );
    }

    #[test]
    fn double_star_crosses_directories() {
        let r = rules("a/**/z\n**/cache/*.bin\n");
        check(
            &r,
            &[
                ("a/z", false, true),
                ("a/b/z", false, true),
                ("a/b/c/z", false, true),
                ("x/z", false, false),
                ("cache/f.bin", false, true),
                ("p/q/cache/f.bin", false, true),
                ("cache/sub/f.bin", false, false),
            ],
        );
    }

    #[test]
    fn later_rules_win_and_negation_brings_files_back() {
        let r = rules("*.log\n!keep.log\n");
        check(
            &r,
            &[
                ("a.log", false, true),
                ("keep.log", false, false),
                ("d/keep.log", false, false),
            ],
        );
        let r = rules("!keep.log\n*.log\n");
        check(&r, &[("keep.log", false, true)]);
    }

    #[test]
    fn nothing_inside_an_ignored_directory_can_be_brought_back() {
        let r = rules("out/\n!out/keep.txt\n");
        check(
            &r,
            &[
                ("out", true, true),
                ("out/keep.txt", false, true),
                ("out/a/b", false, true),
            ],
        );
    }

    #[test]
    fn deeper_files_apply_to_their_own_subtree_and_come_after() {
        let mut r = IgnoreRules::new();
        r.add_file("", "*.gen\n");
        r.add_file("sub", "!important.gen\nlocal.txt\n");
        check(
            &r,
            &[
                ("a.gen", false, true),
                ("sub/a.gen", false, true),
                ("sub/important.gen", false, false),
                ("important.gen", false, true),
                ("sub/local.txt", false, true),
                ("sub/deep/local.txt", false, true),
                ("local.txt", false, false),
                ("other/local.txt", false, false),
            ],
        );
    }

    #[test]
    fn comments_blank_lines_escapes_and_spaces() {
        let r = rules("# a comment\n\n\\#hash\n\\!bang\ntrailing   \nwith space \n");
        check(
            &r,
            &[
                ("#hash", false, true),
                ("!bang", false, true),
                ("trailing", false, true),
                ("with space", false, true),
                ("comment", false, false),
            ],
        );
    }

    #[test]
    fn the_metadata_directory_is_always_ignored() {
        let r = IgnoreRules::with_defaults();
        check(
            &r,
            &[
                (".gw", true, true),
                (".gw/state.db", false, true),
                ("src/.gw", true, true),
                ("gw", true, false),
            ],
        );
    }

    #[test]
    fn useless_rules_are_harmless() {
        let r = rules("/\n!\n//\n\n");
        check(&r, &[("anything", false, false), ("a/b", true, false)]);
        assert!(!IgnoreRules::new().is_ignored("", true));
    }

    proptest! {
        #[test]
        fn with_no_positive_rule_nothing_is_ignored(
            names in prop::collection::vec("[a-c*?]{1,3}", 0..6),
            path in "[a-c]{1,3}(/[a-c]{1,3}){0,3}",
        ) {
            let text: String = names.iter().map(|n| format!("!{n}\n")).collect();
            prop_assert!(!rules(&text).is_ignored(&path, false));
        }

        #[test]
        fn a_name_rule_ignores_exactly_the_paths_that_contain_that_name(
            path in prop::collection::vec(prop::sample::select(vec!["a", "b", "c"]), 1..5),
        ) {
            let r = rules("b\n");
            let joined = path.join("/");
            prop_assert_eq!(r.is_ignored(&joined, false), path.contains(&"b"));
        }
    }
}
