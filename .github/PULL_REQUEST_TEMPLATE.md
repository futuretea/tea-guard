## Summary

<!-- Describe what this PR changes and why. -->

## Verification

- [ ] `node scripts/stage-npm-packages.mjs --check-only`
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] `cargo test`
- [ ] `cargo run -- check --all --format agent`
- [ ] Updated `README.md` / `CHANGELOG.md` if behavior or config schema changed
