# NNN - Title

| Field      | Value                                          |
|------------|------------------------------------------------|
| Status     | Draft                                          |
| Depends on | 000-foundation                                 |
| Criteria   | `XXX-` (prefix for this spec's acceptance IDs) |
| Updated    | YYYY-MM-DD                                     |

<!--
How to use this template
- Copy to specs/NNN-short-name.md, using the next free number.
- Status moves Draft -> Accepted (reviewed, ready to build) -> Implemented
  (every criterion is met). Superseded specs link their replacement.
- Accepted specs change only through a PR that says what changed and why.
- Updated is the date of the last change to the spec, status changes included.
- Once a spec is Implemented, its criterion IDs are never reused or
  renumbered: removed criteria stay listed and are struck through, with why.
- When a new criterion replaces an old one, both say so: the old one ends with
  "Removed: YYY-001 replaces it.", and the new one with "Replaces XXX-001.".
  So does the doc comment of its test: `/// YYY-001, which replaces XXX-001`.
- Describe what and why, not how. Leave out anything the implementation
  itself records: file listings, tool flags, config keys of tools, secret or
  env var names, exact commands. If a reader could change it without changing
  behavior, it does not belong here.
- Delete sections that do not apply rather than leaving them empty.
- Delete this comment.
-->

## Context

Why this spec exists: the problem, who has it, and what happens today.

## Goals

- What this spec delivers, as outcomes.

## Non-goals

- What it deliberately leaves out, and where that work goes instead (a later
  spec, or never).

## Behavior

How the system behaves. Prefer tables and examples over prose. Every rule
here must be covered by at least one acceptance criterion.

## CLI surface

Commands, flags, defaults and example output (text and JSON) this spec adds
or changes.

```
gitctl example --flag
```

## Acceptance criteria

Each criterion is one observable behavior that a test can check. Integration
tests carry the ID as their doc comment, e.g. `/// XXX-001`.

| ID      | Given / When / Then |
|---------|---------------------|
| XXX-001 | Given ..., when ..., then ... |

## Decisions and alternatives rejected

| Decision | Why | Rejected alternatives |
|----------|-----|-----------------------|
|          |     |                       |

## Open questions

Only while the spec is a Draft. Each question names a proposed default. The
section is removed once every question is answered, before the status moves to
Accepted.

1. Question? Proposed: ...
