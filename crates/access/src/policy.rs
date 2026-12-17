//! The policy file and how a question about a path is answered.
//!
//! ```toml
//! [groups]
//! payments = ["person:alice", "person:bob"]
//!
//! [[rule]]
//! repo = "monorepo"          # a repository, or "*" (the default)
//! path = "services/payments" # a directory, or "" (the default) for the whole repository
//! who = ["group:payments"]
//! allow = ["read", "write"]
//! ```

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use graftwood_core::{RepoId, RepoPath};
use graftwood_net::{Identity, Kind};
use serde::Deserialize;

/// What can be allowed or denied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Perm {
    /// See the contents of files under a directory.
    Read,
    /// Change files under a directory, by creating changesets and landing them.
    Write,
    /// Repository-level control: moving and deleting refs directly.
    Admin,
}

impl Perm {
    pub fn name(self) -> &'static str {
        match self {
            Perm::Read => "read",
            Perm::Write => "write",
            Perm::Admin => "admin",
        }
    }

    fn parse(text: &str) -> Option<Perm> {
        Some(match text {
            "read" => Perm::Read,
            "write" => Perm::Write,
            "admin" => Perm::Admin,
            _ => return None,
        })
    }
}

/// Why a policy file was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyError(pub String);

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PolicyError {}

fn err<T>(message: impl Into<String>) -> Result<T, PolicyError> {
    Err(PolicyError(message.into()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
#[derive(Default)]
struct FileForm {
    groups: HashMap<String, Vec<String>>,
    rule: Vec<RuleForm>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleForm {
    #[serde(default = "star")]
    repo: String,
    #[serde(default)]
    path: String,
    who: Vec<String>,
    #[serde(default)]
    allow: Vec<String>,
    #[serde(default)]
    deny: Vec<String>,
}

fn star() -> String {
    "*".into()
}

/// Who a rule is about.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Subject {
    /// Any identity that was authenticated.
    Authenticated,
    Anonymous,
    Kind(Kind),
    /// `kind:name`, where the name may end in `*`.
    Named {
        kind: Kind,
        name: String,
        prefix: bool,
    },
}

impl Subject {
    fn parse(text: &str) -> Result<Subject, PolicyError> {
        if text == "*" {
            return Ok(Subject::Authenticated);
        }
        if text == "anonymous" {
            return Ok(Subject::Anonymous);
        }
        let Some((kind, rest)) = text.split_once(':') else {
            return err(format!(
                "{text:?} is not a subject: use *, anonymous, kind:KIND, KIND:NAME or group:NAME"
            ));
        };
        if kind == "kind" {
            return Ok(Subject::Kind(parse_kind(rest)?));
        }
        let kind = parse_kind(kind)?;
        if rest.is_empty() {
            return err(format!("{text:?} has no name"));
        }
        let (name, prefix) = match rest.strip_suffix('*') {
            Some(stem) => (stem, true),
            None => (rest, false),
        };
        if name.contains('*') {
            return err(format!("{text:?}: * may only end a name"));
        }
        Ok(Subject::Named {
            kind,
            name: name.to_owned(),
            prefix,
        })
    }

    fn matches(&self, who: &Identity) -> bool {
        match self {
            Subject::Authenticated => who.kind != Kind::Anonymous,
            Subject::Anonymous => who.kind == Kind::Anonymous,
            Subject::Kind(k) => who.kind == *k,
            Subject::Named { kind, name, prefix } => {
                who.kind == *kind
                    && if *prefix {
                        who.name.starts_with(name.as_str())
                    } else {
                        who.name == *name
                    }
            }
        }
    }
}

fn parse_kind(text: &str) -> Result<Kind, PolicyError> {
    Ok(match text {
        "person" => Kind::Person,
        "job" => Kind::Job,
        "agent" => Kind::Agent,
        "service" => Kind::Service,
        "shared" => Kind::Shared,
        "anonymous" => Kind::Anonymous,
        other => return err(format!("{other:?} is not a kind of identity")),
    })
}

#[derive(Clone, Debug)]
struct Rule {
    /// `None` for every repository.
    repo: Option<RepoId>,
    /// The directory's components. Empty for the whole repository.
    scope: Vec<String>,
    who: Vec<Subject>,
    allow: BTreeSet<Perm>,
    deny: BTreeSet<Perm>,
}

impl Rule {
    fn applies_to(&self, who: &Identity, repo: &RepoId) -> bool {
        self.repo.as_ref().is_none_or(|r| r == repo) && self.who.iter().any(|s| s.matches(who))
    }
}

/// Split a path into components. `""` is the root. Anything that is not a
/// plain relative path (leading or trailing slash aside) is refused.
fn scope_of(path: &str) -> Result<Vec<String>, PolicyError> {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    RepoPath::new(trimmed).map_err(|e| PolicyError(format!("path {path:?}: {e}")))?;
    Ok(trimmed.split('/').map(str::to_owned).collect())
}

fn is_prefix(scope: &[String], path: &[&str]) -> bool {
    scope.len() <= path.len() && scope.iter().zip(path).all(|(a, b)| a == b)
}

/// The rules, ready to answer questions.
#[derive(Clone, Debug, Default)]
pub struct Policy {
    rules: Vec<Rule>,
}

impl Policy {
    /// A policy with no rules: nothing is allowed.
    pub fn deny_all() -> Self {
        Self::default()
    }

    pub fn parse(text: &str) -> Result<Policy, PolicyError> {
        let form: FileForm =
            toml::from_str(text).map_err(|e| PolicyError(format!("policy file: {e}")))?;
        let mut groups: HashMap<String, Vec<Subject>> = HashMap::new();
        for (name, members) in &form.groups {
            let mut subjects = Vec::new();
            for member in members {
                if member.starts_with("group:") {
                    return err(format!(
                        "group {name:?} lists {member:?}: groups cannot contain groups"
                    ));
                }
                subjects.push(
                    Subject::parse(member)
                        .map_err(|e| PolicyError(format!("group {name:?}: {e}")))?,
                );
            }
            groups.insert(name.clone(), subjects);
        }
        let mut rules = Vec::new();
        for (n, rule) in form.rule.iter().enumerate() {
            let at = |why: String| PolicyError(format!("rule {}: {why}", n + 1));
            let repo = match rule.repo.as_str() {
                "*" => None,
                name => Some(RepoId::new(name).map_err(|e| at(format!("repo {name:?}: {e}")))?),
            };
            let scope = scope_of(&rule.path).map_err(|e| at(e.0))?;
            let mut who = Vec::new();
            for subject in &rule.who {
                match subject.strip_prefix("group:") {
                    Some(group) => match groups.get(group) {
                        Some(members) => who.extend(members.iter().cloned()),
                        None => return Err(at(format!("there is no group {group:?}"))),
                    },
                    None => who.push(Subject::parse(subject).map_err(|e| at(e.0))?),
                }
            }
            if who.is_empty() {
                return Err(at("who names nobody".into()));
            }
            let perms = |names: &[String]| -> Result<BTreeSet<Perm>, PolicyError> {
                names
                    .iter()
                    .map(|p| {
                        Perm::parse(p).ok_or_else(|| {
                            at(format!(
                                "{p:?} is not a permission: use read, write or admin"
                            ))
                        })
                    })
                    .collect()
            };
            let allow = perms(&rule.allow)?;
            let deny = perms(&rule.deny)?;
            if allow.is_empty() && deny.is_empty() {
                return Err(at("a rule needs allow or deny".into()));
            }
            if (allow.contains(&Perm::Admin) || deny.contains(&Perm::Admin)) && !scope.is_empty() {
                return Err(at(
                    "admin applies to a whole repository: leave path empty".into()
                ));
            }
            rules.push(Rule {
                repo,
                scope,
                who,
                allow,
                deny,
            });
        }
        Ok(Policy { rules })
    }

    /// May `who` do `perm` at `path` (`""` is the whole repository)? The path
    /// is a file or a directory: a directory's permissions are those of the
    /// files under it, unless a rule on a deeper directory says otherwise.
    pub fn allows(&self, who: &Identity, repo: &RepoId, path: &str, perm: Perm) -> bool {
        let components: Vec<&str> = if path.is_empty() {
            Vec::new()
        } else {
            path.split('/').collect()
        };
        self.decide(who, repo, &components, perm)
    }

    fn decide(&self, who: &Identity, repo: &RepoId, path: &[&str], perm: Perm) -> bool {
        // The deepest covering directory that has an opinion decides; on that
        // directory a denial wins.
        let mut best: Option<(usize, bool)> = None;
        for rule in &self.rules {
            if !rule.applies_to(who, repo) || !is_prefix(&rule.scope, path) {
                continue;
            }
            let verdict = if rule.deny.contains(&perm) {
                false
            } else if rule.allow.contains(&perm) {
                true
            } else {
                continue;
            };
            let depth = rule.scope.len();
            best = match best {
                None => Some((depth, verdict)),
                Some((d, _)) if depth > d => Some((depth, verdict)),
                Some((d, v)) if depth == d => Some((d, v && verdict)),
                keep => keep,
            };
        }
        best.is_some_and(|(_, allowed)| allowed)
    }

    /// The directories where some rule about `who` and `repo` gives an
    /// opinion, plus the root. The answer to a question changes only at these.
    fn scopes(&self, who: &Identity, repo: &RepoId) -> BTreeSet<Vec<String>> {
        let mut scopes = BTreeSet::new();
        scopes.insert(Vec::new());
        for rule in &self.rules {
            if rule.applies_to(who, repo) {
                scopes.insert(rule.scope.clone());
            }
        }
        scopes
    }

    /// Is `perm` allowed on every path of the repository?
    pub fn allows_everywhere(&self, who: &Identity, repo: &RepoId, perm: Perm) -> bool {
        self.scopes(who, repo).iter().all(|scope| {
            let path: Vec<&str> = scope.iter().map(String::as_str).collect();
            self.decide(who, repo, &path, perm)
        })
    }

    /// Is `perm` allowed on at least one path of the repository?
    pub fn allows_somewhere(&self, who: &Identity, repo: &RepoId, perm: Perm) -> bool {
        self.scopes(who, repo).iter().any(|scope| {
            let path: Vec<&str> = scope.iter().map(String::as_str).collect();
            self.decide(who, repo, &path, perm)
        })
    }

    /// May `who` read the tree object of directory `dir`? Yes if they may read
    /// the directory, or may read something inside it, because reaching that
    /// needs the names along the way.
    pub fn may_list(&self, who: &Identity, repo: &RepoId, dir: &str) -> bool {
        if self.allows(who, repo, dir, Perm::Read) {
            return true;
        }
        let here: Vec<String> = if dir.is_empty() {
            Vec::new()
        } else {
            dir.split('/').map(str::to_owned).collect()
        };
        self.scopes(who, repo).iter().any(|scope| {
            scope.len() > here.len() && scope[..here.len()] == here[..] && {
                let path: Vec<&str> = scope.iter().map(String::as_str).collect();
                self.decide(who, repo, &path, Perm::Read)
            }
        })
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
}

/// A policy file that is read again when it changes, like the token file: a
/// change that cannot be read is reported and the last good policy stays in
/// force.
pub struct PolicyFile {
    path: PathBuf,
    recheck: Duration,
    state: Mutex<Loaded>,
}

struct Loaded {
    policy: Arc<Policy>,
    stamp: Option<(SystemTime, u64)>,
    checked: Instant,
}

fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl PolicyFile {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, PolicyError> {
        Self::open_with(path, Duration::from_secs(1))
    }

    pub fn open_with(path: impl Into<PathBuf>, recheck: Duration) -> Result<Self, PolicyError> {
        let path = path.into();
        let stamp = stamp_of(&path);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| PolicyError(format!("cannot read policy {}: {e}", path.display())))?;
        let policy = Arc::new(Policy::parse(&text)?);
        Ok(Self {
            path,
            recheck,
            state: Mutex::new(Loaded {
                policy,
                stamp,
                checked: Instant::now(),
            }),
        })
    }

    /// The policy in force now.
    pub fn current(&self) -> Arc<Policy> {
        let mut loaded = self.state.lock().expect("policy state");
        if loaded.checked.elapsed() >= self.recheck {
            loaded.checked = Instant::now();
            let stamp = stamp_of(&self.path);
            if stamp != loaded.stamp {
                loaded.stamp = stamp;
                match std::fs::read_to_string(&self.path)
                    .map_err(|e| PolicyError(e.to_string()))
                    .and_then(|text| Policy::parse(&text))
                {
                    Ok(policy) => {
                        tracing::info!("policy reloaded");
                        loaded.policy = Arc::new(policy);
                    }
                    Err(e) => tracing::error!(
                        "policy {} changed but cannot be used, keeping the previous one: {e}",
                        self.path.display()
                    ),
                }
            }
        }
        Arc::clone(&loaded.policy)
    }
}

impl fmt::Debug for PolicyFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PolicyFile({})", self.path.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn repo(name: &str) -> RepoId {
        RepoId::new(name).unwrap()
    }

    fn who(kind: Kind, name: &str) -> Identity {
        Identity::new(name, kind)
    }

    const SAMPLE: &str = r#"
        [groups]
        payments = ["person:alice", "person:bob"]
        robots = ["job:ci-*", "agent:*"]

        [[rule]]
        who = ["*"]
        allow = ["read"]

        [[rule]]
        repo = "mono"
        path = "services/payments"
        who = ["group:payments"]
        allow = ["read", "write"]

        [[rule]]
        repo = "mono"
        path = "services/payments/secrets"
        who = ["*"]
        deny = ["read"]

        [[rule]]
        repo = "mono"
        path = "services/payments/secrets"
        who = ["person:alice"]
        allow = ["read"]

        [[rule]]
        who = ["group:robots"]
        allow = ["write"]

        [[rule]]
        who = ["kind:service"]
        allow = ["read"]

        [[rule]]
        repo = "mono"
        who = ["person:root"]
        allow = ["admin"]
    "#;

    #[test]
    fn the_deepest_rule_decides_and_a_denial_beats_an_allowance_beside_it() {
        let p = Policy::parse(SAMPLE).unwrap();
        let mono = repo("mono");
        let alice = who(Kind::Person, "alice");
        let bob = who(Kind::Person, "bob");
        let carol = who(Kind::Person, "carol");
        // Everyone authenticated reads the repository, but only the team writes payments.
        assert!(p.allows(&carol, &mono, "README.md", Perm::Read));
        assert!(!p.allows(&carol, &mono, "services/payments/api.rs", Perm::Write));
        assert!(p.allows(&bob, &mono, "services/payments/api.rs", Perm::Write));
        // The secrets directory has a denial for everyone and an allowance for
        // alice on the same directory: the denial wins, even for alice.
        assert!(!p.allows(&alice, &mono, "services/payments/secrets/key", Perm::Read));
        assert!(!p.allows(&bob, &mono, "services/payments/secrets/key", Perm::Read));
        // Siblings and parents are unaffected.
        assert!(p.allows(&bob, &mono, "services/payments/secretsauce", Perm::Read));
        assert!(p.allows(&bob, &mono, "services/payments", Perm::Read));
        // Another repository has no payments rule.
        assert!(!p.allows(
            &bob,
            &repo("other"),
            "services/payments/api.rs",
            Perm::Write
        ));
        assert!(p.allows(&bob, &repo("other"), "x", Perm::Read));
    }

    #[test]
    fn wildcards_kinds_groups_and_anonymous() {
        let p = Policy::parse(SAMPLE).unwrap();
        let r = repo("any");
        assert!(p.allows(&who(Kind::Job, "ci-nightly"), &r, "a", Perm::Write));
        assert!(!p.allows(&who(Kind::Job, "nightly"), &r, "a", Perm::Write));
        assert!(p.allows(&who(Kind::Agent, "anything"), &r, "a", Perm::Write));
        assert!(!p.allows(&who(Kind::Person, "ci-1"), &r, "a", Perm::Write));
        assert!(p.allows(&who(Kind::Service, "cache-eu"), &r, "a", Perm::Read));
        // `*` is for callers who authenticated: an open server's get nothing from it.
        assert!(!p.allows(&Identity::anonymous(), &r, "a", Perm::Read));
        // Admin is its own permission.
        let root = who(Kind::Person, "root");
        assert!(p.allows(&root, &repo("mono"), "", Perm::Admin));
        assert!(!p.allows(&root, &repo("other"), "", Perm::Admin));
        assert!(!p.allows(&who(Kind::Person, "alice"), &repo("mono"), "", Perm::Admin));
    }

    #[test]
    fn everywhere_somewhere_and_listing() {
        let p = Policy::parse(SAMPLE).unwrap();
        let mono = repo("mono");
        let bob = who(Kind::Person, "bob");
        let carol = who(Kind::Person, "carol");
        assert!(
            !p.allows_everywhere(&bob, &mono, Perm::Read),
            "the secrets are denied"
        );
        assert!(p.allows_somewhere(&bob, &mono, Perm::Read));
        assert!(p.allows_everywhere(&carol, &repo("other"), Perm::Read));
        assert!(!p.allows_somewhere(&carol, &mono, Perm::Write));
        // The directories on the way to something readable can be listed.
        let q = Policy::parse(
            r#"
            [[rule]]
            who = ["person:dev"]
            path = "a/b/c"
            allow = ["read"]
            "#,
        )
        .unwrap();
        let dev = who(Kind::Person, "dev");
        let r = repo("r");
        assert!(q.may_list(&dev, &r, ""));
        assert!(q.may_list(&dev, &r, "a"));
        assert!(q.may_list(&dev, &r, "a/b"));
        assert!(q.may_list(&dev, &r, "a/b/c"));
        assert!(q.may_list(&dev, &r, "a/b/c/d"));
        assert!(!q.may_list(&dev, &r, "a/x"));
        assert!(!q.may_list(&dev, &r, "z"));
        assert!(
            !q.allows(&dev, &r, "a/b", Perm::Read),
            "listing is not reading"
        );
        assert!(!q.may_list(&who(Kind::Person, "other"), &r, ""));
    }

    #[test]
    fn mistakes_in_the_file_are_named() {
        for (text, needle) in [
            ("[[rule]]\nwho=[\"*\"]\n", "allow or deny"),
            ("[[rule]]\nwho=[]\nallow=[\"read\"]\n", "nobody"),
            (
                "[[rule]]\nwho=[\"*\"]\nallow=[\"delete\"]\n",
                "not a permission",
            ),
            (
                "[[rule]]\nwho=[\"group:none\"]\nallow=[\"read\"]\n",
                "no group",
            ),
            (
                "[[rule]]\nwho=[\"robot:x\"]\nallow=[\"read\"]\n",
                "not a kind",
            ),
            (
                "[[rule]]\nwho=[\"alice\"]\nallow=[\"read\"]\n",
                "not a subject",
            ),
            (
                "[[rule]]\nwho=[\"person:a*b\"]\nallow=[\"read\"]\n",
                "may only end",
            ),
            (
                "[[rule]]\nwho=[\"*\"]\npath=\"../x\"\nallow=[\"read\"]\n",
                "path",
            ),
            (
                "[[rule]]\nwho=[\"*\"]\npath=\"a\"\nallow=[\"admin\"]\n",
                "whole repository",
            ),
            (
                "[[rule]]\nrepo=\"bad name\"\nwho=[\"*\"]\nallow=[\"read\"]\n",
                "repo",
            ),
            ("[[rule]]\nwho=[\"*\"]\nallow=[\"read\"]\ntypo=1\n", "typo"),
            ("[groups]\na=[\"group:b\"]\n", "cannot contain groups"),
            ("not toml [", "policy file"),
        ] {
            let e = Policy::parse(text).unwrap_err();
            assert!(e.0.contains(needle), "{text:?}: {e}");
        }
        assert!(Policy::parse("").unwrap().is_empty());
    }

    #[test]
    fn no_rules_means_no_access() {
        let p = Policy::deny_all();
        let r = repo("r");
        let a = who(Kind::Person, "a");
        for perm in [Perm::Read, Perm::Write, Perm::Admin] {
            assert!(!p.allows(&a, &r, "", perm));
            assert!(!p.allows_somewhere(&a, &r, perm));
            assert!(!p.allows_everywhere(&a, &r, perm));
        }
        assert!(!p.may_list(&a, &r, ""));
    }

    // ---- a model to check the real thing against ----

    #[derive(Clone, Debug)]
    struct M {
        scope: Vec<&'static str>,
        who: u8,
        allow: bool,
        perm: Perm,
    }

    const DIRS: [&str; 3] = ["a", "b", "c"];

    fn dirs() -> impl Strategy<Value = Vec<&'static str>> {
        proptest::collection::vec(proptest::sample::select(DIRS.to_vec()), 0..=2)
    }

    fn model() -> impl Strategy<Value = Vec<M>> {
        proptest::collection::vec(
            (
                dirs(),
                0u8..3,
                any::<bool>(),
                proptest::sample::select(vec![Perm::Read, Perm::Write]),
            ),
            0..8,
        )
        .prop_map(|v| {
            v.into_iter()
                .map(|(scope, who, allow, perm)| M {
                    scope,
                    who,
                    allow,
                    perm,
                })
                .collect()
        })
    }

    fn render(rules: &[M]) -> String {
        let mut text = String::new();
        for r in rules {
            let who = ["person:u0", "person:u1", "*"][usize::from(r.who)];
            text.push_str(&format!(
                "[[rule]]\nrepo = \"r\"\npath = \"{}\"\nwho = [\"{who}\"]\n{} = [\"{}\"]\n",
                r.scope.join("/"),
                if r.allow { "allow" } else { "deny" },
                r.perm.name()
            ));
        }
        text
    }

    /// The obvious way: look at each directory from the path upwards.
    fn oracle(rules: &[M], user: u8, path: &[&str], perm: Perm) -> bool {
        let applies = |r: &M| r.perm == perm && (r.who == 2 || r.who == user);
        for depth in (0..=path.len()).rev() {
            let here: Vec<&M> = rules
                .iter()
                .filter(|r| applies(r) && r.scope[..] == path[..depth])
                .collect();
            if here.is_empty() {
                continue;
            }
            return here.iter().all(|r| r.allow);
        }
        false
    }

    fn all_paths() -> Vec<Vec<&'static str>> {
        let mut out = vec![vec![]];
        for d1 in DIRS {
            out.push(vec![d1]);
            for d2 in DIRS {
                out.push(vec![d1, d2]);
                for d3 in DIRS {
                    out.push(vec![d1, d2, d3]);
                }
            }
        }
        out
    }

    proptest! {
        #[test]
        fn the_policy_agrees_with_the_model_on_every_question(rules in model()) {
            let policy = Policy::parse(&render(&rules)).unwrap();
            let r = repo("r");
            let paths = all_paths();
            for user in 0u8..2 {
                let id = who(Kind::Person, &format!("u{user}"));
                for perm in [Perm::Read, Perm::Write] {
                    for path in &paths {
                        let text = path.join("/");
                        prop_assert_eq!(
                            policy.allows(&id, &r, &text, perm),
                            oracle(&rules, user, path, perm),
                            "{} {:?} {}", text, perm, render(&rules)
                        );
                    }
                    let every = paths.iter().all(|p| oracle(&rules, user, p, perm));
                    let some = paths.iter().any(|p| oracle(&rules, user, p, perm));
                    prop_assert_eq!(policy.allows_everywhere(&id, &r, perm), every, "{}", render(&rules));
                    prop_assert_eq!(policy.allows_somewhere(&id, &r, perm), some, "{}", render(&rules));
                }
                for dir in paths.iter().filter(|p| p.len() <= 2) {
                    let below = paths.iter().any(|p| {
                        p.len() >= dir.len()
                            && p[..dir.len()] == dir[..]
                            && oracle(&rules, user, p, Perm::Read)
                    });
                    prop_assert_eq!(policy.may_list(&id, &r, &dir.join("/")), below, "{:?} {}", dir, render(&rules));
                }
            }
        }
    }

    #[test]
    fn a_policy_file_reloads_and_keeps_the_last_good_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.toml");
        std::fs::write(&path, "[[rule]]\nwho=[\"*\"]\nallow=[\"read\"]\n").unwrap();
        let file = PolicyFile::open_with(&path, Duration::ZERO).unwrap();
        let (me, r) = (who(Kind::Person, "me"), repo("r"));
        assert!(file.current().allows(&me, &r, "x", Perm::Read));
        assert!(!file.current().allows(&me, &r, "x", Perm::Write));
        std::fs::write(
            &path,
            "[[rule]]\nwho=[\"*\"]\nallow=[\"read\", \"write\"]\n",
        )
        .unwrap();
        assert!(file.current().allows(&me, &r, "x", Perm::Write), "reloaded");
        std::fs::write(&path, "garbage [").unwrap();
        assert!(
            file.current().allows(&me, &r, "x", Perm::Write),
            "kept the last good policy"
        );
        assert!(PolicyFile::open(dir.path().join("none")).is_err());
        assert!(PolicyFile::open(&path).is_err(), "a bad file stops startup");
    }
}
