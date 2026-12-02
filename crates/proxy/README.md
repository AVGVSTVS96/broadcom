# broadcom-proxy

One address for all your Claude subscriptions. Point Claude Code at it and each request goes out on the plan with the most room left, so several Pro or Max accounts work like one bigger one.

It's a small Rust port of the Claude account pool in [AVGVSTVS96/CLIProxyAPI](https://github.com/AVGVSTVS96/CLIProxyAPI), a fork of [CLIProxyAPI](https://github.com/router-for-me/CLIProxyAPI), and reads CLIProxyAPI's login files, so the two can share them. It forwards what Claude Code sends and swaps only the credential: no client disguise, no prompt rewriting, no TLS games.

```
claude ─┐                        ┌─▶ Max account A
claude ─┼─▶ broadcom-proxy ──────┼─▶ Max account B
claude ─┘   127.0.0.1:8317       └─▶ Pro account C   (then API keys)
```

## Start

[BROADCOM's install](https://github.com/AVGVSTVS96/broadcom#install) sets up this pool with its dashboard, no Rust needed. For the pool alone:

```sh
cargo install broadcom-proxy
broadcom-proxy login     # once per Claude account: open the link, paste the code
broadcom-proxy           # serves on 127.0.0.1:8317
```

The first run writes a client key to `~/.config/broadcom-proxy/client-keys`. Point Claude Code at the pool with it, here or on any machine that reaches `listen`:

```sh
BROADCOM_KEY=$(head -1 ~/.config/broadcom-proxy/client-keys) broadcom-proxy connect http://127.0.0.1:8317
```

That checks the pool takes the key, sets `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` in `~/.claude/settings.json`, and has Claude Code answer once through the pool. Without `BROADCOM_KEY` it asks for the key.

## How it picks an account

1. **Plans first.** Accounts under their cutoffs (90% of the five-hour limit, 98% of the week) come first: one holding a reset, then one with comfortable room per running agent, then the one whose week would otherwise reset unused, then the most room. Agent SDK and `claude -p` sessions count 1.7× against the five-hour limit, since they drain it faster.
2. **Sessions stay put.** A Claude Code session keeps its account, so its prompt cache stays warm, until that account passes a cutoff, or nears one while a calm account is free.
3. **Failover before the first byte.** When an account hits its limit or is signed out, the request goes to the next one in the same call, and that account sits out until it can serve again. An overloaded one just passes the request on.
4. **Then free credit, then paid extra usage.** Once no plan has room, the pool spends what costs nothing before what costs money:
   - **Free credit**: API keys marked `free`, drawing on credit you don't pay for, like the monthly API credit a Max or Ultra plan includes, claimed into an API organization with no card on file. Anthropic counts that credit for the API, the Agent SDK and `claude -p`, not interactive Claude Code, and a key with no balance answers "credit balance is too low", so the pool moves on.
   - **Paid extra usage**, last: a plan past its limits, which Anthropic serves only as extra usage on an account that has it turned on in Claude's settings, then paid API keys, each only while the plan account it names has extra usage on. That switch is the owner's yes to paying; while it's off, nothing paid is spent.
5. **Held resets.** When every account has used its week, the pool spends a held weekly reset, if one has any.

### Cap one account

An account can have cutoffs of its own, in place of the pool's: `sessionCutoff` (percent of its five-hour limit) and `weeklyCutoff` (percent of its week), each above 0 and at most 100. Past either one, the pool sends that account no new request: not a new session, not its own sessions, not a failover, and not as a last resort, so with nothing else left the client gets a 429. Set them on the dashboard (an account's menu, then Set cap…), through the management API, or in the login file (read again within a minute):

```sh
curl -X PATCH -H "Authorization: Bearer $(cat ~/.config/broadcom-proxy/management-key)" \
  -H 'content-type: application/json' -d '{"name":"claude-<id>-<email>.json","sessionCutoff":50,"weeklyCutoff":70}' \
  http://127.0.0.1:8317/v8/management/credentials/steering
```

`null` takes a cutoff back to the pool's; a field left out stays as it is. The file is saved before the pool uses the value.

What it does and doesn't promise:

- It acts on usage as last read, from Anthropic's headers and the usage endpoint. Requests already running, and the same account used outside the pool, can still take it past the cutoff. A cap is "no new work once it's seen", not a ceiling Anthropic enforces.
- A capped account with no reading yet, or a cutoff that isn't a number in range, takes no work until that's fixed; the reason shows on the account.
- The five-hour cutoff acts only while Anthropic reports a five-hour window for the account; with none reported, only `weeklyCutoff` can hold it back.
- The five-hour cutoff also shapes ranking, and a session moves off early when its account is within 10 points of its own cutoff (wider for Agent SDK sessions), as it does near the pool's.
- The weekly cutoff only stops new work. Held weekly resets still plan against the pool's weekly cutoff.
- Paid API keys follow their plan account's extra-usage switch, not its cutoffs.

## Config

Optional. Without a file at `~/.config/broadcom-proxy/config.json` (or the path given as the argument), every default applies. A config with every field is in [config.example.json](config.example.json).

| Field | Default | What it is |
|---|---|---|
| `listen` | `127.0.0.1:8317` | Address to serve on, unless systemd passes a socket |
| `accountOwner` | `true` | Refreshes tokens, writes logins, spends resets. Only one process per login directory may: refresh tokens rotate |
| `clientKeysFile` | `~/.config/broadcom-proxy/client-keys` | Keys clients send, one per line; written on first run |
| `managementKeyFile` | `~/.config/broadcom-proxy/management-key` | Bearer key for the management API; written on first run |
| `credentialsDir` | `~/.config/broadcom-proxy/auths` | One JSON file per login, in CLIProxyAPI's format |
| `stateDir` | `~/.local/state/broadcom-proxy` | Receipts, limit history, session moves |
| `apiKeys` | none | `[{"name", "keyFile", "free", "account"}]`; `free: true` for a key on free credit, spent right after the plans; any other key is paid, spent last and only while `account`, the email of a plan login, has extra usage on |
| `policy` | `{"sessionCutoff": 90, "weeklyCutoff": 98, "agentsPerAccount": 100}` | Cutoffs, also settable over the API |
| `agentSdkFactor` | `1.7` | How much faster Agent SDK sessions drain the five-hour limit |
| `resetCommand` | none | Run as `sh -c '<command> "$1"'` with a line about each reset spent or refused |
| `accountsFile` | none | Where to write the account list, for tools that name accounts by id |

## Keep it running

The repo's [systemd/](https://github.com/AVGVSTVS96/broadcom/tree/main/systemd) has a user socket that holds the port across restarts, so clients queue instead of failing, and a service that gives requests in flight 10 minutes to finish on stop:

```sh
git clone https://github.com/AVGVSTVS96/broadcom && cd broadcom
cp systemd/broadcom-proxy.* ~/.config/systemd/user/
systemctl --user enable --now broadcom-proxy.socket
```

## Coming from CLIProxyAPI

Set `credentialsDir` to CLIProxyAPI's auth directory (`~/.cli-proxy-api` unless you changed it). Stop CLIProxyAPI before starting this one with `accountOwner: true`, or run this one with `accountOwner: false` beside it to compare. Going back is starting CLIProxyAPI on the same files.

## What it writes and serves

- `receipts.ndjson`: one line per upstream attempt, with Anthropic's usage object as sent. Also limit history, session moves and resets spent, all append-only in the state directory.
- `/v8/management/...` with the management key: accounts, pool standing as a live SSE stream, policy, sign-ins from any device, reset spending, and the state files above at `deck/files/<name>`, from a byte offset with `Range`, each named in a `stale` event on the stream when it grows, so a usage service on another machine reads on from where it stopped. [BROADCOM](https://github.com/AVGVSTVS96/broadcom/tree/main/apps/web), in the same repo, is a dashboard built on it.

How it works inside, and why: [DESIGN.md](DESIGN.md).

Pooling several subscriptions is between you and Anthropic's terms for your plans.

MIT licensed.
