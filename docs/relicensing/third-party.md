# Third-party and generated files

Files in the repository that the second contributor committed but did not originate: copied from a library under a
permissive license, or written by a scaffolding tool. They are not replaced by the relicensing work; they keep their
upstream license and notice. Each section names the work package that classified them.

## WP8: `apps/web`

| File | Origin | License |
| --- | --- | --- |
| `apps/web/src/components/ui/card.tsx` | shadcn/ui `card` component (style `base-nova`), added with the shadcn CLI | MIT |
| `apps/web/src/components/ui/button.tsx` | shadcn/ui `button` component | MIT |
| `apps/web/src/components/ui/badge.tsx` | shadcn/ui `badge` component | MIT |
| `apps/web/src/components/ui/separator.tsx` | shadcn/ui `separator` component | MIT |
| `apps/web/src/lib/utils.ts` | shadcn/ui `init` output (re-exports `cn`) | MIT |
| `apps/web/components.json` | shadcn/ui `init` output (the CLI's configuration) | MIT |
| `apps/web/.gitignore` | `create-next-app` template | MIT (Next.js) |
| `apps/web/tsconfig.json` | `create-next-app` template (Next.js adds the generated entries itself) | MIT (Next.js) |
| `apps/web/eslint.config.mjs` | `create-next-app` template | MIT (Next.js) |
| `apps/web/AGENTS.md` | written verbatim by `next dev` (its own comment says so) | MIT (Next.js) |
| `apps/web/pnpm-workspace.yaml` | written by `pnpm` (the `allowBuilds` block) | MIT (pnpm) |
| `apps/web/package.json` | `create-next-app` and `shadcn init` output; the project-specific parts are the name, the `typecheck` script and the list of dependencies, which are functional facts, not expression | MIT (Next.js, shadcn/ui) |

Installed package licenses, read from `node_modules/*/package.json` at the locked versions: `next` MIT, `shadcn` MIT,
`@base-ui/react` MIT, `class-variance-authority` Apache-2.0, `lucide-react` ISC, `cn` MIT, `server-only` MIT,
`tailwindcss` MIT, `tw-animate-css` MIT.

Judgment calls: `package.json` is mostly scaffolding plus functional manifest data and is kept as third-party; if a reviewer
disagrees it can be moved to the manifest as a `whole` file and specified from the dependency list. `next.config.ts` and
`globals.css` carry project-specific choices (feature flags, a Tailwind loader rule, the colour palette), so they are
**not** listed here and are replaced from the specification.
