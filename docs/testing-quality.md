# Checking test quality

## Repeated identifiers in Go assertions

The [opt-in example](../examples/testing-quality/tea-guard.yaml) flags calls such as
`require.Equal(t, got, got)`. A copy error can leave a test comparing a value
with itself. Check the expected value against the behavior being tested.

Run from the repository root with tea-guard on PATH.

```sh
tea-guard --root examples/testing-quality test --rule pattern/go-self-equal --format json
tea-guard --root examples/testing-quality check --all --format json
```

The first command checks the rule against positive and negative fixtures.
Expect one passing suite. The second scans the example directory. Expect
two `pattern/go-self-equal` warnings in the fail fixture at lines 4 and 5,
and none in the pass fixture. Warnings alone leave the exit code at zero.
The snippets are parser inputs. Neither command runs Go tests.

To try it in a project, copy the rule into the existing `pattern.rules` list.
Keep the project's other settings. Use `tea-guard check --diff HEAD --format json`
for local edits or `tea-guard check --all --format json` for the full scope.

The query looks in Go test files for a selector named `assert.Equal` or
`require.Equal` with an identifier as the first argument and matching
identifiers in the next two positions. It does not resolve imports or types.
A local object with the same name can trigger a warning. Aliased imports,
repeated calls, field accesses and other expressions can go undetected.
A warning warrants inspection. A clean scan says nothing about whether
the tests detect a regression.

## Optional mutation experiments

Start with a specific mistake that would break a documented behavior. Try a
direct counterexample first. For example, if a limit is inclusive, check the
value at the limit and the first value above it. If this settles the question,
stop there.

When the strength of a critical assertion is still unclear, an authorized
isolated job can run the [Go](../skills/tea-guard/references/go-mutation.md)
or [TypeScript with Vitest](../skills/tea-guard/references/ts-mutation.md)
runner from the [tea-guard skill](../skills/tea-guard/SKILL.md). Install the
whole skill outside the target. Binary releases contain only the static CLI.
Keep the default four-point budget unless the task calls for a wider run.

Check that the sample actually touched the decision in question and ran the
relevant tests. If it missed either, the question remains open. A surviving
change may be equivalent. Confirm the difference with a concrete input and
an independent expectation before reporting a test gap. Reproduce any claimed
product defect on unmodified code.
