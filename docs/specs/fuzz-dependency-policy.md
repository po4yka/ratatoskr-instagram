# Fuzz dependency policy

The workspace in `fuzz/` has its own `Cargo.lock`, so CI checks its dependency graph separately from the main one. Maintainers see the result in the CI run.

- CI resolves the fuzz graph with `cargo metadata --locked`. A stale `fuzz/Cargo.lock` fails the gate.
- `cargo deny` checks both graphs against the whole of `deny.toml`. The license allowlist and the advisory rules apply to the fuzz graph as they do to the main one, and a violation in either graph fails the gate.
- The only license exception is for `libfuzzer-sys`, at exactly version 0.4.13.
- An ignored advisory applies to both graphs. `deny.toml` gives the reason and a review date for each one.
