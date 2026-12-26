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
