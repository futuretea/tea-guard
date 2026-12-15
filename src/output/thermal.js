function drawFileCellLabels(cellsLayer, fr, f, col) {
  if (fr.w < 44 || fr.h < 20) return;
  const tc = col.lum > 0.58 ? "#0F172A" : "#F8FAFC";
  const fname = f.path.split("/").pop().replace(/\.[^.]+$/, "");
  const fc = Math.max(3, Math.floor((fr.w - 10) / 6.6));
  const shortName = fname.length > fc ? fname.slice(0, fc - 1) + "…" : fname;
  cellsLayer.append(svgEl("text", { x: fr.x + 5, y: fr.y + 13.5, fill: tc, "font-size": "10", class: "cell-name" }, shortName));
  if (fr.h < 32 || fr.w < 48) return;
  const line2 = state.mode === "activity" ? `${f.touches}t`
    : f.primaryTag ? (fr.w >= 96 ? `${f.primaryTag} ${f.temp}°C` : f.primaryTag) : `${f.temp}°C`;
  cellsLayer.append(svgEl("text", { x: fr.x + 5, y: fr.y + 25.5, fill: tc, opacity: f.status === "ok" ? "0.68" : "0.95", "font-size": "9.5", class: "cell-meta" }, line2));
}

function drawFileCell(cellsLayer, fr, dimSel, query) {
  const f = fr.file, col = cellFill(f), isSel = state.selectedFile === f.path;
  const isDim = dimSel || (state.focusIssues && f.status === "ok" && !isSel) || (query && !f.path.toLowerCase().includes(query));
  const cell = svgEl("rect", {
    x: fr.x + 0.5, y: fr.y + 0.5, width: Math.max(1, fr.w - 1), height: Math.max(1, fr.h - 1),
    rx: 4, fill: col.css, class: fileCellClass(f, isSel, isDim),
  });
  bindCellEvents(cell, f);
  cellsLayer.append(cell);
  drawFileCellLabels(cellsLayer, fr, f, col);
}

function dirBoxClass(ctx, dObj, dimSel) {
  const isSel = ctx.activeDir === dObj.dir, isIn = ctx.activeIn.has(dObj.dir), isOut = ctx.activeOut.has(dObj.dir);
  const dimFocus = state.focusIssues && !dObj.files.some(f => f.status !== "ok") && !isSel;
  const dimQ = ctx.query && !dObj.files.some(f => f.path.toLowerCase().includes(ctx.query));
  const parts = ["dir-box"];
  if (isSel) parts.push("selected-dir");
  else if (dObj.files.some(f => f.status === "err")) parts.push("has-err");
  else if (isIn) parts.push("dep-in");
  else if (isOut) parts.push("dep-out");
  if (dimSel || dimFocus || dimQ) parts.push("dimmed");
  return parts.join(" ");
}

function drawDirBox(ctx, dObj, box, sIdx, title) {
  const { dx, dy, dw, dh } = box;
  ctx.dirAnchors.set(dObj.dir, { topX: dx + dw / 2, topY: dy + 1, botX: dx + dw / 2, botY: dy + dh - 1, cx: dx + dw / 2, cy: dy + dh / 2, strataIdx: sIdx });
  const dimSel = ctx.activeDir && ctx.activeDir !== dObj.dir && !ctx.activeIn.has(dObj.dir) && !ctx.activeOut.has(dObj.dir);
  ctx.cellsLayer.append(svgEl("rect", { x: dx, y: dy, width: dw, height: dh, rx: 6, class: dirBoxClass(ctx, dObj, dimSel) }));

  const mc = Math.max(4, Math.floor((dw - 14) / 6.6));
  const lbl = svgEl("text", { x: dx + 7, y: dy + 14, class: "dir-label" }, title.length > mc ? title.slice(0, mc - 1) + "…" : title);
  lbl.addEventListener("click", (e) => {
    e.stopPropagation();
    const top = [...dObj.files].sort((a, b) => b.temp - a.temp)[0];
    state.selectedDir = dObj.dir; state.selectedFile = top ? top.path : null; renderAll();
  });
  ctx.cellsLayer.append(lbl);
  const rects = squarify(dObj.files.map(f => ({ file: f, value: Math.max(30, f.loc) })), dx + 4, dy + 20, Math.max(2, dw - 8), Math.max(2, dh - 24));
  for (const fr of rects) drawFileCell(ctx.cellsLayer, fr, dimSel, ctx.query);
}

function makeArcPath(a, b) {
  const down = b.strataIdx > a.strataIdx, up = b.strataIdx < a.strataIdx;
  const x1 = a.cx, y1 = down ? a.botY : up ? a.topY : a.cy;
  const x2 = b.cx, y2 = down ? b.topY : up ? b.botY : b.cy;
  const ctrl = Math.max(28, Math.abs(y2 - y1) * 0.48);
  if (down) return `M ${x1 + 8} ${y1} C ${x1 + 18} ${y1 + ctrl}, ${x2 + 18} ${y2 - ctrl}, ${x2 + 8} ${y2}`;
  if (up) return `M ${x1 - 12} ${y1} C ${x1 - 44} ${y1 - ctrl}, ${x2 - 44} ${y2 + ctrl}, ${x2 - 12} ${y2}`;
  return `M ${x1} ${y1} Q ${(x1 + x2) / 2} ${y1 - 28} ${x2} ${y2}`;
}

function drawActiveSelectionArcs(ctx) {
  if (!ctx.activeDir || !ctx.dirAnchors.has(ctx.activeDir)) return;
  const curA = ctx.dirAnchors.get(ctx.activeDir);
  const isFlat = state.layout === "treemap";
  for (const inDir of ctx.activeIn) {
    const a = ctx.dirAnchors.get(inDir);
    if (a && (isFlat || curA.strataIdx >= a.strataIdx)) {
      ctx.activeEdges.append(svgEl("path", { d: makeArcPath(a, curA), class: "dep-arc in", "marker-end": "url(#arrow-in)" }));
    }
  }
  for (const outDir of ctx.activeOut) {
    const b = ctx.dirAnchors.get(outDir);
    if (b && (isFlat || b.strataIdx >= curA.strataIdx)) {
      ctx.activeEdges.append(svgEl("path", { d: makeArcPath(curA, b), class: "dep-arc out", "marker-end": "url(#arrow-out)" }));
    }
  }
}

function drawDependencyArcs(ctx) {
  for (const [src, dsts] of Object.entries(outEdges)) {
    const a = ctx.dirAnchors.get(src); if (!a) continue;
    for (const dst of dsts) {
      const b = ctx.dirAnchors.get(dst); if (!b) continue;
      const isRev = (state.layout !== "treemap" && b.strataIdx < a.strataIdx) || cycleSet.has(src + "->" + dst);
      if (isRev) ctx.activeEdges.append(svgEl("path", { d: makeArcPath(a, b), class: "dep-arc reverse", "marker-end": "url(#arrow-rev)" }));
      else if (!ctx.activeDir) ctx.ambientEdges.append(svgEl("path", { d: makeArcPath(a, b), class: "dep-arc ambient" }));
    }
  }
  drawActiveSelectionArcs(ctx);
}

function drawStratumRow(ctx, st, sIdx, curY, rowH, W) {
  const pad = 12, railW = 148, rowW = W - pad * 2;
  const lFiles = st.dirs.flatMap(d => d.files);
  const lErrs = lFiles.reduce((s, f) => s + f.errors.length, 0);
  const lWarns = lFiles.reduce((s, f) => s + f.warns.length, 0);
  ctx.bgLayer.append(svgEl("rect", { x: pad, y: curY, width: rowW, height: rowH, rx: 8, class: "strata-bg" }));
  ctx.bgLayer.append(svgEl("rect", { x: pad, y: curY, width: railW, height: rowH, rx: 8, class: "strata-rail" }));
  ctx.bgLayer.append(svgEl("text", { x: pad + 14, y: curY + 23, class: "strata-id" }, st.id));
  ctx.bgLayer.append(svgEl("text", { x: pad + 42, y: curY + 23, class: "strata-name" }, st.name));
  if (lErrs > 0) ctx.bgLayer.append(svgEl("text", { x: pad + 14, y: curY + 42, class: "strata-badge-err" }, `✕ ${lErrs} err${lWarns ? " / " + lWarns + " warn" : ""}`));
  else if (lWarns > 0) ctx.bgLayer.append(svgEl("text", { x: pad + 14, y: curY + 42, class: "strata-badge-warn" }, `! ${lWarns} warn`));
  else ctx.bgLayer.append(svgEl("text", { x: pad + 14, y: curY + 42, class: "strata-badge-ok" }, "✓ Healthy"));
  ctx.bgLayer.append(svgEl("text", { x: pad + 14, y: curY + 60, class: "strata-sub" }, `${st.dirs.length} dirs, ${lFiles.length} files`));

  const areaX = pad + railW + 10, areaY = curY + 8, areaW = rowW - railW - 18, areaH = rowH - 16;
  const sorted = [...st.dirs].sort((a, b) => Math.max(...b.files.map(f => f.temp)) - Math.max(...a.files.map(f => f.temp)));
  const rows = sorted.length >= 7 ? [sorted.slice(0, Math.ceil(sorted.length / 2)), sorted.slice(Math.ceil(sorted.length / 2))] : [sorted];
  const subH = (areaH - 8 * (rows.length - 1)) / rows.length;
  rows.forEach((rowDirs, srIdx) => {
    const sy = areaY + srIdx * (subH + 8);
    const weights = rowDirs.map(d => Math.max(320, d.files.reduce((a, f) => a + f.loc, 0)));
    const sumW = weights.reduce((a, b) => a + b, 0);
    const availW = areaW - 8 * Math.max(0, rowDirs.length - 1);
    let dx = areaX;
    rowDirs.forEach((dObj, dIdx) => {
      const dw = (weights[dIdx] / sumW) * availW;
      drawDirBox(ctx, dObj, { dx, dy: sy, dw, dh: subH }, sIdx, shortDirTitle(dObj.dir, st.name));
      dx += dw + 8;
    });
  });
}

function renderCanvas(files) {
  const frame = document.getElementById("thermalFrame");
  const svg = document.getElementById("thermalSvg");
  const W = Math.max(660, Math.floor(frame.getBoundingClientRect().width));
  svg.replaceChildren();
  if (!files.length) { svg.setAttribute("viewBox", `0 0 ${W} 200`); return; }

  const defs = svgEl("defs");
  for (const [id, col] of [["arrow-in", "#38BDF8"], ["arrow-out", "#F59E0B"], ["arrow-rev", "#F43F5E"]]) {
    const m = svgEl("marker", { id, viewBox: "0 0 10 10", refX: "8", refY: "5", markerWidth: "6", markerHeight: "6", orient: "auto-start-reverse" });
    m.append(svgEl("path", { d: "M 0 1.5 L 8.5 5 L 0 8.5 z", fill: col }));
    defs.append(m);
  }
  svg.append(defs);

  const ctx = {
    bgLayer: svgEl("g"), ambientEdges: svgEl("g"), cellsLayer: svgEl("g"), activeEdges: svgEl("g"),
    dirAnchors: new Map(), activeDir: state.selectedDir,
    activeIn: new Set(state.selectedDir ? (inEdges[state.selectedDir] || []) : []),
    activeOut: new Set(state.selectedDir ? (outEdges[state.selectedDir] || []) : []),
    query: state.search.trim().toLowerCase(),
  };
  svg.append(ctx.bgLayer, ctx.ambientEdges, ctx.cellsLayer, ctx.activeEdges);

  if (state.layout === "treemap") {
    svg.setAttribute("viewBox", `0 0 ${W} 620`);
    const byDir = new Map();
    for (const f of files) (byDir.get(f.dir) || byDir.set(f.dir, []).get(f.dir)).push(f);
    const dirRects = squarify([...byDir.entries()].map(([dir, list]) => ({ dir, files: list, value: list.reduce((s, f) => s + Math.max(25, f.loc), 0) })), 8, 8, W - 16, 604);
    for (const dr of dirRects) drawDirBox(ctx, dr, { dx: dr.x + 2, dy: dr.y + 2, dw: Math.max(4, dr.w - 4), dh: Math.max(4, dr.h - 4) }, 0, dr.dir);
  } else {
    const strata = buildStrata(files);
    const heights = strata.map(s => s.dirs.length >= 7 ? 156 : s.dirs.length >= 4 ? 108 : 88);
    const H = 24 + heights.reduce((a, b) => a + b, 0) + 10 * Math.max(0, strata.length - 1);
    svg.setAttribute("viewBox", `0 0 ${W} ${H}`);
    let curY = 12;
    strata.forEach((st, idx) => { drawStratumRow(ctx, st, idx, curY, heights[idx], W); curY += heights[idx] + 10; });
  }
  drawDependencyArcs(ctx);
  svg.onclick = () => { if (state.selectedFile || state.selectedDir) { state.selectedFile = null; state.selectedDir = null; renderAll(); } };
}

function summarizeRules(list) {
  const counts = new Map();
  for (const x of list) counts.set(x.rule, (counts.get(x.rule) || 0) + 1);
  return [...counts.entries()].map(([r, c]) => c > 1 ? `${r} x${c}` : r).join(", ");
}

function renderFileDetail(insp, files, selected) {
  const top = el("div", { class: "insp-top" }), row = el("div", { class: "insp-row" }), tw = el("div");
  tw.append(el("h2", { class: "insp-title mono" }, selected.path), el("div", { class: "insp-subtitle" }, selected.layer ? `${selected.layer.id} ${selected.layer.name}` : selected.dir));
  const backBtn = el("button", { class: "copy-btn" }, "Back");
  backBtn.addEventListener("click", () => { state.selectedFile = null; state.selectedDir = null; renderAll(); });
  row.append(tw, backBtn); top.append(row); insp.append(top);

  const body = el("div", { class: "insp-body" });
  const hero = el("div", { class: "detail-hero" });
  const badge = selected.status === "err" ? "✕ Blocking Error" : selected.status === "warn" ? "! Advisory Warning" : "✓ Healthy";
  hero.append(el("div", { class: `detail-temp ${selected.status}` }, `${selected.temp.toFixed(1)}°C`), el("span", { class: `sev-badge ${selected.status}` }, badge));
  body.append(hero);

  const dSec = el("div"), qList = el("div", { class: "queue-list" });
  dSec.append(el("h3", { class: "sec-label" }, "Findings"));
  for (const [list, cls, lbl] of [[selected.errors, "err", "ERROR"], [selected.warns, "warn", "WARN"]]) {
    for (const item of list) {
      const r = el("div", { class: `queue-row ${cls}`, style: "cursor:default" });
      const rh = el("div", { class: "queue-row-head" });
      rh.append(el("span", { class: "queue-path" }, item.line ? `${item.rule}:${item.line}` : item.rule), el("span", { class: `sev-badge ${cls}` }, lbl));
      r.append(rh, el("div", { class: "queue-reason" }, item.msg));
      qList.append(r);
    }
  }
  if (!selected.errors.length && !selected.warns.length) {
    qList.append(el("div", { class: "empty-state" }, `No violations or warnings. Size (${selected.loc}/${limits.max_file_lines}) and boundaries are healthy.`));
  }
  dSec.append(qList); body.append(dSec);
  renderDetailExtras(body, files, selected);
  insp.append(body);
}

function renderDetailExtras(body, files, selected) {
  const mSec = el("div"), mg = el("div", { class: "metric-grid" });
  mSec.append(el("h3", { class: "sec-label" }, "Metrics"));
  for (const [k, v] of [["Lines", `${selected.loc} / ${limits.max_file_lines}`], ["Max Func / CC", `${selected.max_func_lines}L / CC ${selected.max_cc}`], ["Git Touches", `${selected.touches}`], ["Dir Fan-In / Out", `${selected.fanIn} / ${selected.fanOut}`]]) {
    const mc = el("div", { class: "metric-cell" });
    mc.append(el("div", { class: "metric-k" }, k), el("div", { class: "metric-v" }, v));
    mg.append(mc);
  }
  mSec.append(mg); body.append(mSec);

  const ins = inEdges[selected.dir] || [], outs = outEdges[selected.dir] || [];
  if (ins.length || outs.length) {
    const depSec = el("div"), wrap = el("div", { class: "dep-chips" });
    depSec.append(el("h3", { class: "sec-label" }, `Directory Edges (${selected.dir})`));
    const jump = (d) => () => { const x = files.find(it => it.dir === d); if (x) { state.selectedFile = x.path; state.selectedDir = d; renderAll(); } };
    for (const d of outs) {
      const cyc = cycleSet.has(selected.dir + "->" + d);
      const ch = el("button", { class: `dep-chip${cyc ? " rev" : ""}` }, `${cyc ? "✕ cycle -> " : "-> "}${d}`);
      ch.addEventListener("click", jump(d)); wrap.append(ch);
    }
    for (const d of ins) { const ch = el("button", { class: "dep-chip" }, `<- ${d}`); ch.addEventListener("click", jump(d)); wrap.append(ch); }
    depSec.append(wrap); body.append(depSec);
  }

  const cmdSec = el("div"), scopeTarget = selected.dir === "." ? selected.path : `${selected.dir}/**`;
  const cmdStr = `tea-guard check --all --scope "${scopeTarget}" --format agent`;
  const cmdCard = el("div", { class: "cmd-card" }), copyBtn = el("button", { class: "copy-btn" }, "Copy");
  cmdSec.append(el("h3", { class: "sec-label" }, "Scoped Check Command"));
  copyBtn.addEventListener("click", () => {
    if (navigator.clipboard) navigator.clipboard.writeText(cmdStr).catch(() => {});
    copyBtn.textContent = "Copied"; setTimeout(() => { copyBtn.textContent = "Copy"; }, 1400);
  });
  cmdCard.append(el("code", { class: "cmd-text" }, cmdStr), copyBtn);
  cmdSec.append(cmdCard); body.append(cmdSec);
}

function renderInspector(files) {
  const insp = document.getElementById("inspector");
  insp.replaceChildren();
  const selected = state.selectedFile ? files.find(f => f.path === state.selectedFile) : null;
  if (selected) { renderFileDetail(insp, files, selected); return; }

  const errFiles = files.filter(f => f.status === "err"), warnFiles = files.filter(f => f.status === "warn");
  const top = el("div", { class: "insp-top" });
  top.append(el("h2", { class: "insp-title" }, "Diagnostic Queue"));
  const input = el("input", { type: "search", class: "search-input", id: "fileSearch", placeholder: "Filter by path (press /)", value: state.search, "aria-label": "Filter files by path" });
  top.append(input);
  const tabs = el("div", { class: "filter-tabs", role: "tablist" });
  for (const [id, lbl] of [["all", `All (${errFiles.length + warnFiles.length})`], ["err", `Errors (${errFiles.length})`], ["warn", `Warn (${warnFiles.length})`]]) {
    const b = el("button", { class: "tab-chip num", role: "tab", "aria-selected": String(state.queueTab === id) }, lbl);
    b.addEventListener("click", () => { state.queueTab = id; renderInspector(files); });
    tabs.append(b);
  }
  top.append(tabs); insp.append(top);
  const body = el("div", { class: "insp-body" });
  input.addEventListener("input", (e) => { state.search = e.target.value; renderCanvas(files); renderQueue(files, body); });
  renderQueue(files, body);
  insp.append(body);
}

function filterQueueItems(files, query) {
  let items = query ? files.filter(f => f.path.toLowerCase().includes(query)) : files.filter(f => f.status !== "ok");
  if (!query && state.queueTab !== "all") items = items.filter(f => f.status === state.queueTab);
  const rank = (f) => (f.status === "err" ? 0 : f.status === "warn" ? 1 : 2);
  items.sort((a, b) => rank(a) - rank(b) || b.temp - a.temp);
  return items;
}

function buildQueueRow(f) {
  const row = el("button", { class: `queue-row ${f.status}` }), head = el("div", { class: "queue-row-head" });
  const icon = f.status === "err" ? "✕" : f.status === "warn" ? "!" : "✓";
  head.append(el("span", { class: "queue-path" }, f.path), el("span", { class: `sev-badge ${f.status}` }, `${icon} ${f.temp.toFixed(1)}°C`));
  const primary = f.errors[0] || f.warns[0];
  const reason = primary ? primary.msg : `Healthy (${f.loc}/${limits.max_file_lines} LOC, ${f.touches} touches)`;
  const meta = el("div", { class: "queue-meta" });
  meta.append(el("span", {}, f.layer ? `${f.layer.id} ${f.layer.name}` : f.dir), el("span", {}, summarizeRules([...f.errors, ...f.warns]) || "healthy"));
  row.append(head, el("div", { class: "queue-reason" }, reason), meta);
  row.addEventListener("click", () => { state.selectedFile = f.path; state.selectedDir = f.dir; renderAll(); });
  return row;
}

function renderQueue(files, body) {
  body.replaceChildren();
  const q = state.search.trim().toLowerCase();
  const items = filterQueueItems(files, q);
  if (!items.length) {
    body.append(el("div", { class: "empty-state" }, q ? `No files matching "${state.search}".` : "No issues in this category."));
    return;
  }
  const list = el("div", { class: "queue-list" });
  for (const f of items) list.append(buildQueueRow(f));
  body.append(list);
}

function renderAll() {
  document.querySelectorAll("[data-layout]").forEach(b => b.setAttribute("aria-pressed", String(b.dataset.layout === state.layout)));
  document.querySelectorAll("[data-mode]").forEach(b => b.setAttribute("aria-selected", String(b.dataset.mode === state.mode)));
  document.getElementById("focusToggle").setAttribute("aria-pressed", String(state.focusIssues));
  document.getElementById("allFilesToggle").setAttribute("aria-pressed", String(state.includeAll));
  const files = visibleFiles();
  renderVerdict(files);
  renderCanvas(files);
  renderInspector(files);
}

const scopeSuffix = (DATA.scope && DATA.scope.length) ? ` [scope: ${DATA.scope.join(", ")}]` : "";
document.getElementById("repoTitle").textContent = `${DATA.repo_name || "repository"}${scopeSuffix}`;
if (!hasDeclaredLayers) document.getElementById("btnLayers").disabled = true;
if (!hasNonSource) document.getElementById("allFilesToggle").style.display = "none";

document.querySelectorAll("[data-layout]").forEach(b => b.addEventListener("click", () => { if (!b.disabled) { state.layout = b.dataset.layout; renderAll(); } }));
document.querySelectorAll("[data-mode]").forEach(b => b.addEventListener("click", () => { state.mode = b.dataset.mode; renderAll(); }));
document.getElementById("focusToggle").addEventListener("click", () => { state.focusIssues = !state.focusIssues; renderAll(); });
document.getElementById("allFilesToggle").addEventListener("click", () => { state.includeAll = !state.includeAll; state.selectedFile = null; state.selectedDir = null; renderAll(); });
document.getElementById("themeToggle").addEventListener("click", (e) => {
  const next = isLight() ? "dark" : "light";
  document.documentElement.setAttribute("data-theme", next);
  e.currentTarget.textContent = next === "light" ? "Dark" : "Light";
  renderAll();
});
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && (state.selectedFile || state.search)) { state.selectedFile = null; state.selectedDir = null; state.search = ""; renderAll(); }
  else if (e.key === "/" && document.activeElement?.tagName !== "INPUT") { const inp = document.getElementById("fileSearch"); if (inp) { e.preventDefault(); inp.focus(); } }
});
let rt; window.addEventListener("resize", () => { clearTimeout(rt); rt = setTimeout(renderAll, 100); });
renderAll();
