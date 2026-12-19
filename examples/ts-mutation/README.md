# TypeScript runner tests

See the [installed skill guide](../../skills/tea-guard/references/ts-mutation.md)
for setup and usage. To test the shipped script from this directory, use
Node 22.12+ and Git.

```sh
job=$(mktemp -d)
npm install --prefix "$job" --ignore-scripts --no-audit --no-fund typescript@5.9.3 vitest@4.1.12
NODE_PATH="$job/node_modules" VITEST_MODULES="$job/node_modules" node --test test.cjs
```
