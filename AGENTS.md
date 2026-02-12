# Repository Guidelines

## Project Structure & Module Organization
This repository is a small Rust crate with a binary entrypoint and a library test module.
- `src/main.rs`: BASIC-like interpreter runtime (command parsing and execution loop).
- `src/lib.rs`: library surface and unit test module (`#[cfg(test)]`).
- `Cargo.toml` / `Cargo.lock`: package metadata and dependency lockfile.
- `target/`: build artifacts (generated; do not edit).

When adding features, keep parser/execution logic in focused functions and split larger concerns into new modules under `src/` (for example, `src/parser.rs`, `src/runtime.rs`).

## Build, Test, and Development Commands
Use Cargo from the repository root:
- `cargo build`: compile debug artifacts.
- `cargo run < input.bas`: run interpreter against a program from stdin.
- `cargo test`: run unit tests.
- `cargo fmt`: apply standard Rust formatting.
- `cargo clippy -- -D warnings`: run lints and treat warnings as errors.

## Coding Style & Naming Conventions
- Follow rustfmt defaults (4-space indentation; no manual alignment rules).
- Use `snake_case` for functions/variables/modules and `PascalCase` for enums/types.
- Keep enums and match arms explicit; prefer `Option`/`Result` over panics in parser/runtime paths.
- Write small, single-purpose functions (e.g., parsing vs execution vs I/O).

## Testing Guidelines
- Place unit tests next to code under `#[cfg(test)]` modules.
- Name tests by behavior, e.g., `parses_print_command`, `goto_skips_to_index`.
- Cover command parsing edge cases and control-flow behavior (`IF`, `GOTO`, `END`).
- Run `cargo test` before every PR.

## Commit & Pull Request Guidelines
This repository currently has no commit history, so use this baseline:
- Commit format: imperative, scoped subject (example: `parser: reject malformed GOTO lines`).
- Keep commits atomic (one logical change per commit).
- PRs should include: summary, rationale, test evidence (`cargo test`/`cargo clippy`), and any behavior changes with sample input/output.

## Security & Configuration Tips
- Treat stdin programs as untrusted input; avoid `unwrap()` in new parsing paths.
- Do not commit secrets or local machine-specific settings.
