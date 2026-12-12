# Record: WP8, the web app

- **Plan:** [`../../plans/graftwood-apache-relicensing.md`](../../plans/graftwood-apache-relicensing.md)
- **Specification:** [`../specs/WP8-web-app.md`](../specs/WP8-web-app.md); the manifest is [`../work-items/WP8.manifest`](../work-items/WP8.manifest)
- **Date:** 2026-12-12
- **Replaced (whole files):** in `apps/web`: `src/lib/server.ts`, `src/app/page.tsx`, `src/app/layout.tsx`, `src/components/site-nav.tsx`,
  `src/app/globals.css`, `next.config.ts`, `.env.example`, `README.md` (350 expressive lines).
- **Not replaced, third-party or generated:** the shadcn/ui components (`card`, `button`, `badge`, `separator`, `lib/utils.ts`,
  `components.json`), the scaffolding written by `create-next-app` and `next dev` (`.gitignore`, `tsconfig.json`, `eslint.config.mjs`,
  `AGENTS.md`), `pnpm-workspace.yaml`, and `package.json` (scaffolding and dependency data). They are listed with their licenses in
  [`../third-party.md`](../third-party.md) and are not the contributor's expression.

## Who did what

- **Specifier:** a separate agent that read the originals and wrote the specification and a black-box test that starts a stub server, runs
  `next start` against it, and reads the rendered HTML (`apps/web/tests/wp8_contract.test.mjs`, five cases). Lint, type-check, build and
  the test were run against the original and passed.
- **Implementer:** a freshly started subagent in a copy of the tree with no history, without the eight files, with the specification, the
  test, and the brief ([`WP8-implementer-brief.md`](WP8-implementer-brief.md)). It reported **no reads outside the tree**
  (its own report). It installed from the offline package store.
- **Reviewer:** the maintainer's agent, below.

## Similarity

`.github/scripts/similarity.py` against the originals (limits 20% and a run of 40 tokens):

| File | Shared 8-token shingles | Longest common run | Reviewer's classification |
| --- | --- | --- | --- |
| `src/lib/server.ts` | 32.9% | 44 | the typed version payload and probe result and the signatures the specification fixes; the error handling and parsing were written independently |
| `src/app/page.tsx` | 56.8% | 104 | JSX composed of the named shadcn/ui components; structure and helper components differ |
| `src/app/layout.tsx` | 89.6% | 124 | the Next.js root-layout contract (fonts, metadata, the layout signature) and the shell of named components |
| `src/components/site-nav.tsx` | 55.0% | 53 | the Next.js navigation hooks and the button variants the specification names |
| `src/app/globals.css` | 96.9% | 562 | the shadcn/ui theme variables and the Tailwind configuration: literal values of the brand palette and the template's variable names |
| `next.config.ts` | 88.5% | 52 | two framework configuration keys the specification requires |
| `.env.example` | 14.6% | 0 | scaffolding and literals fixed by the specification |
| `README.md` | 15.1% | 0 | scaffolding and literals fixed by the specification |


**Reviewer's reading.** The user interface is small and is built from named library components with fixed props, so markup lines match
where the component API fixes them (the card, badge and separator composition; the Next.js layout, font, metadata, and navigation
contracts). `globals.css` is the shadcn/ui theme: its variable names and neutral palette values are the template's, and the
brand-specific values were given as literals in the specification, so it is the most similar file; no prose or logic is shared. The
server client's parsing and error handling, and the README's text, differ.

The remaining identical lines (131 distinct texts) are in [`../exceptions/WP8.tsv`](../exceptions/WP8.tsv) with the reason for each.

## Limits of this record

As for WP3 and WP4a: the specifier and reviewer had read the originals; the implementer's independence rests on its separation and
the text checks; a UI built from the same library and palette converges; and whether the remaining text is protected expression is a legal
question. Also: the third-party classification is the specifier's judgment from the installed package licenses and should be checked.

## Result

`authorship.sh` reports no expressive line of the second contributor in the eight replaced files. The remaining lines under `apps/web`
are the third-party files above. The build, lint, type-check and the contract test pass.
