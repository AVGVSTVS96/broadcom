# broadcom-proxy

A Claude account pool. Agents send Claude API requests to one address; the proxy picks an account, forwards the request body unchanged, and records what happened. A dashboard ([BROADCOM](../../apps/web)) and a usage service ([broadcom-usage](../usage)), both in this repo, can read what it records.

```
agents ──/v1──▶ broadcom-proxy ──▶ api.anthropic.com
                 │ accounts: OAuth logins + API keys
                 │ pool: who serves which session
                 │ sampler: limits, plans, held resets
                 │
                 ├─ writes: receipts, readings, seats (append-only ndjson)
                 └─ serves: small management API + live stream
                         ▲
        BROADCOM (Next.js) and the usage service read it
```

## Responsibilities

1. **Forward** `POST /v1/messages`, `POST /v1/messages/count_tokens`, `GET /v1/models` and `GET /v1/models/{model}`. Answer `HEAD|GET /api/hello` and `/healthz` with 200.
2. **Pick an account** per request, cheapest first: plans ranked by room, the session's own account first until it should move; then free-credit API keys; then paid extra usage last, only where it's turned on.
3. **Keep accounts signed in**: refresh OAuth tokens before they expire, sign new ones in (Claude code-paste, ChatGPT device code).
4. **Measure limits**: read them from every response's headers, and sample each account's usage, extra-usage setting, plan and held resets.
5. **Spend held resets** when every account has used its week.
6. **Record**: one receipt per upstream attempt, one reading when a limit moves, one seat when a session lands on or leaves an account.
7. **Serve** accounts, pool, sign-in and policy over HTTP, with a live stream.

## Forwarding

The proxy preserves the request body, including the system prompt, tools and session metadata. It removes the client's credentials before forwarding.

- With a Claude login, it sets `Authorization` to the account's bearer token.
- With an API key, it sets `x-api-key` and removes OAuth-only betas (`oauth-*`, `claude-code-*`).
- Responses stream back with the upstream request ID and rate limit headers. The proxy drops hop-by-hop headers and `set-cookie`.

## Routing

[pool.rs](src/pool.rs) ranks accounts and decides when to move a session. [app.rs](src/app.rs) builds the list of credentials to try.

- **Rank plans** (`pool::rank`): usable (5-hour < session cutoff, week < weekly cutoff, signed in) first; among usable, holders of a reset first, then comfortable room per agent, then known, then urgency to use the week before it resets, then room. Unusable: open ones by five-hour use, then soonest free. Agent SDK and `claude -p` sessions weigh `agentSdkFactor` (1.7) on the five-hour room.
- **Session affinity**: key is `X-Claude-Code-Session-Id`, else `metadata.user_id.session_id` (UUIDs only). The seat is the binding: a session stays on its account while seen in the last 24 h, until `pool::move_away` says it's over a cutoff (any usable account takes it) or near one with a calm account free. A seated account that's cooling or turned off sends the session to the next ranked one.
- **Spend order: plans, then free credit, then paid extra usage** (`App::route`). Free credit and paid extra usage are different things: free credit costs nothing (the monthly API credit a Max or Ultra plan includes, or a promotion), while extra usage bills money. So:
  1. Plans under 100% of both windows, in rank order.
  2. Free-credit keys (`free: true`), with no switch to check.
  3. Paid extra usage: plans past a limit (Anthropic serves those only as extra usage, where the account has it on, else answers 429), then paid keys, each only while the plan account it names (`account`) has extra usage turned on, as that account's usage endpoint reports it. That switch is the owner's yes to paying; when it's off or unknown, a paid key isn't used.

  Keys go in config order within their tier; one that answers "credit balance is too low" cools for a minute and the next is tried.
- **Failover, before the first byte only**, one pass over the credentials in order (no retry rounds: Claude Code retries on its own):

| upstream | what happens |
|---|---|
| 2xx | streamed back, seat recorded |
| 400 "credit balance is too low" | key cools 1 min, next credential |
| 400 "identity verification" | account cools 30 min, next credential |
| 401 on a plan | renew the token and retry once (owner refreshes; a non-owner rereads the file), else cool 30 min, next |
| 401–403 otherwise | cools 30 min, next credential |
| 429 on a plan with a rejected unified window | account cools until that window resets (and at least `retry-after`, 10 s floor), next |
| 429 on a plan without one | the request's own, back to the client |
| 429 on a key | key cools for `retry-after` (10 s floor), next |
| 408, 5xx, 529 | next credential, no cooldown: the trouble isn't the account's |
| anything else | the request's own, back to the client |

When every credential fails, the client gets the last answer; when every one is sitting out, a 429 `rate_limit_error` with `retry-after` set to when the first comes back.

## Data

Append-only ndjson and small JSON snapshots in the state directory, in the [Go fork](https://github.com/AVGVSTVS96/CLIProxyAPI)'s names and shapes, so a rollback to it, its dashboard and the usage service read them unchanged and nothing needs importing:

| File | One line per | Read by |
|---|---|---|
| `receipts.ndjson` (new) | upstream attempt: CLIProxyAPI's usage-event fields (`id`, `responseId`, `upstreamRequestId`, `accountId`, `failed`, `timestamp`, `model`, `project`, `sessionId`, `entrypoint`, token counts, `serviceTier`, `cacheWrite1hTokens`) plus `status`, `credential` and Anthropic's own `usage` object verbatim (advisor iterations included) | usage service, credits |
| `usage-history.ndjson` | limit move ≥0.5 pt, or 15 min while readings arrive | Limits page, `/deck/accounts` |
| `attribution.ndjson` | session landing on or moving between accounts, with cause | Sessions page, `/deck/accounts` |
| `resets-spent.ndjson` | held reset spent or refused | Accounts page |

Snapshots, written with tmp + rename: `plans/<id>.json`, `resets/<id>.json`, `reset-claims.json` (a sent claim keeps its request id across restarts), and the account list `accounts.json`. Credentials stay where they are, one JSON file per OAuth login in CLIProxyAPI's format, rewritten whole (unknown fields kept) with tmp + rename. API-key credential ids are CLIProxyAPI's (`claude:apikey:<hash>`), so receipts and `credits.json` keep joining.

In memory the proxy keeps only live state: accounts, cooldowns, seats, latest readings. Nothing grows with history.

## API

JSON over HTTP under `/v8/management`, bearer management key. Shapes match BROADCOM's `lib/proxy/schema.ts` (the contract; a test checks the live keys against it).

- `GET  /deck/events`: SSE. `snapshot` of live state on connect, `patch` with changed keys (`a:<account>`, `pool`; null = removed), a heartbeat every 20 s. `s:` and `app:` keys belong to the usage service.
- `GET  /deck/accounts`: last week of limit readings and last day of session moves (`label` null: session names live in the usage service).
- `GET /deck/files/{name}` serves receipts, readings, session moves and credit grants. The usage service uses `Range` to resume reads.
- `POST /deck/accounts/policy`: preview, or save when `revision` (the config file's hash) still matches.
- `GET  /credentials` → `{files: [{auth_index, name, provider, disabled, status, email?, requires_sign_in?, unavailable?, status_message?}]}`, OAuth logins only (`name` is the file name). `PATCH /credentials/status {name, disabled}`, `DELETE /credentials {names}`, `POST /credentials/refresh {name}`, each answering `{}`.
- `GET /oauth/auth-url?provider=claude|codex[&name=<file>]` → `{state, url, flow, user_code?}`; `GET /oauth/status?state=` → `{status: "wait"|"ok"|"error", error?}`; `POST /oauth/callback {provider, code, state}` (or `{provider, redirect_url}`) for Claude; `DELETE /oauth/session?state=`. Both flows work from any device: Claude's hosted page shows a code to paste, ChatGPT's device page takes a code. Claude logins enter the routing pool. Both providers support token refresh.
- `POST /pool/resets/{account}/spend`.

T3 Code reads Claude limits with the same management key under `/v0/management`. `GET /auth-files` lists Claude accounts. `POST /api-call` accepts only a GET for Anthropic's OAuth usage endpoint and ignores caller-supplied headers.

Anything that writes credentials, refreshes or spends is refused (409) unless the proxy is the account owner.

## Config

One optional camelCase JSON file (`config.example.json`), every field defaulted (README has the table): listen address, `accountOwner`, client and management key files, credentials and state directories, the account list path, API keys (name, key file, `free` or the account whose extra usage gates a paid key), pool policy, `agentSdkFactor`, reset command. Secrets live in their own files, never inline.

`accountOwner` makes this the one process that refreshes tokens, writes credential files and spends resets. Refresh tokens rotate when used, so a second refresher logs accounts out; a shadow runs with it off and rereads credential files the owner keeps current. Every write to a login (refresh, sign-in, turning it off) goes through one path under the state lock that lays only the changed fields onto the login as it stands, so a refresh can't undo a change made meanwhile or write back a removed login. A rescan takes a file only when it's newer than the copy held.

The credentials directory is rescanned every minute and whenever a token is refused. A policy saved through the API takes effect at once; other config edits take a restart, which the socket makes seamless.

## Running

- systemd socket activation (the socket unit holds the port across restarts), graceful drain on SIGTERM: live dashboard streams end, requests in flight get up to 10 minutes to finish, new connections queue on the socket. Without a passed socket it binds `listen`.
- One binary using Tokio, Axum and reqwest.
- Logs: one line per upstream attempt to the journal (credential, model, entrypoint, the 5h/7d utilization Anthropic reported, Anthropic's error message on failure); no request dumps.

## Moving off the Go fork

1. **Shadow**: a spare loopback port, `accountOwner: false`, the fork's credential files read-only, so real Claude Code requests can be compared on every account and key.
2. **Switch**: stop the Go fork, start this on the same socket with `accountOwner: true`, the same credential files and state directory. To roll back, stop the Rust proxy before restarting the Go fork on the same files.
