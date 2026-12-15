# 0033: Ignore rules

Status: Proposed. Roadmap: 5.6. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **`.gwignore` files in the gitignore style**, in the commonly used subset: comments, `!` negation, trailing `/` for directories, anchoring by a slash in the middle, `*`, `?` and `**`. Character classes are not supported. The syntax is familiar to people and to agents, which matters more than being new.
- **Last match wins, deeper files come later**, and nothing inside an ignored directory can be brought back, as in git. That rule is what lets a walk skip an ignored directory without looking inside.
- **Ignoring hides untracked files only.** A file in the base tree is tracked whatever the rules say, so ignoring can never make a change to a tracked file invisible.
- **The `.gw` directory is always ignored.**
- **One glob for components** lives in `graftwood-core` (`glob::component_matches`) and is shared by this and the server's path search, so the two cannot disagree about `*` and `?`.

## Consequences
- A file that is ignored but then committed explicitly would need a way to say so. That arrives with the commit command (5.8) as an explicit add.
