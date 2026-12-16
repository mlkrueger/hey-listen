"use strict";

// ---- helpers ---------------------------------------------------------------

const $ = (sel) => document.querySelector(sel);
const fmt = new Intl.NumberFormat();

function h(tag, attrs = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (v !== false && v != null) el.setAttribute(k, v === true ? "" : v);
  }
  for (const c of children.flat()) if (c != null) el.append(c);
  return el;
}

function svg(tag, attrs = {}) {
  const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  return el;
}

async function api(path, opts = {}) {
  const res = await fetch(path, {
    ...opts,
    headers: opts.body ? { "Content-Type": "application/json" } : {},
    body: opts.body ? JSON.stringify(opts.body) : undefined,
  });
  if (!res.ok) {
    const detail = await res.json().then((j) => j.detail).catch(() => res.statusText);
    throw new Error(typeof detail === "string" ? detail : JSON.stringify(detail));
  }
  return res.json();
}

function relTime(iso) {
  const d = new Date(iso);
  const today = new Date();
  const time = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  if (d.toDateString() === today.toDateString()) return time;
  const yest = new Date(today);
  yest.setDate(today.getDate() - 1);
  if (d.toDateString() === yest.toDateString()) return `Yesterday ${time}`;
  return d.toLocaleDateString([], { month: "short", day: "numeric" }) + ` ${time}`;
}

const shortDate = (iso) =>
  new Date(iso + "T00:00").toLocaleDateString([], { month: "short", day: "numeric" });

// ---- routing ---------------------------------------------------------------

const pages = ["home", "history", "dictionary", "settings"];
const loaders = {};

function route() {
  const page = pages.includes(location.hash.slice(1)) ? location.hash.slice(1) : "home";
  for (const p of pages) $(`#page-${p}`).hidden = p !== page;
  document.querySelectorAll("nav a").forEach((a) =>
    a.classList.toggle("active", a.dataset.page === page));
  loaders[page]?.();
}
window.addEventListener("hashchange", route);

// ---- status ----------------------------------------------------------------

const STATE_LABELS = {
  idle: "Ready", recording: "Listening…", locked: "Listening (hands-free)",
  processing: "Transcribing…", loading: "Loading model…", offline: "Not running",
};
let lastText = null;
let statusCache = null;

// ---- updates (Linux; the macOS app uses Sparkle) ---------------------------

let checkNote = null; // the result of a "Check for updates" click, shown briefly

function showUpdate(u) {
  const version = $("#version");
  version.hidden = !u;
  if (!u) return;
  version.querySelector(".num").textContent = `v${u.current}`;
  const check = $("#update-check");
  check.textContent = checkNote ?? "Check for updates";
  check.disabled = u.installing;

  const banner = $("#update-banner");
  const err = u.error && !u.error.startsWith("update check failed") ? u.error : null;
  banner.hidden = !u.available && !err;
  banner.querySelector(".msg").textContent = u.installing
    ? `Installing ${u.available}… hey-listen restarts when it is done.`
    : err ?? `hey-listen ${u.available} is available. You have ${u.current}.`;
  const install = $("#update-install");
  install.hidden = !u.available;
  install.disabled = u.installing;
  install.textContent = err ? "Try again" : "Update now";
}

$("#update-check").addEventListener("click", async (e) => {
  e.target.disabled = true;
  try {
    const u = await api("/api/update/check", { method: "POST", body: {} });
    checkNote = u.available ? null : "Up to date";
  } catch (err) {
    checkNote = "Check failed";
    console.error(err);
  }
  e.target.disabled = false;
  setTimeout(() => (checkNote = null), 4000);
  pollStatus();
});

$("#update-install").addEventListener("click", async (e) => {
  e.target.disabled = true;
  try {
    await api("/api/update/install", { method: "POST", body: {} });
  } catch (err) {
    $("#update-banner .msg").textContent = err.message;
    e.target.disabled = false;
  }
  pollStatus();
});

async function pollStatus() {
  let s;
  try {
    s = await api("/api/status");
  } catch {
    s = { state: "offline" };
  }
  statusCache = s;
  const el = $("#status");
  el.dataset.state = s.state;
  el.querySelector(".label").textContent = STATE_LABELS[s.state] ?? s.state;

  if (s.hotkey) {
    const key = s.hotkey.replace(/^KEY_/, "").replace("RIGHT", "Right ").replace("LEFT", "Left ");
    $("#hint").textContent = `Hold ${key.toLowerCase().replace(/\b\w/g, (c) => c.toUpperCase())} to dictate. Double-tap for hands-free.`;
  }
  const banner = $("#error-banner");
  banner.hidden = !s.last_error;
  banner.textContent = s.last_error ?? "";
  showUpdate(s.update);
  updateCleanup();

  if (s.last_text !== undefined && s.last_text !== lastText) {
    const first = lastText === null;
    lastText = s.last_text;
    if (!first) refreshData();
  }
}

function refreshData() {
  if (!$("#page-home").hidden) loaders.home();
  if (!$("#page-history").hidden) loaders.history();
}

// ---- home ------------------------------------------------------------------

function tile(label, value, unit) {
  return h("div", { class: "tile" },
    h("div", { class: "k" }, label),
    h("div", { class: "v" }, value, unit ? h("small", {}, unit) : null));
}

function fmtMinutes(m) {
  if (m < 1) return [String(Math.round(m * 60)), "sec"];
  if (m < 60) return [m.toFixed(m < 10 ? 1 : 0), "min"];
  return [(m / 60).toFixed(1), "hr"];
}

let chartData = [];

loaders.home = async () => {
  const [stats, hist] = await Promise.all([api("/api/stats?days=30"), api("/api/history?limit=5")]);
  const saved = fmtMinutes(stats.minutes_saved);
  $("#tiles").replaceChildren(
    tile("Words this week", fmt.format(stats.words_7d)),
    tile("Total words", fmt.format(stats.total_words)),
    tile("Average speed", stats.avg_wpm ? fmt.format(Math.round(stats.avg_wpm)) : "–", "wpm"),
    tile("Time saved", saved[0], saved[1]),
    tile("Day streak", fmt.format(stats.streak_days), stats.streak_days === 1 ? "day" : "days"),
  );
  $("#tiles").children[3].title = "Estimated: typing these words at 40 wpm, minus the time spent speaking";
  chartData = stats.daily;
  renderChart();
  renderChartTable();
  renderEntries($("#recent"), hist.entries, { compact: true });
};

function niceMax(v) {
  if (v <= 0) return 10;
  const p = 10 ** Math.floor(Math.log10(v));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * p >= v) return m * p;
  return 10 * p;
}

function barPath(x, y, w, hgt, r) {
  // rounded data-end (top), square at the baseline
  r = Math.min(r, w / 2, hgt);
  return `M${x},${y + hgt}V${y + r}Q${x},${y} ${x + r},${y}H${x + w - r}Q${x + w},${y} ${x + w},${y + r}V${y + hgt}Z`;
}

function renderChart() {
  const box = $("#chart");
  const W = box.clientWidth || 600;
  const H = box.clientHeight || 180;
  const pad = { top: 8, right: 4, bottom: 22, left: 36 };
  const iw = W - pad.left - pad.right;
  const ih = H - pad.top - pad.bottom;
  const max = niceMax(Math.max(...chartData.map((d) => d.words), 0));
  const n = chartData.length;
  const step = iw / n;
  const gap = Math.max(2, step * 0.3);
  const bw = Math.max(1, step - gap);
  const yOf = (v) => pad.top + ih - (v / max) * ih;

  const s = svg("svg", { viewBox: `0 0 ${W} ${H}`, role: "img",
    "aria-label": `Words dictated per day over the last ${n} days` });

  for (const t of [0, max / 2, max]) {
    const y = yOf(t);
    s.append(svg("line", { class: "gridline", x1: pad.left, x2: W - pad.right, y1: y, y2: y }));
    const lbl = svg("text", { class: "axis-label", x: pad.left - 8, y: y + 4, "text-anchor": "end" });
    lbl.textContent = fmt.format(t);
    s.append(lbl);
  }
  for (const i of [0, Math.floor(n / 2), n - 1]) {
    const lbl = svg("text", { class: "axis-label", x: pad.left + i * step + step / 2, y: H - 4,
      "text-anchor": i === 0 ? "start" : i === n - 1 ? "end" : "middle" });
    lbl.textContent = i === n - 1 ? "Today" : shortDate(chartData[i].date);
    s.append(lbl);
  }

  const bars = [];
  chartData.forEach((d, i) => {
    const x = pad.left + i * step + gap / 2;
    if (d.words > 0) {
      const y = yOf(d.words);
      const bar = svg("path", { class: "bar", d: barPath(x, y, bw, pad.top + ih - y, 4) });
      bars[i] = bar;
      s.append(bar);
    }
  });
  // hit targets: the full column, wider than the bar
  chartData.forEach((d, i) => {
    const hit = svg("rect", { class: "hit", x: pad.left + i * step, y: pad.top, width: step, height: ih });
    hit.addEventListener("mouseenter", (e) => showTip(e, d, bars, i));
    hit.addEventListener("mousemove", (e) => moveTip(e));
    hit.addEventListener("mouseleave", () => hideTip(bars));
    s.append(hit);
  });
  box.replaceChildren(s);
}

function showTip(e, d, bars, i) {
  bars.forEach((b, j) => b && b.classList.toggle("dim", j !== i));
  const tip = $("#tooltip");
  tip.replaceChildren(
    h("div", {}, new Date(d.date + "T00:00").toLocaleDateString([], { weekday: "short", month: "short", day: "numeric" })),
    h("div", {}, h("b", {}, fmt.format(d.words)), " words · ", fmt.format(d.dictations),
      d.dictations === 1 ? " dictation" : " dictations"));
  tip.hidden = false;
  moveTip(e);
}
function moveTip(e) {
  const tip = $("#tooltip");
  tip.style.left = `${e.clientX}px`;
  tip.style.top = `${e.clientY}px`;
}
function hideTip(bars) {
  bars.forEach((b) => b && b.classList.remove("dim"));
  $("#tooltip").hidden = true;
}

function renderChartTable() {
  const rows = [...chartData].reverse().map((d) =>
    h("tr", {}, h("td", {}, shortDate(d.date)), h("td", {}, fmt.format(d.words)), h("td", {}, fmt.format(d.dictations))));
  $("#chart-table").replaceChildren(
    h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "Day"), h("th", {}, "Words"), h("th", {}, "Dictations"))),
      h("tbody", {}, rows)));
}

$("#chart-toggle").addEventListener("click", (e) => {
  const showTable = $("#chart-table").hidden;
  $("#chart-table").hidden = !showTable;
  $("#chart").hidden = showTable;
  e.target.textContent = showTable ? "View as chart" : "View as table";
  e.target.setAttribute("aria-pressed", String(showTable));
});
new ResizeObserver(() => chartData.length && renderChart()).observe($("#chart"));

// ---- entries (home + history) ----------------------------------------------

function renderEntries(list, entries, { compact = false } = {}) {
  if (!entries.length) {
    list.replaceChildren(h("li", { class: "empty" }, "No dictations yet. Hold the hotkey and start talking."));
    return;
  }
  list.replaceChildren(...entries.map((e) => entryRow(e, compact)));
}

function entryRow(e, compact) {
  const copyBtn = h("button", { class: "icon", type: "button", onclick: async () => {
    await navigator.clipboard.writeText(e.text);
    copyBtn.textContent = "Copied";
    setTimeout(() => (copyBtn.textContent = "Copy"), 1200);
  } }, "Copy");
  const actions = h("div", { class: "actions" }, copyBtn,
    compact ? null : h("button", { class: "icon danger", type: "button", onclick: async () => {
      if (!confirm("Delete this dictation from history?")) return;
      await api(`/api/history/${e.id}`, { method: "DELETE" });
      loaders.history();
    } }, "Delete"));
  return h("li", { class: "entry" },
    h("time", { datetime: e.time }, relTime(e.time)),
    h("div", {},
      h("div", { class: "text" }, e.text),
      // Cleanup changed it: the words as Whisper heard them, one click away.
      e.raw && e.raw !== e.text
        ? h("details", { class: "raw" }, h("summary", {}, "Cleaned up · show original"), h("div", {}, e.raw))
        : null),
    actions);
}

// ---- history ---------------------------------------------------------------

let historyShown = 50;
let searchTimer;

loaders.history = async () => {
  const q = $("#history-search").value.trim();
  const res = await api(`/api/history?limit=${historyShown}&q=${encodeURIComponent(q)}`);
  renderEntries($("#history-list"), res.entries);
  $("#history-count").textContent = q
    ? `${fmt.format(res.total)} matching ${res.total === 1 ? "dictation" : "dictations"}`
    : `${fmt.format(res.total)} ${res.total === 1 ? "dictation" : "dictations"}`;
  $("#history-more").hidden = res.entries.length >= res.total;
};
$("#history-search").addEventListener("input", () => {
  clearTimeout(searchTimer);
  historyShown = 50;
  searchTimer = setTimeout(loaders.history, 150);
});
$("#history-more").addEventListener("click", () => {
  historyShown += 50;
  loaders.history();
});

// ---- dictionary ------------------------------------------------------------

let vocab = [];

function renderVocab() {
  $("#vocab").replaceChildren(...vocab.map((w) => h("li", { class: "chip" }, w,
    h("button", { type: "button", "aria-label": `Remove ${w}`, title: "Remove",
      onclick: () => saveVocab(vocab.filter((x) => x !== w)) }, "×"))));
  $("#vocab-empty").hidden = vocab.length > 0;
}
async function saveVocab(words) {
  vocab = (await api("/api/vocabulary", { method: "PUT", body: { words } })).words;
  renderVocab();
}
loaders.dictionary = async () => {
  vocab = (await api("/api/vocabulary")).words;
  renderVocab();
};
$("#add-word").addEventListener("submit", async (e) => {
  e.preventDefault();
  const input = $("#new-word");
  const words = input.value.split(",").map((w) => w.trim()).filter(Boolean);
  if (!words.length) return;
  await saveVocab([...vocab, ...words]);
  input.value = "";
  input.focus();
});

// ---- settings --------------------------------------------------------------

const form = $("#settings");

loaders.settings = async () => {
  const s = await api("/api/settings");
  for (const [k, v] of Object.entries(s)) {
    const el = form.elements[k];
    if (!el) continue;
    if (el.type === "checkbox") el.checked = v;
    else {
      // A value the list does not offer (a model file of the user's own): keep it.
      if (el.tagName === "SELECT" && ![...el.options].some((o) => o.value === v)) el.add(new Option(v, v));
      el.value = v;
    }
  }
  updateCleanup();
  setTimeout(() => form.classList.add("ready"), 300);
};

function readForm() {
  const out = {};
  for (const el of form.elements) {
    if (!el.name) continue;
    out[el.name] = el.type === "checkbox" ? el.checked : el.type === "number" ? Number(el.value) : el.value.trim();
  }
  return out;
}

let saveTimer;
form.addEventListener("change", () => {
  clearTimeout(saveTimer);
  const state = $("#save-state");
  state.className = "save-state";
  state.textContent = "Saving…";
  saveTimer = setTimeout(async () => {
    try {
      await api("/api/settings", { method: "PUT", body: readForm() });
      state.className = "save-state ok";
      state.textContent = "Saved.";
      await pollStatus();
    } catch (err) {
      state.className = "save-state err";
      state.textContent = `Not saved: ${err.message}`;
    }
  }, 250);
});

// Show the rows of the chosen backend, and why cleanup is not happening, if it is not.
function updateCleanup() {
  const backend = form.elements.cleanup_backend.value;
  for (const row of form.querySelectorAll("[data-backend]")) row.hidden = row.dataset.backend !== backend;
  const note = $("#cleanup-note");
  const problem = form.elements.cleanup_enabled.checked && statusCache?.cleanup_problem;
  note.hidden = !problem;
  if (problem) {
    note.className = "note warn";
    note.textContent = problem;
  }
}
form.addEventListener("change", updateCleanup);

// ---- start -----------------------------------------------------------------

route();
pollStatus();
setInterval(pollStatus, 1000);
setInterval(refreshData, 30000);
