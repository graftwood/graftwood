//! Drawing the comparison: a grouped bar chart as SVG, and the methodology
//! page with the raw numbers.

use std::fmt::Write;

use super::{Job, Results, System};

const WIDTH: f64 = 1200.0;
const CARD_X: f64 = 32.0;
const LABEL_RIGHT: f64 = 400.0;
const PLOT_LEFT: f64 = 420.0;
const PLOT_RIGHT: f64 = 940.0;
const RATIO_X: f64 = 1010.0;
const BAR_H: f64 = 22.0;
const BAR_GAP: f64 = 3.0;
const GROUP_PITCH: f64 = 100.0;

const PAGE: &str = "#e8e5dc";
const CARD: &str = "#faf9f5";
const INK: &str = "#1a1a1a";
const MUTED: &str = "#6b6860";
const GRID: &str = "#e2dfd6";

fn colour(system: System) -> &'static str {
    match system {
        System::Git => "#706d65",
        System::GwMemory => "#dd7a5b",
        System::GwDurable => "#b8472b",
    }
}

/// A time in the unit that reads best: 1.6 ms, 47 ms, 2.5 s.
pub fn format_ms(ms: f64) -> String {
    if ms >= 1000.0 {
        let s = ms / 1000.0;
        if s >= 10.0 {
            format!("{s:.0} s")
        } else {
            format!("{s:.1} s")
        }
    } else if ms >= 10.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{ms:.1} ms")
    }
}

fn format_ratio(r: f64) -> String {
    if r >= 10.0 {
        format!("×{r:.0}")
    } else if r >= 1.0 {
        format!("×{r:.1}")
    } else {
        format!("×{r:.2}")
    }
}

/// A round axis maximum at or above `max`, and its step, for about four
/// intervals.
fn axis(max: f64, in_seconds: bool) -> (f64, f64) {
    let unit = if in_seconds { 1000.0 } else { 1.0 };
    let m = (max / unit).max(1e-9);
    let magnitude = 10f64.powf(m.log10().floor());
    // The smallest "nice" step for which at most five intervals cover m.
    let mut step = magnitude * 5.0;
    for scale in [1.0, 2.0, 2.5, 5.0, 10.0, 20.0, 25.0, 50.0] {
        step = magnitude / 10.0 * scale;
        if (m / step).ceil() <= 5.0 {
            break;
        }
    }
    let top = (m / step).ceil() * step;
    (top * unit, step * unit)
}

fn tick_label(ms: f64, in_seconds: bool) -> String {
    if in_seconds {
        let s = ms / 1000.0;
        if (s - s.round()).abs() < 1e-9 {
            format!("{s:.0} s")
        } else {
            format!("{s:.1} s")
        }
    } else if (ms - ms.round()).abs() < 1e-9 {
        format!("{ms:.0} ms")
    } else {
        format!("{ms:.1} ms")
    }
}

fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The chart for `results`, in the style of the README.
pub fn render_svg(results: &Results) -> String {
    let jobs_per_panel = 2;
    let panel_h = GROUP_PITCH * jobs_per_panel as f64 + 52.0;
    let heading_h = 46.0;
    let sizes = &results.sizes;
    let height = 64.0 + 70.0 + sizes.len() as f64 * (heading_h + 2.0 * panel_h + 28.0) + 70.0;

    let mut o = String::new();
    let _ = write!(
        o,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {height}" width="{WIDTH}" height="{height}" font-family="-apple-system, BlinkMacSystemFont, 'Segoe UI', Helvetica, Arial, sans-serif" role="img" aria-label="Graftwood against git on synthetic repositories: median time to import, clone, commit and sparse-clone">
<rect width="{WIDTH}" height="{height}" fill="{PAGE}"/>
<text x="{}" y="56" text-anchor="middle" font-size="36" font-weight="700" fill="{INK}">Graftwood vs git on synthetic repositories</text>
<rect x="{CARD_X}" y="92" width="{}" height="{}" rx="28" fill="{CARD}"/>
"#,
        WIDTH / 2.0,
        WIDTH - 2.0 * CARD_X,
        height - 92.0 - 32.0,
    );

    // Legend.
    let legend_w = 380.0;
    let lx = PLOT_LEFT - 2.0;
    let _ = write!(
        o,
        r#"<rect x="{lx}" y="125" width="{legend_w}" height="34" rx="9" fill="{CARD}" stroke="{INK}" stroke-width="1.2"/>"#
    );
    let mut x = lx + 18.0;
    for system in System::ALL {
        let _ = write!(
            o,
            r#"<rect x="{x}" y="135" width="14" height="14" rx="3" fill="{}"/><text x="{}" y="147" font-size="15" fill="{INK}">{}</text>"#,
            colour(system),
            x + 22.0,
            system.label()
        );
        x += match system {
            System::Git => 70.0,
            System::GwMemory => 134.0,
            System::GwDurable => 0.0,
        };
    }

    let mut y = 190.0;
    for &files in sizes {
        let _ = write!(
            o,
            r#"<text x="{PLOT_LEFT}" y="{}" font-size="21" font-weight="700" fill="{INK}">Repository with {} files</text><text x="{RATIO_X}" y="{}" font-size="15" fill="{MUTED}">gw (durable) vs git</text>"#,
            y + 10.0,
            thousands(files),
            y + 10.0,
        );
        y += heading_h;
        for panel in Job::ALL.chunks(jobs_per_panel) {
            // One axis per panel, as wide as its longest bar.
            let max = panel
                .iter()
                .flat_map(|j| {
                    System::ALL.map(|s| results.get(files, *j, s).map_or(0.0, |x| x.median_ms()))
                })
                .fold(0.0, f64::max);
            let in_seconds = max >= 2000.0;
            let (top, step) = axis(max, in_seconds);
            let scale = (PLOT_RIGHT - PLOT_LEFT) / top;
            let plot_top = y;
            let plot_bottom = y + GROUP_PITCH * panel.len() as f64 - 6.0;

            // Grid and axis.
            let mut t = 0.0;
            while t <= top + step * 0.01 {
                let gx = PLOT_LEFT + t * scale;
                let _ = write!(
                    o,
                    r#"<line x1="{gx}" y1="{plot_top}" x2="{gx}" y2="{plot_bottom}" stroke="{GRID}" stroke-width="1.2"/><text x="{gx}" y="{}" text-anchor="middle" font-size="14" fill="{MUTED}">{}</text>"#,
                    plot_bottom + 24.0,
                    tick_label(t, in_seconds),
                );
                t += step;
            }
            let _ = write!(
                o,
                r#"<line x1="{PLOT_LEFT}" y1="{plot_top}" x2="{PLOT_LEFT}" y2="{plot_bottom}" stroke="{MUTED}" stroke-width="1.6"/><line x1="{PLOT_LEFT}" y1="{plot_bottom}" x2="{PLOT_RIGHT}" y2="{plot_bottom}" stroke="{MUTED}" stroke-width="1.6"/>"#
            );

            for (i, job) in panel.iter().enumerate() {
                let gy = plot_top + 14.0 + GROUP_PITCH * i as f64;
                let block = 3.0 * BAR_H + 2.0 * BAR_GAP;
                let _ = write!(
                    o,
                    r#"<text x="{LABEL_RIGHT}" y="{}" text-anchor="end" font-size="17" fill="{INK}">{}</text>"#,
                    gy + block / 2.0 + 6.0,
                    esc(job.label())
                );
                for (b, system) in System::ALL.into_iter().enumerate() {
                    let Some(series) = results.get(files, *job, system) else {
                        continue;
                    };
                    let ms = series.median_ms();
                    let by = gy + b as f64 * (BAR_H + BAR_GAP);
                    let w = (ms * scale).max(2.0);
                    let _ = write!(
                        o,
                        r#"<rect x="{PLOT_LEFT}" y="{by}" width="{w}" height="{BAR_H}" rx="3" fill="{}"/><text x="{}" y="{}" font-size="14" font-weight="600" fill="{INK}">{}</text>"#,
                        colour(system),
                        PLOT_LEFT + w + 8.0,
                        by + 16.0,
                        format_ms(ms)
                    );
                }
                if let Some(r) = results.speedup(files, *job) {
                    let (weight, fill) = if r >= 1.0 {
                        ("700", INK)
                    } else {
                        ("600", MUTED)
                    };
                    let _ = write!(
                        o,
                        r#"<text x="{RATIO_X}" y="{}" font-size="17" font-weight="{weight}" fill="{fill}">{}</text>"#,
                        gy + block / 2.0 + 6.0,
                        format_ratio(r)
                    );
                }
            }
            y += GROUP_PITCH * panel.len() as f64 + 52.0;
        }
        y += 28.0;
    }

    let (low, high) = results.runs();
    let runs = if low == high {
        format!("{low}")
    } else {
        format!("{low}–{high}")
    };
    let _ = write!(
        o,
        r#"<text x="{}" y="{}" text-anchor="middle" font-size="15" fill="{MUTED}">Median time</text>
<text x="{}" y="{}" text-anchor="middle" font-size="13" fill="{MUTED}">Synthetic repositories of 4 KiB files on a single machine; median of {runs} runs per command.</text>
<text x="{}" y="{}" text-anchor="middle" font-size="13" fill="{MUTED}">gw (durable) syncs every write to disk before it answers; gw (memory) does not. Methodology, spreads and raw numbers: benchmarks/README.md</text>
</svg>
"#,
        (PLOT_LEFT + PLOT_RIGHT) / 2.0,
        height - 76.0,
        WIDTH / 2.0,
        height - 56.0,
        WIDTH / 2.0,
        height - 38.0,
    );
    o
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `benchmarks/README.md`: how it was measured, and every number.
pub fn render_readme(results: &Results) -> String {
    let mut o = String::new();
    let (low, high) = results.runs();
    let _ = writeln!(o, "# gw against git\n");
    let _ = writeln!(
        o,
        "![Graftwood against git on synthetic repositories](comparison.svg)\n"
    );
    let _ = writeln!(
        o,
        "Regenerate with `cargo run --release -p graftwood-bench --bin graftwood-compare -- --out benchmarks` (about twenty minutes, most of it the durable import of 10,000 files). `results.json` holds every timing; `--render-only` redraws the chart and this page from it.\n"
    );
    let _ = writeln!(o, "## What was measured\n");
    let _ = writeln!(o, "- **Machine:** {}.", results.machine);
    let _ = writeln!(
        o,
        "- **git:** {}. **gw:** {}.",
        results.git_version, results.gw_version
    );
    let _ = writeln!(
        o,
        "- **Repositories:** synthetic, of {} files of 4 KiB each (compressible text, every file different) in 50 top-level directories. Generating them is not timed.",
        results
            .sizes
            .iter()
            .map(|n| thousands(*n))
            .collect::<Vec<_>>()
            .join(" and ")
    );
    let _ = writeln!(
        o,
        "- **Runs:** each command {low}{} times, fresh each time; the chart shows the median.",
        if low == high {
            String::new()
        } else {
            format!(" to {high}")
        }
    );
    let _ = writeln!(o, "\n### The four jobs\n");
    let _ = writeln!(o, "| Job | git | gw |\n|---|---|---|");
    let _ = writeln!(
        o,
        "| Import a repository | `git init`, `git add -A`, `git commit` in a directory that already holds the files | Upload every file over four connections, create one changeset holding them all, land it |"
    );
    let _ = writeln!(
        o,
        "| Clone everything | `git clone file://…` of the imported repository | A complete checkout from the server with an empty client cache (fetch trees, then blobs, write the files and the working-copy state) |"
    );
    let _ = writeln!(
        o,
        "| Commit one changed file | Edit a file, `git add` it, `git commit` | Edit a file in a checkout, `gw commit FILE` (which looks only at that file, uploads the blob and creates the changeset on the server) |"
    );
    let _ = writeln!(
        o,
        "| Clone one directory | `git clone --filter=blob:none --sparse`, then `git sparse-checkout set d7` (a partial sparse clone, git's answer to the same job) | A checkout limited to `d7` |"
    );
    let _ = writeln!(o, "\n### The three systems\n");
    let _ = writeln!(
        o,
        "- **git:** the real `git`, with the user and system configuration ignored and automatic gc off, on the same disk."
    );
    let _ = writeln!(
        o,
        "- **gw (memory):** a graftwood server keeping everything in memory, over loopback TCP, driven by the real client library. Nothing is written to disk by the server."
    );
    let _ = writeln!(
        o,
        "- **gw (durable):** the same server on SQLite (every transaction synced) and a blob directory (every file synced), as it runs in production. The ratio column in the chart compares this one with git, because git also writes to disk."
    );
    let _ = writeln!(o, "\n## What this does and does not show\n");
    let _ = writeln!(
        o,
        "- The server and the client share one machine, so there is no network latency and no bandwidth limit. A real deployment adds both, which hurts a full clone of a big repository more than a sparse one, and gw's daemon and cache (not used here) take it back."
    );
    let _ = writeln!(
        o,
        "- git's delta compression makes its clones smaller than gw's transfers; this measures time, not bytes."
    );
    let _ = writeln!(
        o,
        "- A repository of 4 KiB files in one commit is the case a monorepo import and a CI checkout look like. It says nothing about git's strengths: long histories, branching, offline work."
    );
    let _ = writeln!(
        o,
        "- **Syncing is not the same on every system.** gw (durable) does not answer until the data is on the drive: each uploaded batch of blobs is pushed to disk and ends with one flush of the drive's own cache (ADR 0065), and every SQLite commit is synced. git, by default, does not sync the loose objects it writes at all. So the durable server does more work per write than git does; gw (memory) shows the design without it. On macOS a flush of the drive's cache is slow, so a Mac is a harsh place for the durable server, and Linux on a server disk is kinder."
    );
    let _ = writeln!(
        o,
        "- **A full clone is many small requests** (every blob is its own fetch and its own file in the client's cache), where git streams one pack. That is the job where gw is least ahead. A batched fetch would close the gap (roadmap D.9)."
    );
    let _ = writeln!(o, "\n## Raw numbers\n");
    let _ = writeln!(
        o,
        "Milliseconds. *median* is what the chart shows; *min* and *max* are the spread.\n"
    );
    for &files in &results.sizes {
        let _ = writeln!(o, "### {} files\n", thousands(files));
        let _ = writeln!(
            o,
            "| Job | System | median | min | max | runs |\n|---|---|---:|---:|---:|---:|"
        );
        for job in Job::ALL {
            for system in System::ALL {
                if let Some(s) = results.get(files, job, system) {
                    let _ = writeln!(
                        o,
                        "| {} | {} | {:.1} | {:.1} | {:.1} | {} |",
                        job.label(),
                        system.label(),
                        s.median_ms(),
                        s.min_ms(),
                        s.max_ms(),
                        s.runs_ms.len()
                    );
                }
            }
        }
        let _ = writeln!(o);
        let _ = writeln!(
            o,
            "gw (durable) against git, git ÷ gw (above ×1 gw is faster, below it slower): {}\n",
            Job::ALL
                .iter()
                .filter_map(|j| results.speedup(files, *j).map(|r| format!(
                    "{} {}",
                    j.label().to_lowercase(),
                    format_ratio(r)
                )))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    o
}
