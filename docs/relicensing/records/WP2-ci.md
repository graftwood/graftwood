# Record: WP2, CI, release, and repository templates

- **Plan:** [`../../plans/graftwood-apache-relicensing.md`](../../plans/graftwood-apache-relicensing.md)
- **Specification:** [`../specs/WP2-ci.md`](../specs/WP2-ci.md); manifest [`../work-items/WP2.manifest`](../work-items/WP2.manifest)
- **Date:** 2026-12-12
- **Replaced (whole files):** `.github/workflows/ci.yml`, `.github/workflows/release.yml`, `.github/scripts/check-file-coverage.sh`,
  `.github/dependabot.yml`, `.github/ISSUE_TEMPLATE/{bug_report,feature_request,config}.yml`, `.github/PULL_REQUEST_TEMPLATE.md` (544 expressive lines).

## Who did what

- **Specifier:** a separate agent that read the originals and described each job functionally, with the names, pins, commands, artifacts and
  ordering that other files depend on. It wrote two acceptance checks that pass against the originals: a script comparing the set of
  jobs, steps, pins, artifacts, gates and commands the workflows define with a 343-fact baseline recorded from the originals
  (`work-items/WP2-compare-jobs.sh` and `WP2-jobs.expected`), and a contract test of the coverage script (`.github/scripts/test/check-file-coverage-contract.test.sh`).
- **Implementer:** a freshly started subagent in a copy of the tree with no history, without the eight files, with the specification, the
  two acceptance checks, and the brief ([`WP2-implementer-brief.md`](WP2-implementer-brief.md)). **It could see the baseline file, which
  holds facts (names, pins, commands) and no YAML.** It reported no reads outside the tree (its own report). `actionlint` with shellcheck
  passes on all three workflows.
- **Reviewer:** the maintainer's agent, below.

## Similarity

| File | Shared 8-token shingles | Longest common run |
| --- | --- | --- |
| `.github/workflows/ci.yml` | 64.4% | 152 |
| `.github/workflows/release.yml` | 59.2% | 249 |
| `.github/scripts/check-file-coverage.sh` | 39.5% | 78 |
| `.github/dependabot.yml` | 53.2% | 25 |
| `.github/ISSUE_TEMPLATE/bug_report.yml` | 59.0% | 55 |
| `.github/ISSUE_TEMPLATE/feature_request.yml` | 53.6% | 37 |
| `.github/ISSUE_TEMPLATE/config.yml` | 62.8% | 34 |
| `.github/PULL_REQUEST_TEMPLATE.md` | 45.1% | 80 |


**Reviewer's reading.** A workflow is almost entirely facts that other things depend on: job ids and display names (branch protection and
the packaging workflow refer to them), the pinned action commits, the tools and versions, the four contract commands, the artifact names the release
jobs download, and the order of version bump, validation, tag, packaging and publication. The specification fixed them and the
comparison script enforces them, so the new files share them with the originals by necessity, which is why these two files are the
most similar of the package (59% to 64%). The surrounding structure and the shell wrapped around the commands (how a version is computed,
how targets are dispatched, how inputs reach the shell) were written independently. The issue forms are a schema with fixed field ids and
labels; their descriptive text was reworded in a second pass. The 269 distinct line texts that remain identical are in
[`../exceptions/WP2.tsv`](../exceptions/WP2.tsv) with the reason for each.

## Limits of this record

The workflows cannot be run before they are merged, so the check that they work is `actionlint` and the comparison script, and then this pull
request's own CI run, since a workflow change takes effect in the pull request that makes it. The other limits are those of WP3.

## Result

`authorship.sh` reports no expressive line of the second contributor under `.github/` outside the exceptions.
