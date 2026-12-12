# WP8 specification: the web app (`apps/web`)

This describes what the Graftwood web interface renders, which server calls it makes, and how it is built, so the missing
files can be written without reference to any earlier implementation. Names, file paths, route paths, environment variable
names, the strings marked **literal**, and the design-token values in the theme table are **required exactly**. Everything
else (component structure, helper names, comments, documentation text, class-name choices that are not stated here,
test text) is the implementer's own.

## What is in scope

You write these files (they are absent from your tree):

| File | Purpose |
| --- | --- |
| `src/lib/server.ts` | The only module that talks to `graftwood-server`. |
| `src/app/page.tsx` | The Overview page (route `/`). |
| `src/app/layout.tsx` | The root layout: page frame, fonts, metadata. |
| `src/components/site-nav.tsx` | The sidebar navigation. |
| `src/app/globals.css` | The stylesheet and the colour theme. |
| `next.config.ts` | Next.js configuration. |
| `.env.example` | Documentation of the one environment variable. |
| `README.md` | The app's readme. |

Everything else in `apps/web` exists and is used as it is: `package.json` (scripts and dependencies), `tsconfig.json`
(with the `@/*` alias for `src/*`), `eslint.config.mjs`, `components.json`, the shadcn/ui components in
`src/components/ui/` (`button`, `card`, `badge`, `separator`) and `src/lib/utils.ts` (exports `cn`), the icons under
`src/app/` and `public/brand/graftwood-icon.png`. Do not edit them. The app is Next.js 16 (App Router, React 19,
Tailwind CSS 4); the installed `node_modules/next/dist/docs/` is the reference for how this version behaves, and it differs
from older versions, so read the relevant guide before writing code.

## Configuration

One environment variable, **`GRAFTWOOD_SERVER_URL`**: the base URL of the `graftwood-server` HTTP API. Default
`http://127.0.0.1:7878` (exported from `src/lib/server.ts` as the constant `DEFAULT_SERVER_URL`). It is read **on the server,
at request time**, never at build time, so one production build can be pointed at different servers by the environment of
`pnpm start`. A value that is unset, empty, or only whitespace means the default. Surrounding whitespace is trimmed and
any trailing `/` characters are removed (`http://h:1///` becomes `http://h:1`). The browser never contacts the Graftwood
server; only the Next.js server process does.

## `src/lib/server.ts`

A server-only module (it must fail the build if imported from client code, using the `server-only` package, which is a
dependency). Exports, with these exact names:

- `DEFAULT_SERVER_URL: string`, as above.
- `interface VersionInfo { server_version: string; protocol_version: [number, number] }`: the shape of the `GET /v1/version`
  response body (snake_case field names are the wire names).
- `type VersionProbe`, a union discriminated by `status`: `{ status: "connected"; url: string; version: VersionInfo }` or
  `{ status: "unreachable"; url: string; reason: string }`. `url` is the base URL used, after the normalisation above.
- `serverUrl(): string`, the normalised base URL, computed from the environment on every call.
- `isVersionInfo(value: unknown): value is VersionInfo`: true only for a non-null object whose `server_version` is a non-empty
  string and whose `protocol_version` is an array of exactly two non-negative integers. Anything else, including arrays
  as the top-level value, a missing field, an empty version string, a one-element or three-element protocol array, a
  negative number, a fractional number, or a numeric string, is false.
- `probeVersion(): Promise<VersionProbe>`: the one server call the app makes today.

### `probeVersion` behavior

1. It first waits for an incoming request context, using Next's `connection()` from `next/server`, so the call (and the URL read)
   is never evaluated at build or prerender time.
2. It sends `GET {url}/v1/version` with the header `accept: application/json`, with response caching disabled
   (`cache: "no-store"`), and a deadline of **2000 ms** for the whole exchange.
3. It never throws. Every failure is returned as `{ status: "unreachable", url, reason }`, where `reason` is a short human
   sentence:
   - the response status is not 2xx: **literal** `server answered HTTP {status}` (for example `server answered HTTP 503`);
   - the body is not JSON, or is JSON that `isVersionInfo` rejects: **literal**
     `server returned an unexpected /v1/version response` (an unparseable body may use this text or the underlying parse
     error text; the contract test only exercises well-formed JSON of the wrong shape);
   - the deadline passes: **literal** `no response within 2000 ms`;
   - the connection fails (refused, DNS failure, reset): the message of the underlying cause when the thrown error carries one
     (for a refused connection this contains `ECONNREFUSED`), else the error's own message, else the error converted to a
     string.
4. On success it returns `{ status: "connected", url, version }` with the decoded body.

No other server route is called. No request body is ever sent, and no credentials are attached.

## The root layout (`src/app/layout.tsx`)

Default export `RootLayout`, wrapping every page. It renders an `<html lang="en">` document whose `<body>` is a column that is
at least the full viewport tall, containing, top to bottom:

1. A header, 3.5 rem high, with horizontal padding, vertically centred content: the Graftwood icon (`/brand/graftwood-icon.png`,
   28 x 28, decorative so empty `alt`, loaded with priority) followed by the word **Graftwood** (literal) in the heading
   font, base size, semibold, tight tracking.
2. A horizontal separator (the shadcn `Separator`).
3. A row (stacked column below the `md` breakpoint) that fills the remaining height: an `<aside>` holding `SiteNav` (fixed width
   14 rem from `md` up, with a right border; below `md` a bottom border instead), and a `<main>` that grows to fill the
   rest, with padding, holding the page.

Fonts: Geist (sans) and Geist Mono, from `next/font/google`, latin subset, exposed as CSS variables `--font-geist-sans` and
`--font-geist-mono`, whose class names are put on `<html>` along with `h-full` and `antialiased`.

Metadata (**literal**): title `Graftwood`; description `Revision control for AI workflows. Web interface for a Graftwood server.`
The prop type of the layout is Next's generated global `LayoutProps<"/">`.

## `SiteNav` (`src/components/site-nav.tsx`)

A client component (`"use client"`), exported by the name `SiteNav`, taking no props. It renders a `<nav>` with
`aria-label="Main"` containing one link per entry of a fixed list. Today the list has one entry: label **Overview** (literal),
href `/`. Each entry is a Next `Link` styled as a button using the shadcn `buttonVariants`: variant `secondary` when the
entry's href equals the current pathname (and then `aria-current="page"` is set), variant `ghost` otherwise; the link is
2.25 rem tall, left-aligned, with horizontal padding of 0.75 rem. Entries are stacked vertically with a small gap. The
current path is read with `usePathname()`.

## The Overview page (`src/app/page.tsx`, route `/`)

Default export `OverviewPage`, a server component, no props. It is a column centred horizontally, full width up to 42 rem
(`max-w-2xl`), with a 1.5 rem gap, holding:

- A title block: an `<h1>` **Overview** (literal; heading font, 2xl, semibold, tight tracking) and under it a muted paragraph
  **Connection status of the Graftwood server.** (literal).
- One status card, rendered inside a React `Suspense` so the page shell streams first and the card follows once the probe
  finishes.

### States of the status card

The card is the shadcn `Card` with a `CardHeader` (title, description, and a `CardAction` badge) and a `CardContent`.

**Pending** (the `Suspense` fallback, shown while `probeVersion()` is outstanding): a card marked `aria-busy="true"` with the title
**Server** and the description **Checking the connection to graftwood-server.** (literal both); no badge, no content.

**Connected** (`status` is `connected`): title **Server**, description **The graftwood-server this interface talks to.**
(literal), a badge with the text **Connected** in the shadcn `default` variant. The content is a description list
(`<dl>`), rows separated by shadcn `Separator`s, each row a muted `<dt>` label and a monospace `<dd>` value that may
break anywhere (long URLs), laid out label-left value-right from the `sm` breakpoint and stacked below it:

1. `Server version`: the version's `server_version`.
2. `Protocol version`: `{major}.{minor}` from the two numbers of `protocol_version` (`[1, 0]` shows `1.0`).
3. `Server URL`: the probe's `url`.

**Unreachable** (`status` is `unreachable`): same title and description; badge text **Unreachable** in the shadcn `destructive`
variant. The content is, in a column with a gap: a block with `role="alert"` holding a medium-weight line **Graftwood could not
reach the server.** (literal) and a muted paragraph telling the reader to start `graftwood-server` or set
`GRAFTWOOD_SERVER_URL` to the address it listens on and then reload the page (the two names appear in monospace
`<code>` elements; the wording around them is yours but must name both `graftwood-server` and `GRAFTWOOD_SERVER_URL`);
then a separator; then a `<dl>` with two rows: `Server URL` (the probe's `url`) and `Reason` (the probe's `reason`), styled as above.

There is no empty state (the page has no list), no retry button, and no client-side refetching: a reload re-probes. The
probe runs on every request.

## Theme and styles (`src/app/globals.css`)

Tailwind CSS 4 entry. In order: import `tailwindcss`, `tw-animate-css`, and `shadcn/tailwind.css`; declare the `dark` custom
variant to follow the operating system (`@media (prefers-color-scheme: dark)`), so there is no class or attribute toggle;
an inline `@theme` block mapping every colour token (`background`, `foreground`, `card`, `card-foreground`, `popover`,
`popover-foreground`, `primary`, `primary-foreground`, `secondary`, `secondary-foreground`, `muted`, `muted-foreground`,
`accent`, `accent-foreground`, `destructive`, `border`, `input`, `ring`, `chart-1` to `chart-5`, `sidebar`,
`sidebar-foreground`, `sidebar-primary`, `sidebar-primary-foreground`, `sidebar-accent`, `sidebar-accent-foreground`,
`sidebar-border`, `sidebar-ring`) to `--color-<name>` from the plain CSS variable `--<name>`; the font families
`--font-sans` and `--font-mono` mapped to `--font-geist-sans` and `--font-geist-mono`, and `--font-heading` mapped to
`--font-geist-sans`; and radius steps `--radius-sm` through `--radius-4xl` as the base `--radius` multiplied by 0.6, 0.8, 1
(the `lg` step), 1.4, 1.8, 2.2, 2.6 respectively (`sm`, `md`, `lg`, `xl`, `2xl`, `3xl`, `4xl`). Base layer: every element gets
`border-border` and a half-opacity `outline-ring`; `body` gets the background and foreground colours; `html` gets the sans font
and `color-scheme: light dark`.

Token values (**literal**, OKLCH), `--radius: 0.625rem` in both modes:

| Token | Light | Dark |
| --- | --- | --- |
| background | `oklch(1 0 0)` | `oklch(0.28 0.008 235)` |
| foreground | `oklch(0.145 0 0)` | `oklch(0.97 0.005 235)` |
| card | `oklch(1 0 0)` | `oklch(0.32 0.009 235)` |
| card-foreground | `oklch(0.145 0 0)` | `oklch(0.97 0.005 235)` |
| popover | `oklch(1 0 0)` | `oklch(0.32 0.009 235)` |
| popover-foreground | `oklch(0.145 0 0)` | `oklch(0.97 0.005 235)` |
| primary | `oklch(0.5 0.12 150)` | `oklch(0.8 0.17 135)` |
| primary-foreground | `oklch(0.985 0 0)` | `oklch(0.25 0.04 200)` |
| secondary | `oklch(0.965 0.012 165)` | `oklch(0.36 0.02 200)` |
| secondary-foreground | `oklch(0.3 0.06 170)` | `oklch(0.97 0.005 235)` |
| muted | `oklch(0.965 0.008 165)` | `oklch(0.34 0.012 220)` |
| muted-foreground | `oklch(0.5 0.02 200)` | `oklch(0.74 0.015 220)` |
| accent | `oklch(0.94 0.04 160)` | `oklch(0.38 0.045 190)` |
| accent-foreground | `oklch(0.3 0.06 170)` | `oklch(0.97 0.005 235)` |
| destructive | `oklch(0.577 0.245 27.325)` | `oklch(0.704 0.191 22.216)` |
| border | `oklch(0.922 0 0)` | `oklch(1 0 0 / 10%)` |
| input | `oklch(0.922 0 0)` | `oklch(1 0 0 / 15%)` |
| ring | `oklch(0.62 0.1 185)` | `oklch(0.65 0.1 185)` |
| chart-1 | `oklch(0.78 0.17 135)` | `oklch(0.8 0.17 135)` |
| chart-2 | `oklch(0.68 0.15 150)` | `oklch(0.7 0.15 150)` |
| chart-3 | `oklch(0.6 0.11 175)` | `oklch(0.62 0.11 175)` |
| chart-4 | `oklch(0.5 0.08 200)` | `oklch(0.52 0.08 200)` |
| chart-5 | `oklch(0.38 0.06 220)` | `oklch(0.42 0.06 220)` |
| sidebar | `oklch(0.975 0.01 165)` | `oklch(0.25 0.008 235)` |
| sidebar-foreground | `oklch(0.145 0 0)` | `oklch(0.97 0.005 235)` |
| sidebar-primary | `oklch(0.5 0.12 150)` | `oklch(0.8 0.17 135)` |
| sidebar-primary-foreground | `oklch(0.985 0 0)` | `oklch(0.25 0.04 200)` |
| sidebar-accent | `oklch(0.94 0.04 160)` | `oklch(0.38 0.045 190)` |
| sidebar-accent-foreground | `oklch(0.3 0.06 170)` | `oklch(0.97 0.005 235)` |
| sidebar-border | `oklch(0.922 0 0)` | `oklch(1 0 0 / 10%)` |
| sidebar-ring | `oklch(0.62 0.1 185)` | `oklch(0.65 0.1 185)` |

The light values are defined on `:root`; the dark values override them inside `@media (prefers-color-scheme: dark)`.
The `--radius` value is unchanged in dark mode.

## `next.config.ts`

Default export of a `NextConfig`. Required settings: the cache-components feature on (`cacheComponents: true`), partial
prefetching on (`partialPrefetching: true`), and a Turbopack rule that runs `*.css` files through the loader
`@tailwindcss/turbopack` with output type `*.css`. Nothing else.

## `.env.example`

Documents `GRAFTWOOD_SERVER_URL` with the value `http://127.0.0.1:7878`, preceded by comment lines saying it is the base
URL of the graftwood-server HTTP API, that it is read on the server at request time, and that the browser never contacts it.
The line `GRAFTWOOD_SERVER_URL=http://127.0.0.1:7878` is **literal**.

## `README.md`

Document, for a reader who has never seen the app: what it is (a Next.js App Router interface for `graftwood-server`; all
server calls happen server-side so the browser talks only to this app); that today it has one page, Overview, which
probes `GET /v1/version` on every request; how to run it (Node.js 20 or newer, pnpm at the version pinned in
`package.json`'s `packageManager`, `pnpm install`, `pnpm dev`, open `http://localhost:3000`, start the server first); the
configuration table for `GRAFTWOOD_SERVER_URL` (default, purpose, copy `.env.example` to `.env.local`, read at request
time); the scripts table (`dev`, `build`, `start`, `lint`, `typecheck`, and the contract test command below); a layout
overview of `src/` (`app/`, `components/site-nav.tsx`, `components/ui/`, `lib/server.ts`, `lib/utils.ts`) stating that every
server call goes through `src/lib/server.ts`; the shadcn/ui note (components configured in `components.json`, added with
`pnpm dlx shadcn@latest add <component>`); and that the theme follows `prefers-color-scheme`. Under 500 lines.

## Build, lint and acceptance checks

Run from `apps/web`. There is no unit-test framework in the project; the contract test uses Node's built-in test runner.

```sh
pnpm install --frozen-lockfile    # must succeed (the lockfile is committed)
pnpm lint                         # eslint with the Next.js rules; must print no problems
pnpm typecheck                    # next typegen && tsc --noEmit; must succeed
pnpm build                        # next build; must succeed and list `/` as a partial prerender route
node --test tests/wp8_contract.test.mjs   # after pnpm build; all 5 tests must pass
```

`pnpm build` may print a Next.js security-advisory warning for the pinned Next version, and a `metadataBase` warning; neither
fails the build. Note that the first `next build` can stop with an upgrade reminder and succeed on a second run.

The contract test `tests/wp8_contract.test.mjs` exists already. It starts a stub HTTP server, runs `next start` against it, and reads the
rendered HTML. It covers: connected (versions, protocol `3.4`, trailing slashes trimmed from the URL, the `/v1/version` path,
the accept header), connection refused, HTTP 503, five malformed bodies, and a server that never answers.

## Behaviors the replacement's own tests should cover

The project has no unit-test framework and none should be added; these bullets are the behaviors a replacement author should
check by hand or with throwaway scripts, in addition to the contract test:

- `serverUrl()` returns the default when the variable is unset, empty or blank; trims whitespace; removes one or many trailing slashes; keeps a path component.
- `isVersionInfo` accepts `{server_version:"0.2.1", protocol_version:[1,0]}` and rejects each malformed shape listed above, plus `null`, a string, and a number.
- The Overview page's three states (pending fallback, connected, unreachable) each render the texts above; the badge variant differs by state.
- `SiteNav` marks `/` as the current page on the Overview route and uses no active marker elsewhere.
- Light and dark values resolve from the tokens (open the page with the OS set to each scheme).
- `pnpm lint`, `pnpm typecheck` and `pnpm build` are clean.
