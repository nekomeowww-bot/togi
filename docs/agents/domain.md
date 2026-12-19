# Domain Docs

How the engineering skills should consume this repo's domain documentation when exploring the codebase.

## Before exploring, read these

- **`CONTEXT.md`** at the repo root, or
- **`CONTEXT-MAP.md`** at the repo root if it exists: it points at one `CONTEXT.md` per context. Read each one relevant to the topic.
- **`docs/adr/`**: read ADRs that touch the area you're about to work in. In multi-context repos, also check `src/<context>/docs/adr/` for context-scoped decisions.

If any of these files don't exist, **proceed silently**. Don't flag their absence; don't suggest creating them upfront. The `design` skill creates them lazily when terms or decisions actually get resolved.

## File structure

Single-context repo (most repos):

```
/
├── CONTEXT.md
├── docs/adr/
│   ├── 0001-<slug>.md
│   └── 0002-<slug>.md
├── crates/
└── packages/
```

Multi-context repo (presence of `CONTEXT-MAP.md` at the root):

```
/
├── CONTEXT-MAP.md
├── docs/adr/                          ← system-wide decisions
└── src/
    ├── ordering/
    │   ├── CONTEXT.md
    │   └── docs/adr/                  ← context-specific decisions
    └── billing/
        ├── CONTEXT.md
        └── docs/adr/
```

This repo uses the single-context layout: root `CONTEXT.md` plus `docs/adr/`.

## Use the glossary's vocabulary

When your output names a domain concept (in an issue title, a refactor proposal, a hypothesis, a test name), use the term as defined in `CONTEXT.md`. Don't drift to synonyms the glossary explicitly avoids.

If the concept you need isn't in the glossary yet, that's a signal: either you're inventing language the project doesn't use (reconsider) or there's a real gap (note it for the `design` skill).

## Design cost order

When a change needs a new mechanism, you prefer the lowest-cost option that works:

1. Core or standard library code, meaning ordinary `.tg` code or `@togi-lang/std` code that uses existing rules
2. A compiler intrinsic, meaning a name the compiler knows by name
3. A semantic rule exception, meaning a special case inside an existing rule
4. New syntax, meaning a keyword, a grammar form, or a token

Rank each design proposal by its costliest required change. Break ties by count, so a proposal that needs one cheap change beats a proposal that needs three at the same level.

## Writing .tg and .tgx code

When you write `.tg` or `.tgx` code and a diagnostic does not lead you to the fix, log the mistake in `docs/audit/togi-writing-log.md`. Duplicate entries tell you which diagnostics and which docs need work.

## Flag ADR conflicts

If your output contradicts an existing ADR, surface it explicitly rather than silently overriding:

> _Contradicts ADR-0007 (algebraic effects), but worth reopening because…_
