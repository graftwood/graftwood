#!/usr/bin/env bash
# Acceptance check of relicensing work package WP2 (the CI and release workflows): lists what
# `ci.yml` and `release.yml` define that something else depends on, and compares it with a baseline, so
# a rewrite cannot silently drop a job, a step name, an artifact, a pin, or a gate.
#
#   docs/relicensing/work-items/WP2-compare-jobs.sh [NEW_DIR [BASELINE]]
#   docs/relicensing/work-items/WP2-compare-jobs.sh --print [DIR]
#
# NEW_DIR   directory holding ci.yml and release.yml (default `.github/workflows`)
# BASELINE  an inventory file (default `WP2-jobs.expected` beside this script, recorded from the
#           original workflows) or a directory of workflows to take the inventory of
# --print   writes the inventory of DIR to standard output instead of comparing (how the baseline was made)
#
# The inventory has one line per fact: workflow name and triggers, dispatch inputs, each job's id, display
# name, runner, needs, condition, permissions, outputs, and matrix; each step's name; every `uses:` with its
# pin; every artifact name; and, per step, the cargo, script, and pnpm commands it runs. Exits 1 when a
# line of the baseline is missing from the new workflows (extra lines are listed but allowed), 2 on misuse.
set -euo pipefail
export LC_ALL=C
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

inventory() {
  ruby -ryaml -e '
    dir = ARGV[0]
    out = []
    %w[ci.yml release.yml].each do |file|
      doc = YAML.safe_load(File.read(File.join(dir, file)), aliases: false)
      out << "#{file} workflow-name #{doc["name"]}"
      trig = doc.key?("on") ? doc["on"] : doc[true]
      trig = {trig => nil} if trig.is_a?(String)
      trig = trig.to_h { |k| [k, nil] } if trig.is_a?(Array)
      trig.each do |event, cfg|
        out << "#{file} trigger #{event}"
        ((cfg || {})["inputs"] || {}).each do |name, spec|
          out << "#{file} input #{name} type=#{spec["type"]} required=#{spec["required"].inspect} default=#{spec["default"].inspect} options=#{(spec["options"] || []).join("|")}"
        end
      end
      out << "#{file} workflow-permissions #{(doc["permissions"] || {}).sort.map { |k, v| "#{k}=#{v}" }.join(",")}"
      out << "#{file} workflow-concurrency #{(doc["concurrency"] || {}).sort.map { |k, v| "#{k}=#{v}" }.join(",")}"
      (doc["env"] || {}).each { |k, v| out << "#{file} workflow-env #{k}=#{v}" }
      doc["jobs"].each do |id, job|
        out << "#{file} job #{id} name=#{job["name"]}"
        out << "#{file} job #{id} runs-on=#{job["runs-on"]}"
        out << "#{file} job #{id} needs=#{Array(job["needs"]).sort.join(",")}"
        out << "#{file} job #{id} if=#{job["if"]}"
        out << "#{file} job #{id} permissions=#{(job["permissions"] || {}).sort.map { |k, v| "#{k}=#{v}" }.join(",")}"
        out << "#{file} job #{id} container=#{job["container"]}"
        out << "#{file} job #{id} working-directory=#{(job.dig("defaults", "run") || {})["working-directory"]}"
        (job["outputs"] || {}).each { |k, v| out << "#{file} job #{id} output #{k}=#{v}" }
        if job["strategy"]
          out << "#{file} job #{id} fail-fast=#{job["strategy"]["fail-fast"].inspect}"
          (job["strategy"].dig("matrix", "include") || []).each do |entry|
            out << "#{file} job #{id} matrix #{entry.sort.map { |k, v| "#{k}=#{v}" }.join(",")}"
          end
        end
        out << "#{file} job #{id} order #{(job["steps"] || []).map { |st| st["name"] }.compact.join(" > ")}"
        (job["steps"] || []).each do |step|
          label = step["name"] || (step["uses"] ? "(uses #{step["uses"].split("@").first})" : "(run #{step["run"].to_s.lines.first.to_s.strip})")
          out << "#{file} job #{id} step #{label}" if step["name"]
          out << "#{file} job #{id} step-id #{step["id"]}" if step["id"]
          out << "#{file} job #{id} step #{label} if=#{step["if"]}" if step["if"]
          out << "#{file} job #{id} uses #{step["uses"]}" if step["uses"]
          (step["with"] || {}).each do |k, v|
            next unless %w[name path tool toolchain components targets command node-version cache cache-dependency-path package_json_file pattern merge-multiple subject-path if-no-files-found persist-credentials fetch-depth ref key].include?(k)
            out << "#{file} job #{id} step #{label} with #{k}=#{v.to_s.strip.gsub(/\s*\n\s*/, " ")}"
          end
          (step["env"] || {}).each { |k, v| out << "#{file} job #{id} step #{label} env #{k}=#{v}" }
          out << "#{file} job #{id} step #{label} working-directory=#{step["working-directory"]}" if step["working-directory"]
          next unless step["run"]
          step["run"].lines.map(&:strip).each do |line|
            next unless line =~ /\A(GRAFTWOOD_LIVE_TESTS=1 )?(cargo |pnpm |\.github\/scripts\/|\.\.\/\.\.\/\.github\/scripts\/|brew |sudo apt-get |gh |sha256sum|git (push|tag|add|commit|fetch|config))/
            out << "#{file} job #{id} step #{label} run #{line.sub(/ \\\z/, "")}"
          end
        end
      end
    end
    puts out.uniq.sort
  ' "$1"
}

if [[ "${1:-}" == "--print" ]]; then
  inventory "${2:-.github/workflows}"
  exit 0
fi

new_dir="${1:-.github/workflows}"
baseline="${2:-$here/WP2-jobs.expected}"
[[ -d "$new_dir" ]] || { echo "no such directory: $new_dir" >&2; exit 2; }
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
if [[ -d "$baseline" ]]; then inventory "$baseline" | sort -u >"$tmp/old"; else sort -u "$baseline" >"$tmp/old"; fi
inventory "$new_dir" | sort -u >"$tmp/new"

missing="$(comm -23 "$tmp/old" "$tmp/new")"
extra="$(comm -13 "$tmp/old" "$tmp/new")"
if [[ -n "$extra" ]]; then
  echo "added (allowed):"
  printf '  + %s\n' "${extra//$'\n'/$'\n'  + }"
fi
if [[ -n "$missing" ]]; then
  echo "MISSING from $new_dir (the baseline has these):" >&2
  printf '  - %s\n' "${missing//$'\n'/$'\n'  - }" >&2
  exit 1
fi
echo "ok: every job, step name, pin, artifact, gate, and command of the baseline is present in $new_dir ($(wc -l <"$tmp/old" | tr -d ' ') facts)"
