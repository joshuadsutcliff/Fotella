# AGENTS.md: Fotella repo bootstrap

This file is the repo-level bootstrap for council agents (Claude Code, Codex, Kiro, AGY) working
on Fotella. It carries the context that is correct for THIS repo and points at the vault for the
governance that is shared across all work. It is owned by this repo; the vault is never edited to
match it.

## How you got here

Council agents are dispatched through `council-dispatch.sh`, which sets the working directory to
the vault (`/Users/josh/ObsidianVaults/JSutcliff`) and adds this repo as a writable directory. So
when you read this, you have ALREADY loaded:

- the vault `CLAUDE.md`, `AGENTS.md`, `.claude/settings.local.json`, `.kiro/steering`, `GEMINI.md`
  (the governance layer, loaded from the vault working directory), and
- your own user layer (`~/.claude` hooks/skills, `~/.codex/config.toml` hooks, `~/.kiro` skills,
  `~/.gemini` config), which loads from `$HOME` regardless of where you run.

The vault governance layer is authoritative for who the agents are, the writing rules, the
signed-edit convention, the model policy, and the boundaries. Read it there. Do not restate it here.

## What this repo is

Fotella is a Rust photo-management application (a desktop app in the lineage of the legacy photo manager). Workspace layout:

- `Cargo.toml` plus `crates/` (a Cargo workspace: `fotella-app`, `fotella-ui`, `fotella-edit`,
  `fotella-image`, `fotella-catalog`, `fotella-thumb`, `fotella-agent`, and others).
- `rust-toolchain.toml` pins the toolchain. Build with `cargo build`; test with `cargo test`.
- `docs/` holds the ratified design and build plan, specs, reviews, and build reports.
- `book/` is the mdBook.

Match the existing crate structure and Rust conventions. Read the relevant crate before writing.

## The line: repo context vs vault note-rules

The vault governance layer (identity, boundaries, writing style, model policy, signed edits)
applies here, because it governs how the agents behave anywhere.

The vault NOTE-rules do NOT apply here. This is a Rust repo, not the Obsidian vault. Specifically,
do not apply to files in this repo:

- YAML frontmatter (`type`, `date`, `status`, domain fields),
- the closed `type:` vocabulary or `tag-vocabulary.md` tags,
- the `project:` must-match-folder rule,
- the orphan standing order and link-and-frontmatter policy,
- Dataview surfacing, append-only session-log rules, `+Inbox` staging.

Those are vault conventions for vault notes. Repo docs follow ordinary repo conventions: plain
Markdown, dates as YYYY-MM-DD, no vault frontmatter required.

## Drift detection

This file and the repo `CLAUDE.md` are repo-owned and must not drift into restating vault rules
(which would rot the instant the vault changes). The check is `./co-load-check.sh` at the repo
root: it confirms the vault governance files are reachable and intact from here and flags if this
bootstrap has grown a copied-rule block. Run it if you suspect the bootstrap is stale.

Signed: [kiro 2026-10-21]
