//! `gw` against `git` on synthetic repositories (task 8.11, ADR 0064).
//!
//! The same generated repository (files of 4 KiB in 50 top-level directories)
//! goes through the same four jobs on both tools, and each is timed many
//! times: importing a repository, cloning all of it, committing one changed
//! file, and cloning one directory. `gw` is measured against a server that
//! keeps everything in memory and against one that syncs every write to
//! disk, over loopback, with the real client library. `git` is the real
//! `git`, over `file://`, with a partial sparse clone for the one-directory
//! case (what git offers for the same job).
//!
//! The results are data ([`Results`]), written as JSON, and from the data a
//! chart ([`render_svg`]) and a methodology page ([`render_readme`]) are
//! drawn, so what the README shows is what was measured.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use graftwood_client::Client;
use graftwood_client::Options;
use graftwood_client::workcopy::{CommitSpec, WorkingCopy};
use graftwood_core::{Change, ChangesetId, FileMode, RepoPath};
use graftwood_proto::NewChangeset;
use graftwood_server::Server;
use graftwood_server::path_history::PathIndex;
use graftwood_server::skiplist::Skips;
use graftwood_store::{FsBlobStore, MemoryStore, SqliteStore};
use graftwood_tier::Role;
use serde_json::{Value, json};

use crate::{Node, main_ref, one_checkout, one_checkout_sparse, repo};

pub const FILE_BYTES: usize = 4096;
const TOP_DIRS: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Git,
    GwMemory,
    GwDurable,
}

impl System {
    pub const ALL: [System; 3] = [System::Git, System::GwMemory, System::GwDurable];

    pub fn key(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::GwMemory => "gw_memory",
            Self::GwDurable => "gw_durable",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::GwMemory => "gw (memory)",
            Self::GwDurable => "gw (durable)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    Import,
    CloneAll,
    CommitOne,
    CloneDir,
}

impl Job {
    pub const ALL: [Job; 4] = [Job::Import, Job::CloneAll, Job::CommitOne, Job::CloneDir];

    pub fn key(self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::CloneAll => "clone_all",
            Self::CommitOne => "commit_one",
            Self::CloneDir => "clone_dir",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Import => "Import a repository",
            Self::CloneAll => "Clone everything",
            Self::CommitOne => "Commit one changed file",
            Self::CloneDir => "Clone one directory",
        }
    }
}

/// Every timing of one job by one system on one size of repository.
#[derive(Clone, Debug)]
pub struct Series {
    pub files: usize,
    pub job: Job,
    pub system: System,
    pub runs_ms: Vec<f64>,
}

impl Series {
    pub fn median_ms(&self) -> f64 {
        let mut v = self.runs_ms.clone();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        match v.len() {
            0 => 0.0,
            n if !n.is_multiple_of(2) => v[n / 2],
            n => (v[n / 2 - 1] + v[n / 2]) / 2.0,
        }
    }

    pub fn min_ms(&self) -> f64 {
        self.runs_ms.iter().copied().fold(f64::INFINITY, f64::min)
    }

    pub fn max_ms(&self) -> f64 {
        self.runs_ms.iter().copied().fold(0.0, f64::max)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Results {
    pub machine: String,
    pub git_version: String,
    pub gw_version: String,
    pub sizes: Vec<usize>,
    pub series: Vec<Series>,
}

impl Results {
    pub fn get(&self, files: usize, job: Job, system: System) -> Option<&Series> {
        self.series
            .iter()
            .find(|s| s.files == files && s.job == job && s.system == system)
    }

    /// How many times faster `gw` (durable) is than `git` at a job.
    pub fn speedup(&self, files: usize, job: Job) -> Option<f64> {
        let git = self.get(files, job, System::Git)?.median_ms();
        let gw = self.get(files, job, System::GwDurable)?.median_ms();
        (gw > 0.0).then(|| git / gw)
    }

    pub fn runs(&self) -> (usize, usize) {
        let counts = self.series.iter().map(|s| s.runs_ms.len());
        (counts.clone().min().unwrap_or(0), counts.max().unwrap_or(0))
    }

    pub fn to_json(&self) -> Value {
        json!({
            "machine": self.machine,
            "git_version": self.git_version,
            "gw_version": self.gw_version,
            "file_bytes": FILE_BYTES,
            "sizes": self.sizes,
            "series": self.series.iter().map(|s| json!({
                "files": s.files,
                "job": s.job.key(),
                "system": s.system.key(),
                "runs_ms": s.runs_ms,
                "median_ms": s.median_ms(),
                "min_ms": s.min_ms(),
                "max_ms": s.max_ms(),
            })).collect::<Vec<_>>(),
        })
    }

    pub fn from_json(v: &Value) -> Result<Self, String> {
        let text = |k: &str| v[k].as_str().unwrap_or("").to_owned();
        let mut series = Vec::new();
        for s in v["series"].as_array().ok_or("no series")? {
            let job = Job::ALL
                .into_iter()
                .find(|j| Some(j.key()) == s["job"].as_str())
                .ok_or("unknown job")?;
            let system = System::ALL
                .into_iter()
                .find(|x| Some(x.key()) == s["system"].as_str())
                .ok_or("unknown system")?;
            series.push(Series {
                files: s["files"].as_u64().ok_or("files")? as usize,
                job,
                system,
                runs_ms: s["runs_ms"]
                    .as_array()
                    .ok_or("runs")?
                    .iter()
                    .filter_map(Value::as_f64)
                    .collect(),
            });
        }
        Ok(Self {
            machine: text("machine"),
            git_version: text("git_version"),
            gw_version: text("gw_version"),
            sizes: v["sizes"]
                .as_array()
                .ok_or("sizes")?
                .iter()
                .filter_map(|n| n.as_u64().map(|n| n as usize))
                .collect(),
            series,
        })
    }
}

// ---------------------------------------------------------------------------
// The synthetic repository

type Files = Vec<(String, Vec<u8>)>;

/// `count` files of 4 KiB in 50 top-level directories, each different, as
/// compressible as source code is.
pub fn generate(count: usize) -> Files {
    (0..count)
        .map(|i| {
            let mut content = format!("// file {i}\n").into_bytes();
            let mut n = 0u64;
            while content.len() < FILE_BYTES {
                n += 1;
                content.extend_from_slice(
                    format!(
                        "fn f{i}_{n}(x: u64) -> u64 {{ x * {} + {} }}\n",
                        i + 7,
                        n * 31
                    )
                    .as_bytes(),
                );
            }
            content.truncate(FILE_BYTES);
            (format!("d{}/f{i}.txt", i % TOP_DIRS), content)
        })
        .collect()
}

fn write_tree(root: &Path, files: &Files) {
    for (path, content) in files {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
    }
}

// ---------------------------------------------------------------------------
// git

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "bench")
        .env("GIT_AUTHOR_EMAIL", "bench@example.com")
        .env("GIT_COMMITTER_NAME", "bench")
        .env("GIT_COMMITTER_EMAIL", "bench@example.com")
        .args(["-c", "gc.auto=0", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn timed<T>(f: impl FnOnce() -> T) -> (f64, T) {
    let t = Instant::now();
    let v = f();
    (t.elapsed().as_secs_f64() * 1000.0, v)
}

/// A repository on disk to import and clone from, and its time to import.
fn git_import(files: &Files, scratch: &Path, name: &str) -> (f64, std::path::PathBuf) {
    let dir = scratch.join(name);
    write_tree(&dir, files);
    let (ms, ()) = timed(|| {
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "import"]);
    });
    (ms, dir)
}

// ---------------------------------------------------------------------------
// gw

#[derive(Clone, Copy, Debug)]
enum Backend {
    Memory,
    Durable,
}

struct Gw {
    node: Node,
    _dir: Option<tempfile::TempDir>,
}

fn start_gw(backend: Backend) -> Gw {
    match backend {
        Backend::Memory => {
            let store = Arc::new(MemoryStore::new());
            let server = Server::new(Arc::clone(&store), store)
                .with_eager::<Skips>()
                .with_eager::<PathIndex>();
            Gw {
                node: Node::start(Role::Server, Arc::new(server)),
                _dir: None,
            }
        }
        Backend::Durable => {
            let dir = tempfile::tempdir().unwrap();
            let server = Server::new(
                FsBlobStore::open(dir.path().join("blobs")).unwrap(),
                SqliteStore::open(dir.path().join("meta.db")).unwrap(),
            )
            .with_eager::<Skips>()
            .with_eager::<PathIndex>();
            Gw {
                node: Node::start(Role::Server, Arc::new(server)),
                _dir: Some(dir),
            }
        }
    }
}

/// Upload every file over four connections, create one changeset holding them
/// all and land it: what importing a repository takes.
fn gw_import(gw: &Gw, files: &Files) -> ChangesetId {
    let addr = gw.node.addr;
    let chunk = files.len().div_ceil(4).max(1);
    let mut changes: Vec<Change> = Vec::with_capacity(files.len());
    std::thread::scope(|scope| {
        let handles: Vec<_> = files
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    let mut c = Client::connect_tcp(addr, &Options::default()).unwrap();
                    let contents: Vec<&[u8]> = part.iter().map(|(_, c)| c.as_slice()).collect();
                    let ids = c.upload_blobs(&repo(), &contents).unwrap();
                    part.iter()
                        .zip(ids)
                        .map(|((path, _), blob)| Change::Upsert {
                            path: RepoPath::new(path).unwrap(),
                            blob,
                            mode: FileMode::Regular,
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for h in handles {
            changes.extend(h.join().unwrap());
        }
    });
    let mut c = Client::connect_tcp(addr, &Options::default()).unwrap();
    let made = c
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: vec![],
                changes,
                author: "bench".into(),
                message: "import".into(),
                timestamp_secs: 1_700_000_000,
            },
        )
        .unwrap();
    c.land(&repo(), &made.id, &main_ref()).unwrap();
    made.id
}

// ---------------------------------------------------------------------------
// The run

/// What to measure.
#[derive(Clone, Debug)]
pub struct Plan {
    pub sizes: Vec<usize>,
    /// Timed runs of each command: 5 to 7 is typical.
    pub runs: usize,
}

pub fn git_available() -> Option<String> {
    let out = Command::new("git").arg("--version").output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Run every job on every size. Progress goes to stderr.
pub fn run(plan: &Plan) -> Result<Results, String> {
    let git_version = git_available().ok_or("git is not installed")?;
    let mut results = Results {
        machine: machine(),
        git_version,
        gw_version: format!("graftwood {}", env!("CARGO_PKG_VERSION")),
        sizes: plan.sizes.clone(),
        series: Vec::new(),
    };
    let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
    for &count in &plan.sizes {
        eprintln!("== {count} files");
        let files = generate(count);
        let one_dir = "d7".to_owned();
        let mut push = |job: Job, system: System, runs_ms: Vec<f64>| {
            eprintln!(
                "   {:<24} {:<13} median {:>9.1} ms over {} runs",
                job.label(),
                system.label(),
                Series {
                    files: count,
                    job,
                    system,
                    runs_ms: runs_ms.clone()
                }
                .median_ms(),
                runs_ms.len()
            );
            results.series.push(Series {
                files: count,
                job,
                system,
                runs_ms,
            });
        };

        // git: import, then clone from what was imported.
        let mut runs = Vec::new();
        let mut last = None;
        for i in 0..plan.runs {
            if let Some(old) = last.take() {
                let _ = std::fs::remove_dir_all(old);
            }
            let (ms, dir) = git_import(&files, scratch.path(), &format!("git-import-{count}-{i}"));
            runs.push(ms);
            last = Some(dir);
        }
        push(Job::Import, System::Git, runs);
        let source = last.expect("at least one run");
        git(&source, &["config", "uploadpack.allowFilter", "true"]);
        let url = format!("file://{}", source.display());

        let mut runs = Vec::new();
        for i in 0..plan.runs {
            let dest = scratch.path().join(format!("git-clone-{count}-{i}"));
            let (ms, ()) = timed(|| {
                git(
                    scratch.path(),
                    &["clone", "-q", &url, dest.to_str().unwrap()],
                )
            });
            runs.push(ms);
            let _ = std::fs::remove_dir_all(dest);
        }
        push(Job::CloneAll, System::Git, runs);

        let clone = scratch.path().join(format!("git-work-{count}"));
        git(
            scratch.path(),
            &["clone", "-q", &url, clone.to_str().unwrap()],
        );
        let mut runs = Vec::new();
        for i in 0..plan.runs {
            let file = clone.join(&files[(i * 13) % count].0);
            let mut text = std::fs::read(&file).unwrap();
            text.extend_from_slice(format!("// edit {i}\n").as_bytes());
            std::fs::write(&file, text).unwrap();
            let rel = files[(i * 13) % count].0.clone();
            let (ms, ()) = timed(|| {
                git(&clone, &["add", &rel]);
                git(&clone, &["commit", "-q", "-m", "edit"]);
            });
            runs.push(ms);
        }
        push(Job::CommitOne, System::Git, runs);

        let mut runs = Vec::new();
        for i in 0..plan.runs {
            let dest = scratch.path().join(format!("git-sparse-{count}-{i}"));
            let (ms, ()) = timed(|| {
                git(
                    scratch.path(),
                    &[
                        "clone",
                        "-q",
                        "--filter=blob:none",
                        "--sparse",
                        &url,
                        dest.to_str().unwrap(),
                    ],
                );
                git(&dest, &["sparse-checkout", "set", &one_dir]);
            });
            runs.push(ms);
            let _ = std::fs::remove_dir_all(dest);
        }
        push(Job::CloneDir, System::Git, runs);
        let _ = std::fs::remove_dir_all(&source);
        let _ = std::fs::remove_dir_all(&clone);

        // gw on each backend.
        for (system, backend) in [
            (System::GwMemory, Backend::Memory),
            (System::GwDurable, Backend::Durable),
        ] {
            let mut runs = Vec::new();
            let mut last: Option<(Gw, ChangesetId)> = None;
            for _ in 0..plan.runs {
                drop(last.take());
                let gw = start_gw(backend);
                let (ms, tip) = timed(|| gw_import(&gw, &files));
                runs.push(ms);
                last = Some((gw, tip));
            }
            push(Job::Import, system, runs);
            let (gw, tip) = last.expect("at least one run");
            let addr = gw.node.addr;

            let mut runs = Vec::new();
            for i in 0..plan.runs {
                let work = scratch.path().join(format!("gw-clone-{count}-{i}"));
                let (ms, _) = timed(|| one_checkout(addr, &tip, &work));
                runs.push(ms);
                let _ = std::fs::remove_dir_all(work);
            }
            push(Job::CloneAll, system, runs);

            let work = scratch.path().join(format!("gw-work-{count}"));
            one_checkout(addr, &tip, &work);
            let mut wc = WorkingCopy::open(&work.join("tree")).map_err(|e| e.to_string())?;
            let mut client = Client::connect_tcp(addr, &Options::default()).unwrap();
            let mut runs = Vec::new();
            for i in 0..plan.runs {
                let rel = files[(i * 13) % count].0.clone();
                let file = work.join("tree").join(&rel);
                let mut text = std::fs::read(&file).unwrap();
                text.extend_from_slice(format!("// edit {i}\n").as_bytes());
                std::fs::write(&file, text).unwrap();
                let (ms, done) = timed(|| {
                    wc.commit(
                        &mut client,
                        &CommitSpec {
                            message: "edit".into(),
                            author: "bench".into(),
                            // The one file, as `git add FILE && git commit` does.
                            paths: Some(vec![rel.clone()]),
                            allow_empty: false,
                        },
                    )
                });
                done.map_err(|e| e.to_string())?;
                runs.push(ms);
            }
            push(Job::CommitOne, system, runs);
            let _ = std::fs::remove_dir_all(&work);

            let mut runs = Vec::new();
            for i in 0..plan.runs {
                let work = scratch.path().join(format!("gw-dir-{count}-{i}"));
                let (ms, _) = timed(|| {
                    one_checkout_sparse(addr, &tip, &work, std::slice::from_ref(&one_dir))
                });
                runs.push(ms);
                let _ = std::fs::remove_dir_all(work);
            }
            push(Job::CloneDir, system, runs);
        }
    }
    Ok(results)
}

fn machine() -> String {
    let cpu = Command::new("sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .or_else(|| {
            std::fs::read_to_string("/proc/cpuinfo").ok().and_then(|t| {
                t.lines()
                    .find(|l| l.starts_with("model name"))
                    .and_then(|l| l.split(':').nth(1))
                    .map(|s| s.trim().to_owned())
            })
        })
        .unwrap_or_else(|| "unknown CPU".into());
    format!(
        "{cpu}, {} cores, {} {}",
        std::thread::available_parallelism().map_or(1, usize::from),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

// Rendering lives in its own file.
pub use render::{render_readme, render_svg};

mod render;
