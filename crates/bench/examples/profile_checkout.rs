use graftwood_bench::compare::generate;
use graftwood_bench::{Fleet, one_checkout};
fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000);
    let loops: usize = std::env::args()
        .nth(2)
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);
    let fleet = Fleet::start();
    let files = generate(n);
    let tip = fleet.populate_files(&files);
    for i in 0..loops {
        let dir = fleet.scratch().join(format!("co{i}"));
        let t = std::time::Instant::now();
        one_checkout(fleet.server, &tip, &dir);
        eprintln!("checkout {i}: {:?}", t.elapsed());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
