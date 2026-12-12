# Graftwood web

A Next.js (App Router) interface for `graftwood-server`. Every call to the
server is made on the Next.js server side, so the browser only ever talks to
this app.

Today there is one page, **Overview**, which probes `GET /v1/version` on every
request and shows whether the server is connected, its version, and the
protocol version.

## Running it

Requirements: Node.js 20 or newer, and pnpm at the version pinned in the
`packageManager` field of `package.json`.

```sh
pnpm install
pnpm dev
```

Start `graftwood-server` first, then open <http://localhost:3000>.

## Configuration

| Variable | Default | Purpose |
| --- | --- | --- |
| `GRAFTWOOD_SERVER_URL` | `http://127.0.0.1:7878` | Base URL of the `graftwood-server` HTTP API. |

Copy `.env.example` to `.env.local` to set it. The value is read on the server
at request time, not at build time, so one production build can be pointed at
different servers through the environment of `pnpm start`. Blank means the
default; surrounding whitespace and trailing slashes are removed.

## Scripts

| Command | What it does |
| --- | --- |
| `pnpm dev` | Development server with hot reload. |
| `pnpm build` | Production build. |
| `pnpm start` | Serves the production build. |
| `pnpm lint` | ESLint with the Next.js rules. |
| `pnpm typecheck` | `next typegen` followed by `tsc --noEmit`. |
| `node --test tests/wp8_contract.test.mjs` | Contract test of the Overview page; run it after `pnpm build`. |

## Layout of `src/`

- `app/`: routes, the root layout, and `globals.css` with the theme.
- `components/site-nav.tsx`: the sidebar navigation.
- `components/ui/`: shadcn/ui components.
- `lib/server.ts`: the only module that talks to `graftwood-server`; every
  server call goes through it.
- `lib/utils.ts`: the `cn` class-name helper.

## shadcn/ui

Components are configured in `components.json` and added with
`pnpm dlx shadcn@latest add <component>`.

## Theme

The colour theme follows the operating system through `prefers-color-scheme`;
there is no manual toggle.
