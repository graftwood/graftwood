//! Keeping results, and noticing when they get worse (task 5.16, ADR 0040).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};

/// One scenario, run once.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub time: u64,
    pub gw_version: String,
    /// A hash of the skill's text, so results can be tied to what was taught.
    pub skill_hash: String,
    /// Whether the skill was installed for the run.
    pub skill: bool,
    pub agent: String,
    pub scenario: String,
    pub success: bool,
    /// Calls to `gw`, including ones that failed.
    pub steps: u64,
    pub seconds: f64,
    pub why: Option<String>,
}

impl Record {
    pub fn to_json(&self) -> Value {
        json!({
            "time": self.time, "gw_version": self.gw_version, "skill_hash": self.skill_hash,
            "skill": self.skill, "agent": self.agent, "scenario": self.scenario,
            "success": self.success, "steps": self.steps, "seconds": self.seconds, "why": self.why,
        })
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            time: v["time"].as_u64()?,
            gw_version: v["gw_version"].as_str()?.to_owned(),
            skill_hash: v["skill_hash"].as_str()?.to_owned(),
            skill: v["skill"].as_bool()?,
            agent: v["agent"].as_str()?.to_owned(),
            scenario: v["scenario"].as_str()?.to_owned(),
            success: v["success"].as_bool()?,
            steps: v["steps"].as_u64()?,
            seconds: v["seconds"].as_f64()?,
            why: v["why"].as_str().map(str::to_owned),
        })
    }
}

pub fn append(path: &Path, records: &[Record]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    for r in records {
        writeln!(file, "{}", r.to_json())?;
    }
    Ok(())
}

pub fn read(path: &Path) -> std::io::Result<Vec<Record>> {
    Ok(std::fs::read_to_string(path)?
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| Record::from_json(&v))
        .collect())
}

/// What a group of runs of one scenario by one agent amounts to.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub agent: String,
    pub scenario: String,
    pub skill: bool,
    pub runs: u64,
    pub success_rate: f64,
    /// The median over successful runs, or 0 if none succeeded.
    pub median_steps: f64,
}

pub fn median(mut values: Vec<u64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid] as f64
    } else {
        (values[mid - 1] + values[mid]) as f64 / 2.0
    }
}

pub fn summarize(records: &[Record]) -> Vec<Summary> {
    let mut groups: BTreeMap<(String, String, bool), Vec<&Record>> = BTreeMap::new();
    for r in records {
        groups
            .entry((r.agent.clone(), r.scenario.clone(), r.skill))
            .or_default()
            .push(r);
    }
    groups
        .into_iter()
        .map(|((agent, scenario, skill), rs)| {
            let wins: Vec<u64> = rs.iter().filter(|r| r.success).map(|r| r.steps).collect();
            Summary {
                agent,
                scenario,
                skill,
                runs: rs.len() as u64,
                success_rate: wins.len() as f64 / rs.len() as f64,
                median_steps: median(wins),
            }
        })
        .collect()
}

pub fn summaries_to_json(summaries: &[Summary]) -> Value {
    json!({"entries": summaries.iter().map(|s| json!({
        "agent": s.agent, "scenario": s.scenario, "skill": s.skill, "runs": s.runs,
        "success_rate": s.success_rate, "median_steps": s.median_steps,
    })).collect::<Vec<_>>()})
}

pub fn summaries_from_json(v: &Value) -> Vec<Summary> {
    v["entries"]
        .as_array()
        .map(|es| {
            es.iter()
                .filter_map(|e| {
                    Some(Summary {
                        agent: e["agent"].as_str()?.to_owned(),
                        scenario: e["scenario"].as_str()?.to_owned(),
                        skill: e["skill"].as_bool()?,
                        runs: e["runs"].as_u64()?,
                        success_rate: e["success_rate"].as_f64()?,
                        median_steps: e["median_steps"].as_f64()?,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// How much worse than the baseline is allowed before it is called a
/// regression: success may drop by this much, and steps may grow by half plus
/// two (agents vary, so small wobbles are not alarming).
pub const SUCCESS_TOLERANCE: f64 = 0.15;

/// Compare new results with a baseline. Returns one line for each regression.
pub fn regressions(baseline: &[Summary], current: &[Summary]) -> Vec<String> {
    let mut found = Vec::new();
    for now in current {
        let Some(before) = baseline
            .iter()
            .find(|b| b.agent == now.agent && b.scenario == now.scenario && b.skill == now.skill)
        else {
            continue;
        };
        let name = format!(
            "{} / {}{}",
            now.agent,
            now.scenario,
            if now.skill {
                ""
            } else {
                " (without the skill)"
            }
        );
        if now.success_rate < before.success_rate - SUCCESS_TOLERANCE {
            found.push(format!(
                "{name}: success fell from {:.0}% to {:.0}%",
                before.success_rate * 100.0,
                now.success_rate * 100.0
            ));
        }
        if before.median_steps > 0.0 && now.median_steps > before.median_steps * 1.5 + 2.0 {
            found.push(format!(
                "{name}: median steps rose from {} to {}",
                before.median_steps, now.median_steps
            ));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(agent: &str, scenario: &str, success: bool, steps: u64) -> Record {
        Record {
            time: 1,
            gw_version: "0.1.0".into(),
            skill_hash: "h".into(),
            skill: true,
            agent: agent.into(),
            scenario: scenario.into(),
            success,
            steps,
            seconds: 1.5,
            why: None,
        }
    }

    #[test]
    fn records_round_trip_through_a_file_and_accumulate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/results.jsonl");
        append(&path, &[rec("a", "s", true, 3)]).unwrap();
        append(&path, &[rec("a", "s", false, 9)]).unwrap();
        let back = read(&path).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0], rec("a", "s", true, 3));
        std::fs::write(&path, "not json\n").unwrap();
        assert!(read(&path).unwrap().is_empty(), "bad lines are skipped");
    }

    #[test]
    fn medians_and_summaries() {
        assert_eq!(median(vec![]), 0.0);
        assert_eq!(median(vec![5]), 5.0);
        assert_eq!(median(vec![1, 9, 3]), 3.0);
        assert_eq!(median(vec![1, 2, 3, 10]), 2.5);
        let s = summarize(&[
            rec("a", "x", true, 4),
            rec("a", "x", true, 6),
            rec("a", "x", false, 20),
            rec("b", "x", true, 1),
        ]);
        let a = s.iter().find(|s| s.agent == "a").unwrap();
        assert_eq!(
            (a.runs, a.median_steps),
            (3, 5.0),
            "failures do not count towards steps"
        );
        assert!((a.success_rate - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(summaries_from_json(&summaries_to_json(&s)), s);
    }

    #[test]
    fn regressions_are_noticed_and_wobble_is_not() {
        let base = summarize(&[
            rec("a", "x", true, 4),
            rec("a", "x", true, 4),
            rec("a", "y", true, 10),
        ]);
        // Same again: fine.
        assert!(regressions(&base, &base).is_empty());
        // A bit slower is fine. A lot slower is not.
        let wobble = summarize(&[rec("a", "x", true, 7), rec("a", "x", true, 7)]);
        assert!(
            regressions(&base, &wobble).is_empty(),
            "7 is within 4 * 1.5 + 2"
        );
        let slow = summarize(&[rec("a", "x", true, 9), rec("a", "x", true, 9)]);
        let found = regressions(&base, &slow);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("steps rose from 4 to 9"));
        // Failing is a regression.
        let broke = summarize(&[rec("a", "x", false, 3), rec("a", "x", false, 3)]);
        assert!(
            regressions(&base, &broke)
                .iter()
                .any(|l| l.contains("success fell"))
        );
        // Something not in the baseline, or another agent, is not compared.
        assert!(regressions(&base, &summarize(&[rec("z", "x", false, 99)])).is_empty());
    }
}
