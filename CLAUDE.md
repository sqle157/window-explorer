# Explorer

A fast Windows file manager (Tauri 2: Rust core, React/TypeScript UI). Language for code comments and docs: English.

<!-- repo-bootstrap:start -->
Read first: .claude/docs/architecture.md, stack.md, conventions.md.
Context precedence: CodeGraph index > .claude/docs > this file.
Commits must follow .claude/docs/conventions.md (one line, type(scope): subject).
<!-- repo-bootstrap:end -->

<!-- repo-bootstrap:live-system:start -->
## Live-system access policy

The inspect skills reach real systems: db-inspect, k8s-inspect, helm-inspect, profile-inspect, load-drive, api-call, kafka-inspect, metrics-inspect. Invoke each one by its full
skill path, never by a bare relative `scripts/cli.py`, so the gate hook can
classify the call.

**Read is not gated. Run it without asking.** That covers `test`, `caps`,
`profiles`, `check`, `introspect`, `index-health`, `slow`, `locks`, `explain`,
`triage`, `bundle`, `events`, `releases`, `values`, `history`, `owner`, `drift`,
`targets`, `metrics`, `snapshot`, `report`, `compare`, `spec`, `list`, `show`,
`groups`, `lag`, `topics`, `topic`, `dlt`, `peek`, `analyze`, `query`, `range`,
`alerts`, `rules`, `labels`, `logs`, `search`, `get`, and `run` / `call` /
`sandbox` with no gate flag. Do not ask permission for
these and do not narrate a confirmation you were not asked for. A `run` without
`--commit` rolls back; a RED statement is refused by the skill itself before it
reaches the server.

Keep an inspect call alone in its command. The hook allows it only when nothing
else rides along, apart from a documented credential loader before it and a
read-only filter (`head`, `grep`, `Select-Object`) after it. Chained to anything
else, it falls back to the normal permission prompt.

**Write and destroy are gated. Ask first, every time.** Never pass any of these
flags until the user says yes in chat, in that same turn:

| Flag | Skill | What it releases |
|---|---|---|
| `--commit` | db-inspect | keeps a write instead of rolling it back |
| `--confirm-destructive` | db-inspect, k8s-inspect, helm-inspect, api-call, kafka-inspect | runs a RED statement, verb, method, offset reset or topic delete |
| `--confirm-dump` | profile-inspect | pulls a heap or thread dump off the target |
| `--confirm-write-load` | load-drive | drives write traffic at the target |
| `--force` | all | overwrites an existing profile file |

`metrics-inspect` has no gate flag: it is read-only in code, with every
admin, write and delete endpoint refused, so nothing it runs needs a yes.

Before asking, state four things: the exact command, the profile, the blast
radius, and what you expect to change. One yes covers one invocation. Do not
carry it to the next call, the next statement, or the next profile.

**Prefer the cheaper question.** Use `sandbox` over `run --commit` and plain
`explain` over `explain --analyze` whenever either answers what was asked.

Profile flags (`readonly`, `allow_write`, `allow_destructive`) are a convenience
guard, not the boundary. The database grant or the RBAC role is the boundary.
<!-- repo-bootstrap:live-system:end -->
