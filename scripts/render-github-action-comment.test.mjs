import assert from "node:assert/strict";
import test from "node:test";
import {
  REVIEW_MARKER,
  SUMMARY_MARKER,
  joinRepoPath,
  normalizePrefix,
  parseDiffCommentableLines,
  renderSummaryComment,
  selectInlineReviewComments,
} from "./render-github-action-comment.mjs";

test("renderSummaryComment formats clean, error, warning, incomplete, and exit-2 reports", () => {
  const clean = renderSummaryComment({
    schema_version: 1,
    mode: "diff",
    scanned_files: 42,
    complete: true,
    diagnostics: [],
    suppressed_count: 1,
    unresolved_import_count: 0,
    warnings: [],
    exit_code: 0,
  });
  assert.equal(clean.isClean, true);
  assert.equal(clean.shouldCreateNew, false);
  assert.ok(clean.body.includes(SUMMARY_MARKER));
  assert.ok(clean.body.includes("Passed (0 issues)"));

  const cleanForced = renderSummaryComment(
    { mode: "diff", scanned_files: 5, diagnostics: [] },
    { commentOnClean: true }
  );
  assert.equal(cleanForced.shouldCreateNew, true);

  const dirty = renderSummaryComment(
    {
      mode: "diff",
      scanned_files: 100,
      complete: false,
      skipped_engines: ["class"],
      suppressed_count: 2,
      unresolved_import_count: 1,
      warnings: ["Skipped class checks"],
      diagnostics: [
        {
          rule_id: "graph/layer/app",
          severity: "error",
          file: "src/core/order.ts",
          line: 14,
          message: "Layer core cannot import api",
          why: "Preserve clean layering",
          hint: "Invert the dependency",
        },
        {
          rule_id: "size/file-lines",
          severity: "warn",
          file: "src/ui/big.tsx",
          line: 1,
          message: "Approaching limit",
        },
      ],
    },
    {
      serverUrl: "https://github.com",
      repository: "acme/app",
      headSha: "deadbeef",
      dirPrefix: "packages/web",
    }
  );
  assert.equal(dirty.isClean, false);
  assert.equal(dirty.errorCount, 1);
  assert.equal(dirty.warningCount, 1);
  assert.ok(
    dirty.body.includes(
      "https://github.com/acme/app/blob/deadbeef/packages/web/src/core/order.ts#L14"
    )
  );
  assert.ok(dirty.body.includes("Partial scan (`complete: false`)"));
  assert.ok(dirty.body.includes("<details><summary>Warnings (1)</summary>"));

  const errReport = renderSummaryComment({
    schema_version: 1,
    ok: false,
    error: { kind: "config", message: "unknown field `typo`" },
    exit_code: 2,
  });
  assert.equal(errReport.isClean, false);
  assert.equal(errReport.shouldCreateNew, true);
  assert.ok(errReport.body.includes("config error (exit 2)"));
});

test("parseDiffCommentableLines and selectInlineReviewComments restrict to RIGHT-side diff lines", () => {
  const patch = [
    "@@ -10,4 +10,5 @@ export function demo() {",
    " const keep = 1;",
    "-const oldLine = 2;",
    "+const addedA = 2;",
    "+const addedB = 3;",
    " return keep;",
  ].join("\n");

  const allowed = parseDiffCommentableLines(patch);
  assert.deepEqual([...allowed].sort((a, b) => a - b), [10, 11, 12, 13]);

  const comments = selectInlineReviewComments(
    {
      diagnostics: [
        {
          rule_id: "pattern/no-foo",
          severity: "error",
          file: "src/demo.ts",
          line: 11,
          message: "Avoid foo",
          hint: "Use bar",
        },
        {
          rule_id: "pattern/no-foo",
          severity: "error",
          file: "src/demo.ts",
          line: 11,
          message: "Duplicate same line/rule",
        },
        {
          rule_id: "pattern/no-outside",
          severity: "error",
          file: "src/demo.ts",
          line: 99,
          message: "Outside diff hunk",
        },
      ],
    },
    new Map([["packages/app/src/demo.ts", patch]]),
    { dirPrefix: "packages/app" }
  );

  assert.equal(comments.length, 1);
  assert.equal(comments[0].path, "packages/app/src/demo.ts");
  assert.equal(comments[0].line, 11);
  assert.equal(comments[0].side, "RIGHT");
  assert.ok(comments[0].body.includes(REVIEW_MARKER));
  assert.ok(comments[0].body.includes("Use bar"));
});

test("normalizePrefix strips leading ./ and renderSummaryComment caps excessive errors", () => {
  assert.equal(normalizePrefix("./"), "");
  assert.equal(normalizePrefix("./packages/web/"), "packages/web");
  assert.equal(joinRepoPath("./packages/web", "./src/index.ts"), "packages/web/src/index.ts");

  const manyErrors = Array.from({ length: 12 }, (_, idx) => ({
    rule_id: "pattern/no-foo",
    severity: "error",
    file: `src/f${idx}.ts`,
    line: idx + 1,
    message: `Error #${idx}`,
  }));
  const rendered = renderSummaryComment(
    { mode: "all", scanned_files: 12, diagnostics: manyErrors },
    { maxErrors: 5 }
  );
  assert.equal(rendered.errorCount, 12);
  assert.ok(rendered.body.includes("#### Errors (12)"));
  assert.ok(rendered.body.includes("Error #4"));
  assert.ok(!rendered.body.includes("Error #5"));
  assert.ok(rendered.body.includes("7 more error(s) omitted"));

  // Huge exit-2 error message and huge collapsible warnings stay bounded with balanced <details> tags
  const hugeErr = renderSummaryComment({
    ok: false,
    error: { kind: "config", message: "X".repeat(70_000) },
  });
  assert.ok(hugeErr.body.length <= 60_000);
  assert.ok(hugeErr.body.includes("truncated to stay within GitHub comment size limits"));

  const hugeWarnings = Array.from({ length: 40 }, (_, idx) => ({
    rule_id: "pattern/warn",
    severity: "warn",
    file: `src/w${idx}.ts`,
    line: 1,
    message: "W".repeat(2_000),
  }));
  const truncWarn = renderSummaryComment({
    mode: "all",
    scanned_files: 40,
    diagnostics: hugeWarnings,
  });
  assert.ok(truncWarn.body.length <= 60_000);
  const opens = (truncWarn.body.match(/<details\b/g) || []).length;
  const closes = (truncWarn.body.match(/<\/details>/g) || []).length;
  assert.equal(opens, closes, "truncated comment must close open <details> tags");
});
