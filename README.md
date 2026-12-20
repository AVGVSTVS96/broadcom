# BROADCOM

A self-hosted Claude account pool and live dashboard for coding agents.

The pool keeps each session on its account while there's room. It weighs five-hour limits, weekly resets and active sessions when placing new work. Plans come first, then free credit, then paid extra usage where you've enabled it.

The dashboard shows which agents are working, forecasts when plans will run out and tracks token usage across Claude Code, Codex, Pi, Grok and Muse.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/overview-dark.png">
  <img alt="Overview showing the next account, remaining capacity and a year of token usage" src="docs/screenshots/overview-light.png">
</picture>

<table>
  <tr>
    <td width="50%"><picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/limits-dark.png">
        <img alt="Weekly limits, past resets and projected usage" src="docs/screenshots/limits-light.png">
      </picture></td>
    <td width="50%"><picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/live-dark.png">
        <img alt="Working, idle and waiting sessions by account" src="docs/screenshots/live-light.png">
      </picture></td>
  </tr>
  <tr>
    <td align="center">Limits</td>
    <td align="center">Live</td>
  </tr>
  <tr>
    <td width="50%"><picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/usage-dark.png">
        <img alt="Token usage by agent over 30 days" src="docs/screenshots/usage-light.png">
      </picture></td>
    <td width="50%"><picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/accounts-dark.png">
        <img alt="Sign-ins, plan limits and free credit balances" src="docs/screenshots/accounts-light.png">
      </picture></td>
  </tr>
  <tr>
    <td align="center">Usage</td>
    <td align="center">Accounts</td>
  </tr>
</table>

## Run a pool

Install on the Mac or Linux machine that holds your Claude logins.

```sh
curl -fsSL https://github.com/AVGVSTVS96/broadcom/releases/latest/download/install.sh | sh
```

Sign in to Claude when prompted. The installer starts the pool, the usage service and the [dashboard](http://127.0.0.1:4840). Add more accounts under **Accounts**. Run `broadcom` to start all three again.

In another terminal, connect Claude Code to the pool.

```sh
BROADCOM_KEY=$(head -1 ~/.config/broadcom-proxy/client-keys) broadcom connect http://127.0.0.1:8317
```

Run one pool per set of logins. Two pools refreshing the same credentials sign each other out.

[Pool configuration](crates/proxy#config) · [Coming from CLIProxyAPI](crates/proxy#coming-from-cliproxyapi) · [Install the proxy alone](crates/proxy#start)

## Connect another machine

Forward a private HTTPS address to `127.0.0.1:8317` on the pool host. On the other machine, substitute that address for `https://pool.example.com`.

```sh
curl -fsSL https://github.com/AVGVSTVS96/broadcom/releases/latest/download/install.sh | sh -s -- connect https://pool.example.com
```

If BROADCOM is already installed, run `broadcom connect <url>`. Enter a client key from the pool host or set `BROADCOM_KEY`. The command checks the key, sets `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` in `~/.claude/settings.json` and asks Claude Code for a reply. `broadcom connect` also works with [CLIProxyAPI](https://github.com/router-for-me/CLIProxyAPI).

## Develop

| Component                     | What it does                                                                          |
| ----------------------------- | ------------------------------------------------------------------------------------- |
| [Proxy](crates/proxy)         | Routes Claude requests, manages Claude and ChatGPT sign-ins and records each attempt. |
| [Usage service](crates/usage) | Matches local session logs to proxy receipts so each request counts once.             |
| [Dashboard](apps/web)         | Shows live sessions, limit forecasts and usage by agent, project, model and account.  |

With the pool and usage service running, start the dashboard from source.

```sh
bun install
BROADCOM_KEY_FILE="$HOME/.config/broadcom-proxy/management-key" bun --filter @broadcom/web dev
```

`BROADCOM_PROXY` defaults to `http://127.0.0.1:8317` and `BROADCOM_USAGE` to `http://127.0.0.1:8320`. Both use the same management key, which stays on the server.

Run `bun run check` to check the dashboard and both Rust crates.

### Add pages

A folder at `apps/web/app/(extension)` adds pages to the dashboard. It's a Next.js [route group](https://nextjs.org/docs/app/api-reference/file-conventions/route-groups): its folders are routes, `pages.ts` puts them in the nav, and `package.json` brings their dependencies.

```
apps/web/app/(extension)/
├── pages.ts          the nav entries
├── package.json      { "name": "notes", "dependencies": { … } }
├── notes/page.tsx    /notes
└── lib/notes.ts      imported as @extension/lib/notes
```

```ts
import type { Page } from "@/components/shell/nav";

export const pages: readonly Page[] = [{ href: "/notes", name: "Notes" }];
```

Its code imports the dashboard's like any page does (`@/components/viz/section`). The folder is git-ignored; `scripts/deploy.sh` copies in the one `BROADCOM_EXTENSION` names, from the environment or `~/.config/broadcom/env`, before it builds.
