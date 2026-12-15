const DATA = JSON.parse(document.getElementById("thermal-data").textContent);
const SVG_NS = "http://www.w3.org/2000/svg";
const layers = DATA.layers || [];
const outEdges = DATA.dir_edges || {};
const inEdges = buildInEdges(outEdges);
const cycleSet = buildCycleSet(DATA.dir_cycles || []);
const limits = DATA.size_limits || { max_file_lines: 600, max_func_lines: 80, max_cyclomatic: 15 };
const hasDeclaredLayers = layers.length > 0;
const ALL_FILES = enrichFiles(DATA.files || [], layers, inEdges, outEdges);
const hasNonSource = ALL_FILES.some(f => !f.is_source || f.is_test);

const state = {
  layout: hasDeclaredLayers ? "layers" : "topo",
  mode: "clinical",
  includeAll: !ALL_FILES.some(f => f.is_source && !f.is_test),
  focusIssues: false,
  queueTab: "all",
  search: "",
  selectedFile: null,
  selectedDir: null,
};

function buildInEdges(edges) {
  const rev = {};
  for (const [src, dsts] of Object.entries(edges)) {
    for (const dst of dsts) (rev[dst] ||= []).push(src);
  }
  return rev;
}

function buildCycleSet(cycles) {
  const set = new Set();
  for (const cyc of cycles) {
    for (const a of cyc) for (const b of cyc) if (a !== b) set.add(a + "->" + b);
  }
  return set;
}

function computeFileTemp(f, maxHotspot) {
  const errs = (f.errors || []).length;
  const warns = (f.warns || []).length;
  if (errs > 0) {
    return { status: "err", temp: Math.min(42.0, 39.6 + (errs - 1) * 0.9 + Math.min(0.8, (f.touches || 0) * 0.06)) };
  }
  if (warns > 0) {
    return { status: "warn", temp: Math.min(38.9, 37.5 + (warns - 1) * 0.45 + Math.min(0.5, (f.touches || 0) * 0.04)) };
  }
  return { status: "ok", temp: 36.1 + Math.min(0.9, ((f.touches || 0) * f.loc / maxHotspot) * 0.9) };
}

function arrayMax(iter, init = 0) {
  let maxVal = init;
  for (const v of iter) if (v > maxVal) maxVal = v;
  return maxVal;
}

function enrichFiles(rawFiles, layerList, ins, outs) {
  const maxHotspot = arrayMax(rawFiles.map(f => (f.touches || 0) * Math.max(1, f.loc)), 1);
  return rawFiles.map(f => {
    const { status, temp } = computeFileTemp(f, maxHotspot);
    const primary = (f.errors && f.errors[0]) || (f.warns && f.warns[0]) || null;
    return {
      ...f,
      layer: f.layer_index != null ? layerList[f.layer_index] : null,
      status,
      temp: Number(temp.toFixed(1)),
      primaryTag: primary ? primary.tag : "",
      activityScore: Math.min(1, ((f.touches || 0) * f.loc) / maxHotspot),
      fanIn: (ins[f.dir] || []).length,
      fanOut: (outs[f.dir] || []).length,
    };
  });
}

function el(tag, attrs = {}, text = null) {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === "class") n.className = v; else n.setAttribute(k, v);
  }
  if (text !== null) n.textContent = text;
  return n;
}

function svgEl(tag, attrs = {}, text = null) {
  const n = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, String(v));
  if (text !== null) n.textContent = text;
  return n;
}

function isLight() { return document.documentElement.getAttribute("data-theme") === "light"; }
function lerp(a, b, t) { return Math.round(a + (b - a) * t); }
function rgb(r, g, b) { return { css: `rgb(${r},${g},${b})`, lum: (0.299 * r + 0.587 * g + 0.114 * b) / 255 }; }

function errColor(temp, light) {
  const u = Math.max(0, Math.min(1, (temp - 39.5) / 2.5));
  if (light) return rgb(lerp(244, 190, u), lerp(63, 18, u), lerp(94, 60, u));
  if (u < 0.55) return rgb(lerp(205, 240, u / 0.55), lerp(38, 108, u / 0.55), lerp(56, 36, u / 0.55));
  const k = (u - 0.55) / 0.45;
  return rgb(lerp(240, 254, k), lerp(108, 224, k), lerp(36, 128, k));
}

function cellFill(f) {
  const light = isLight();
  if (state.mode === "activity") {
    const u = Math.pow(f.activityScore, 0.72);
    return light ? rgb(lerp(236, 14, u), lerp(244, 116, u), lerp(252, 144, u))
      : rgb(lerp(15, 22, u), lerp(24, 134, u), lerp(42, 168, u));
  }
  if (f.status === "err") return errColor(f.temp, light);
  if (f.status === "warn") {
    const u = Math.max(0, Math.min(1, (f.temp - 37.3) / 1.6));
    return light ? rgb(lerp(254, 245, u), lerp(235, 178, u), lerp(176, 62, u))
      : rgb(lerp(136, 196, u), lerp(76, 124, u), lerp(22, 26, u));
  }
  const u = Math.max(0, Math.min(1, (f.temp - 36.0) / 1.2));
  return light ? rgb(lerp(232, 204, u), lerp(241, 224, u), lerp(252, 246, u))
    : rgb(lerp(15, 28, u), lerp(24, 46, u), lerp(44, 82, u));
}

function worstAspect(arr, sum, side) {
  const s2 = side * side;
  const sum2 = sum * sum;
  return Math.max(...arr.map(it => Math.max((s2 * it.area) / sum2, sum2 / (s2 * it.area))));
}

function squarify(items, x, y, w, h) {
  const total = items.reduce((s, it) => s + it.value, 0);
  if (!total || w <= 1 || h <= 1) return [];
  const scaled = [...items].sort((a, b) => b.value - a.value).map(it => ({ ...it, area: (it.value / total) * w * h }));
  const rects = [];
  let rx = x, ry = y, rw = w, rh = h, idx = 0;
  while (idx < scaled.length) {
    const side = Math.min(rw, rh);
    const row = [scaled[idx]];
    let sum = scaled[idx++].area;
    while (idx < scaled.length && worstAspect([...row, scaled[idx]], sum + scaled[idx].area, side) <= worstAspect(row, sum, side)) {
      row.push(scaled[idx]);
      sum += scaled[idx++].area;
    }
    if (rw >= rh) {
      const sw = sum / rh;
      let cy = ry;
      for (const it of row) { const ch = it.area / sw; rects.push({ ...it, x: rx, y: cy, w: sw, h: ch }); cy += ch; }
      rx += sw; rw -= sw;
    } else {
      const sh = sum / rw;
      let cx = rx;
      for (const it of row) { const cw = it.area / sh; rects.push({ ...it, x: cx, y: ry, w: cw, h: sh }); cx += cw; }
      ry += sh; rh -= sh;
    }
  }
  return rects;
}

function visibleFiles() {
  return state.includeAll ? ALL_FILES : ALL_FILES.filter(f => f.is_source && !f.is_test);
}

function computeTopoRanks(dirs) {
  const set = new Set(dirs), memo = new Map(), visiting = new Set();
  function rank(d) {
    if (memo.has(d)) return memo.get(d);
    if (visiting.has(d)) return 0;
    visiting.add(d);
    const outs = (outEdges[d] || []).filter(x => set.has(x) && x !== d);
    const r = outs.length ? 1 + Math.max(...outs.map(rank)) : 0;
    visiting.delete(d); memo.set(d, r); return r;
  }
  for (const d of dirs) rank(d);
  return memo;
}

function buildStrata(files) {
  const byDir = new Map();
  for (const f of files) (byDir.get(f.dir) || byDir.set(f.dir, []).get(f.dir)).push(f);
  if (state.layout === "layers" && hasDeclaredLayers) {
    const groups = layers.map(l => ({ id: l.id, name: l.name, dirs: [] }));
    const extra = [];
    for (const [dir, list] of byDir.entries()) {
      const hit = list.find(f => f.layer_index != null);
      if (hit) groups[hit.layer_index].dirs.push({ dir, files: list });
      else extra.push({ dir, files: list });
    }
    const out = groups.filter(g => g.dirs.length > 0);
    if (extra.length) out.unshift({ id: "EXT", name: "other / tests", dirs: extra });
    return out;
  }
  const ranks = computeTopoRanks([...byDir.keys()]);
  const maxR = arrayMax(ranks.values(), 0);
  const byRank = new Map();
  for (const [dir, list] of byDir.entries()) {
    const r = ranks.get(dir) || 0;
    (byRank.get(r) || byRank.set(r, []).get(r)).push({ dir, files: list });
  }
  const strata = [];
  for (let r = maxR; r >= 0; r--) {
    if (byRank.has(r)) strata.push({ id: `D${r}`, name: r === 0 ? "core-leaf" : r === maxR ? "entry-top" : `tier-${r}`, dirs: byRank.get(r) });
  }
  return strata;
}

function shortDirTitle(dir, layerName) {
  let s = dir.replace(/^src\//, "");
  if (layerName && s.startsWith(layerName + "/")) s = s.slice(layerName.length + 1);
  return s || ".";
}

function renderVerdict(files) {
  const main = document.getElementById("verdictMain");
  const stats = document.getElementById("verdictStats");
  main.replaceChildren(); stats.replaceChildren();
  const errCount = files.reduce((s, f) => s + f.errors.length, 0);
  const warnCount = files.reduce((s, f) => s + f.warns.length, 0);
  const errFiles = files.filter(f => f.status === "err").length;
  const warnFiles = files.filter(f => f.status === "warn").length;
  const okFiles = files.filter(f => f.status === "ok").length;
  const peak = files.length ? arrayMax(files.map(f => f.temp), 36.0) : 36.0;
  const overall = errCount > 0 ? "err" : warnCount > 0 ? "warn" : "ok";
  const pill = overall === "err" ? `✕ Blocking Issues (${peak.toFixed(1)}°C)`
    : overall === "warn" ? `! No Blocking Errors (${peak.toFixed(1)}°C)` : `✓ Repository Healthy (${peak.toFixed(1)}°C)`;
  main.append(el("span", { class: `verdict-pill ${overall} num` }, pill));

  const copy = el("div", { class: "verdict-copy" });
  if (overall === "err") copy.append(el("strong", { class: "num" }, `${errCount} errors`), document.createTextNode(` across ${errFiles} files and ${warnCount} warnings. Fix red cells and reverse arrows first.`));
  else if (overall === "warn") copy.append(el("strong", {}, "0 blocking errors"), document.createTextNode(`, ${okFiles}/${files.length} files healthy; ${warnFiles} files have advisory warnings.`));
  else copy.append(el("strong", {}, `All ${files.length} files healthy`), document.createTextNode(" with 0 errors and 0 warnings."));
  if (!DATA.git_available) copy.append(document.createTextNode(" (Git unavailable: churn metrics skipped)"));
  main.append(copy);

  const mk = (k, v, cls) => { const s = el("span", { class: `stat-pair ${cls}` }); s.append(document.createTextNode(k), el("strong", {}, String(v))); return s; };
  stats.append(mk("Errors", errCount, errCount ? "err" : ""), mk("Warnings", warnCount, warnCount ? "warn" : ""), mk("Healthy", okFiles, "ok"));
  renderScaleLegend();
}

function renderScaleLegend() {
  const legend = document.getElementById("scaleLegend");
  legend.replaceChildren();
  if (state.mode === "clinical") {
    for (const [cls, txt] of [["ok", "36.0-37.2°C Healthy"], ["warn", "37.3-38.9°C Advisory Warning"], ["err", "39.0-42.0°C Blocking Error"]]) {
      const it = el("span", { class: "scale-item" });
      it.append(el("i", { class: `scale-swatch ${cls}` }), document.createTextNode(txt));
      legend.append(it);
    }
  } else {
    legend.append(el("span", { class: "scale-item" }, "Activity view: brighter cyan indicates higher Git churn x LOC (informational, not an error)"));
  }
}

function bindCellEvents(cell, f) {
  const tooltip = document.getElementById("tooltip");
  cell.addEventListener("click", (e) => { e.stopPropagation(); state.selectedFile = f.path; state.selectedDir = f.dir; renderAll(); });
  cell.addEventListener("mousemove", (e) => {
    tooltip.replaceChildren();
    tooltip.append(el("div", { class: "tt-path" }, `${f.layer ? f.layer.id + " / " : ""}${f.path}`));
    const vTxt = f.status === "err" ? `✕ Error (${f.temp}°C): ${f.errors[0].msg}`
      : f.status === "warn" ? `! Warning (${f.temp}°C): ${f.warns[0].msg}` : `✓ Healthy (${f.temp}°C): 0 errors, 0 warnings`;
    const vEl = el("div", { class: "tt-verdict" }, vTxt);
    vEl.style.color = f.status === "err" ? "var(--err-fg)" : f.status === "warn" ? "var(--warn-fg)" : "var(--ok-fg)";
    tooltip.append(vEl, el("div", { class: "tt-meta" }, `LOC ${f.loc}/${limits.max_file_lines}, maxFn ${f.max_func_lines}, maxCC ${f.max_cc}, touches ${f.touches}`));
    tooltip.style.display = "block";
    tooltip.style.left = `${Math.max(8, Math.min(window.innerWidth - 332, e.clientX + 14))}px`;
    tooltip.style.top = `${Math.max(8, Math.min(window.innerHeight - 104, e.clientY + 14))}px`;
  });
  cell.addEventListener("mouseleave", () => { tooltip.style.display = "none"; });
}

function fileCellClass(f, isSel, isDim) {
  const parts = ["file-cell"];
  if (state.mode === "clinical" && f.status !== "ok") parts.push(`status-${f.status}`);
  if (isSel) parts.push("selected");
  if (isDim) parts.push("dimmed");
  return parts.join(" ");
}

