# Conventions

## Commit messages <!-- trust: verified -->
Shape: `type(scope): subject`. One line. No body. Subject all English.
Like this: `feat(listing): sort folders first`

| Type | Use for |
|---|---|
| feat | Adding a feature |
| fix | Fixing a bug in the system |
| refactor | Changing code without fixing a bug or adding a feature (a refactor may incidentally fix bugs) |
| docs | Adding or changing documentation |
| chore | Minor changes unrelated to code |
| style | Changes that do not alter the meaning of the code, e.g. css/ui changes |
| perf | Performance improvements |
| vendor | Version updates for dependencies and packages |
| test | Adding test cases, unit tests |
| revert | Reverting previous changes |

Hook rule (if installed): type from table, lower-case scope in parens, subject not empty, one line. Merge, fixup!, squash! pass.

The hook reads the first column of this table at commit time, so adding or removing a row here changes what it accepts. Keep every type lower-case and keep the table under this heading.

## Code style <!-- trust: verified -->
- TypeScript: defer to `typescript-patterns`.
- Rust: `cargo fmt` defaults; unit tests inline in a `#[cfg(test)] mod tests` beside the code, named for the behavior.
- The elevated indexer stays query-only (see `architecture.md` Decisions). A change that lets it act on files is a design change, not a code change.
- Code comments and docs in English.

## Other <!-- trust: verified -->
- Solo repo, remote `origin` on GitHub. Work on a branch per milestone; `main` only moves by a merge the owner approves.
