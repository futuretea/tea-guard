#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const SUMMARY_MARKER = "<!-- tea-guard:summary -->";
export const REVIEW_MARKER = "<!-- tea-guard:review -->";
export const MAX_RENDERED_ERRORS = 100;
export const MAX_RENDERED_WARNINGS = 50;
export const MAX_INLINE_REVIEW_COMMENTS = 50;
const MAX_COMMENT_CHARS = 60_000;

function escapeMarkdownText(text) {
  return String(text ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/\r?\n/g, " ");
}

function escapeInlineCode(text) {
  const s = String(text ?? "").replace(/\r?\n/g, " ");
  return s.includes("`") ? `\`\` ${s} \`\`` : `\`${s}\``;
}

function encodeRepoPath(relPath) {
  return String(relPath)
    .replace(/\\/g, "/")
    .split("/")
    .map((seg) => encodeURIComponent(seg))
    .join("/");
}

export function normalizePrefix(dirPrefix) {
  const clean = String(dirPrefix ?? "")
    .replace(/\\/g, "/")
    .replace(/^(?:\/+|\.\/)+/, "")
    .replace(/\/+$/, "");
  return clean === "." ? "" : clean;
}

export function joinRepoPath(dirPrefix, filePath) {
  const prefix = normalizePrefix(dirPrefix);
  const rel = String(filePath ?? "")
    .replace(/\\/g, "/")
    .replace(/^(?:\/+|\.\/)+/, "");
  if (!rel) return "";
  return prefix ? `${prefix}/${rel}` : rel;
}

function formatLocation(diag, opts) {
  const repoPath = joinRepoPath(opts.dirPrefix, diag.file);
  if (!repoPath) return "(repository)";
  const line = Number.isInteger(diag.line) && diag.line > 0 ? diag.line : 0;
  const label = line > 0 ? `${repoPath}:${line}` : repoPath;
  if (opts.serverUrl && opts.repository && opts.headSha) {
    const base = `${opts.serverUrl.replace(/\/+$/, "")}/${opts.repository}/blob/${encodeURIComponent(opts.headSha)}/${encodeRepoPath(repoPath)}`;
    const url = line > 0 ? `${base}#L${line}` : base;
    return `[${escapeInlineCode(label)}](${url})`;
  }
  return escapeInlineCode(label);
}

/**
 * Parse a unified git diff file patch and return all RIGHT-side line numbers
 * where GitHub accepts inline pull request review comments (`+` added and ` ` context lines).
 */
export function parseDiffCommentableLines(patch) {
  const lines = new Set();
  if (!patch || typeof patch !== "string") return lines;
  let rightLine = 0;
  let inHunk = false;
  for (const raw of patch.split(/\r?\n/)) {
    const header = raw.match(/^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
    if (header) {
      rightLine = Number(header[1]);
      inHunk = true;
      continue;
    }
    if (!inHunk) continue;
    if (raw.startsWith("+")) {
      lines.add(rightLine);
      rightLine += 1;
    } else if (raw.startsWith(" ")) {
      lines.add(rightLine);
      rightLine += 1;
    } else if (raw.startsWith("-")) {
      // Deletion only exists on LEFT side.
    } else if (raw.startsWith("\\")) {
      // "\ No newline at end of file"
    }
  }
  return lines;
}

function lookupPatch(patchesByRepoPath, repoPath) {
  return patchesByRepoPath instanceof Map
    ? patchesByRepoPath.get(repoPath)
    : patchesByRepoPath?.[repoPath];
}

function buildInlineCommentBody(diag) {
  const badges = { error: "**Error**", warn: "**Warning**" };
  const badge = badges[diag.severity] ?? "**Info**";
  const parts = [
    REVIEW_MARKER,
    `${badge} ${escapeInlineCode(diag.rule_id)}: ${escapeMarkdownText(diag.message)}`,
  ];
  if (diag.why) parts.push(`- **Why:** ${escapeMarkdownText(diag.why)}`);
  if (diag.hint) parts.push(`- **Hint:** ${escapeMarkdownText(diag.hint)}`);
  return parts.join("\n");
}

/**
 * Build deduplicated GitHub PR inline review comments restricted to commentable diff hunk lines.
 */
export function selectInlineReviewComments(report, patchesByRepoPath, options = {}) {
  const maxComments = options.maxComments ?? MAX_INLINE_REVIEW_COMMENTS;
  if (!report || report.ok === false || !Array.isArray(report.diagnostics)) {
    return [];
  }
  const commentableCache = new Map();
  const seen = new Set();
  const comments = [];

  for (const diag of report.diagnostics) {
    if (comments.length >= maxComments) break;
    const line = Number(diag.line);
    if (!Number.isInteger(line) || line <= 0 || !diag.file) continue;
    const repoPath = joinRepoPath(options.dirPrefix, diag.file);
    const patch = lookupPatch(patchesByRepoPath, repoPath);
    if (!patch) continue;

    let allowed = commentableCache.get(repoPath);
    if (!allowed) {
      allowed = parseDiffCommentableLines(patch);
      commentableCache.set(repoPath, allowed);
    }
    const dedupeKey = `${repoPath}:${line}:${diag.rule_id}`;
    if (!allowed.has(line) || seen.has(dedupeKey)) continue;
    seen.add(dedupeKey);

    comments.push({ path: repoPath, line, side: "RIGHT", body: buildInlineCommentBody(diag) });
  }
  return comments;
}

function renderDiagnosticBullet(diag, opts) {
  const loc = formatLocation(diag, opts);
  const lines = [
    `- ${escapeInlineCode(diag.rule_id)} ${loc} — ${escapeMarkdownText(diag.message)}`,
  ];
  if (diag.why) lines.push(`  - Why: ${escapeMarkdownText(diag.why)}`);
  if (diag.hint) lines.push(`  - Hint: ${escapeMarkdownText(diag.hint)}`);
  return lines.join("\n");
}

function truncateCommentBody(body) {
  if (body.length <= MAX_COMMENT_CHARS) return body;
  const suffix = "\n\n_...output truncated to stay within GitHub comment size limits._";
  const closeTag = "\n\n</details>";
  const reserve = suffix.length + closeTag.length * 4;
  let sliced = body.slice(0, Math.max(0, MAX_COMMENT_CHARS - reserve));
  const opens = (sliced.match(/<details\b/g) || []).length;
  const closes = (sliced.match(/<\/details>/g) || []).length;
  const unclosed = Math.max(0, opens - closes);
  if (unclosed > 0) {
    sliced += closeTag.repeat(Math.min(unclosed, 4));
  }
  return `${sliced}${suffix}`;
}

function renderFailedRunComment(report) {
  const errKind = report?.error?.kind ?? "runtime";
  const errMsg = report?.error?.message ?? "tea-guard failed before producing a check report.";
  const body = truncateCommentBody(
    [
      SUMMARY_MARKER,
      "### tea-guard check failed to run",
      "",
      `> **${escapeMarkdownText(errKind)} error (exit 2):** ${escapeMarkdownText(errMsg)}`,
      "",
      "Fix the configuration or Git environment error above and re-run the check.",
    ].join("\n")
  );
  return { body, isClean: false, shouldCreateNew: true, errorCount: 0, warningCount: 0 };
}

function plural(n, word) {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

function formatStatusHeadline(errorCount, warningCount) {
  if (errorCount > 0) return `Failed (${plural(errorCount, "error")}, ${plural(warningCount, "warning")})`;
  if (warningCount > 0) return `Passed with ${plural(warningCount, "warning")}`;
  return "Passed (0 issues)";
}

function appendCollapsibleGroup(lines, title, items, options, maxItems) {
  if (items.length === 0) return;
  lines.push("", `<details><summary>${title} (${items.length})</summary>`, "");
  for (const diag of items.slice(0, maxItems)) {
    lines.push(renderDiagnosticBullet(diag, options));
  }
  if (items.length > maxItems) {
    lines.push("", `_...and ${items.length - maxItems} more omitted._`);
  }
  lines.push("", "</details>");
}

function appendHeaderNotes(lines, report) {
  if (report.complete === false) {
    const skipped = Array.isArray(report.skipped_engines) ? report.skipped_engines : [];
    const skippedStr = skipped.length > 0 ? ` (${skipped.map(escapeInlineCode).join(", ")})` : "";
    lines.push("", "> [!NOTE]", `> Partial scan (\`complete: false\`): skipped engines${skippedStr}.`);
  }
  if (Array.isArray(report.warnings) && report.warnings.length > 0) {
    lines.push("", "**Runtime notes:**");
    for (const w of report.warnings.slice(0, 10)) {
      lines.push(`- ${escapeMarkdownText(w)}`);
    }
  }
}

/**
 * Render the sticky PR summary comment (and Job Summary) from a `tea-guard check --format json` payload.
 */
export function renderSummaryComment(report, options = {}) {
  if (!report || report.ok === false) {
    return renderFailedRunComment(report);
  }
  const commentOnClean = Boolean(options.commentOnClean);
  const maxErrors = options.maxErrors ?? MAX_RENDERED_ERRORS;
  const maxWarnings = options.maxWarnings ?? MAX_RENDERED_WARNINGS;
  const diagnostics = Array.isArray(report.diagnostics) ? report.diagnostics : [];
  const errors = diagnostics.filter((d) => d.severity === "error");
  const warnings = diagnostics.filter((d) => d.severity === "warn");
  const infos = diagnostics.filter((d) => d.severity === "info");
  const isClean = diagnostics.length === 0;

  const lines = [
    SUMMARY_MARKER,
    `### tea-guard: ${formatStatusHeadline(errors.length, warnings.length)}`,
    "",
    `Mode: \`${report.mode ?? "diff"}\` · Scanned: **${report.scanned_files ?? 0}** files · Suppressed: **${report.suppressed_count ?? 0}** · Unresolved imports: **${report.unresolved_import_count ?? 0}**`,
  ];
  appendHeaderNotes(lines, report);
  if (errors.length > 0) {
    lines.push("", `#### Errors (${errors.length})`, "");
    for (const diag of errors.slice(0, maxErrors)) lines.push(renderDiagnosticBullet(diag, options));
    if (errors.length > maxErrors) {
      lines.push(
        "",
        `_...and ${errors.length - maxErrors} more error(s) omitted (see full report or SARIF artifact)._`
      );
    }
  }
  appendCollapsibleGroup(lines, "Warnings", warnings, options, maxWarnings);
  appendCollapsibleGroup(lines, "Info", infos, options, maxWarnings);

  const body = truncateCommentBody(lines.join("\n"));

  return {
    body,
    isClean,
    shouldCreateNew: !isClean || commentOnClean,
    errorCount: errors.length,
    warningCount: warnings.length,
  };
}

function runCli() {
  const reportPath = process.argv[2];
  if (!reportPath) {
    console.error("Usage: render-github-action-comment.mjs <report.json>");
    process.exit(2);
  }
  let report;
  try {
    report = JSON.parse(fs.readFileSync(reportPath, "utf8"));
  } catch (err) {
    report = {
      ok: false,
      error: { kind: "io", message: `Failed to parse report JSON: ${err.message}` },
    };
  }
  const res = renderSummaryComment(report, {
    serverUrl: process.env.GITHUB_SERVER_URL,
    repository: process.env.GITHUB_REPOSITORY,
    headSha: process.env.TEA_GUARD_HEAD_SHA || process.env.GITHUB_SHA,
    dirPrefix: process.env.TEA_GUARD_DIR_PREFIX || "",
    commentOnClean: process.env.TEA_GUARD_COMMENT_ON_CLEAN === "true",
  });
  process.stdout.write(`${res.body}\n`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  runCli();
}
