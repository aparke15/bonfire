# CLAUDE.md

## Waiting for long commands

Don't wait for a background command with `sleep N; cat output` or an `until` loop. You are notified when it finishes, so do other work or end your turn. If the result is all you need next, run the command in the foreground with a long enough `timeout` instead.

## Agent skills

### Issue tracker

Issues are tracked in GitHub Issues for `aparke15/bonfire`, via the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five-role vocabulary: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: one `GLOSSARY.md` and `docs/adr/` at the repo root (created lazily). See `docs/agents/domain.md`.

## Benchmarks

Time work in progress with `cargo test --profile bench-fast` (or `cargo run --profile bench-fast`), not `--release`: after an edit it rebuilds `savecore` in a few seconds, where `--release` takes 40 or more. Build both sides of a comparison with the same profile. Use `--release` for numbers you publish, and for differences of a few percent or code that runs in under a millisecond.
