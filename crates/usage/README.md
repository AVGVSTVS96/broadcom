# broadcom-usage

BROADCOM tracks usage across Claude Code, Codex, Pi, Grok and Muse. The usage service reads local session logs, batches from other machines, GitHub Actions artifacts and [proxy](../proxy) receipts. It serves the dashboard's Usage and Live pages.

```
transcripts ─┐
Batches ─────┤                     ┌─ GET /deck/usage, /deck/sessions, /deck/credits
GH artifacts ┼─▶ SQLite (usage.db) ┤
receipts ────┘   records → events  └─ GET /deck/events (SSE: s:<session>)
```

`records` stores each machine's usage records in local SQLite. `events` resolves duplicates across machines and uses the proxy receipt when it matches a session record. Views read the resulting events by time range.

The service follows the pool's management stream at `pool` and fetches changes to receipts, limit readings, session moves and credit grants from `deck/files/<name>`. It resumes at the last byte read after a disconnect.

[API schemas and examples](api/README.md)

## Run

From the repo root; [systemd/](../../systemd/broadcom-usage.service) has a user service for it.

```
cargo install --path crates/usage
broadcom-usage serve --config ~/.config/broadcom-usage/config.json
```

For a pool installed with BROADCOM, set `keyFile` to `~/.config/broadcom-proxy/management-key`. See [config.rs](src/config.rs) for all settings. Clients send the management key as
`Authorization: Bearer <key>` or `X-Management-Key: <key>`.

## Threads

Sessions that run in a conversation, like a chat topic, rank under it once `threadsFile`
lists it. Whatever runs the conversations writes the file and rewrites it as they change:

```json
[{ "session": "4f9c2e1a", "app": "Telegram", "thread": "-1001:12", "name": "Pipeline", "href": "https://t.me/c/1/12" }]
```

`session` is a session id or its first 8 characters; a thread with none still names a
session whose title matches it and no other thread.
