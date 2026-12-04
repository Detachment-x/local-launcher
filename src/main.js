// Frontend for the launcher skeleton. Talks to Rust only through
// window.__TAURI__.core.invoke. No network requests are made here.
const { invoke } = window.__TAURI__.core;

const input = document.getElementById("query");
const resultsEl = document.getElementById("results");
const statusEl = document.getElementById("status");
const modeMark = document.getElementById("mode-mark");
const calcEl = document.getElementById("calc");
const calcDisplay = document.getElementById("calc-display");
const calcKeys = document.getElementById("calc-keys");

let rows = [];
let selected = 0;
let state = null;
let searchMode = "local"; // toggled with Tab; initial value comes from state.config.default_search
let debounce = null;
let composing = false;

// Graphical calculator state (shown when the input is exactly "=").
let calcExpr = "";
let calcAns = null;
let calcError = false;
let calcJustEvaluated = false;

function updateModeMark() {
  modeMark.hidden = searchMode !== "web";
}

// Window height follows the search bar spec: 180 collapsed, plus one
// 52px row per visible result (max 9 rows, max height 648). The
// calculator panel measures its own height instead.
async function syncWindowHeight() {
  let height = 180;
  if (!calcEl.hidden) {
    height = Math.min(648, 180 + calcEl.offsetHeight);
  } else if (rows.length) {
    height = 180 + Math.min(rows.length, 9) * 52;
  }
  try {
    await invoke("set_window_height", { height });
  } catch (_) {
    // Parent adds this command later; ignore until then.
  }
}

async function refreshState() {
  state = await invoke("get_state");
  document.getElementById("cfg-hotkey").value = state.config.hotkey;
  document.getElementById("cfg-max-results").value = state.config.max_results;
  document.getElementById("cfg-hide-on-blur").checked = state.config.hide_on_blur;
  document.getElementById("cfg-autostart").checked = state.config.autostart;
  document.getElementById("cfg-show-tray").checked = state.config.show_tray;
  document.getElementById("cfg-default-search").value = state.config.default_search;
  document.getElementById("cfg-everything-ipc").checked = state.config.everything_ipc !== false;
  document.getElementById("cfg-walk-fallback").checked = !!state.config.walk_fallback_enabled;
  document.getElementById("cfg-walk-roots").value = (state.config.walk_roots || []).join("; ");
  document.getElementById("autostart-state").textContent = state.autostart_registered
    ? "开机启动：已在系统注册（Windows Run 键）"
    : "开机启动：未注册";
  searchMode = state.config.default_search || "local";
  updateModeMark();
  const bs = state.backend_status;
  document.getElementById("backend-status").textContent =
    bs.state === "ready" ? `后端就绪：${bs.backend}` : bs.message;
  const list = document.getElementById("plugin-list");
  list.innerHTML = "";
  for (const p of state.plugins) {
    const li = document.createElement("li");
    const label = document.createElement("label");
    const box = document.createElement("input");
    box.type = "checkbox";
    box.checked = p.enabled;
    box.addEventListener("change", async () => {
      await invoke("set_plugin_enabled", { id: p.id, enabled: box.checked });
      await refreshState();
    });
    label.append(box, ` ${p.name}（${p.id}，触发词：${p.triggers.join(", ")}）${p.network ? " [需联网]" : ""}`);
    li.append(label);
    list.append(li);
  }
  if (state.conflicts && state.conflicts.length) {
    statusEl.textContent = "触发词冲突：" + state.conflicts
      .map((c) => `${c.trigger}（${c.first} vs ${c.second}）`).join("；");
  }
}

function renderRows() {
  resultsEl.innerHTML = "";
  rows.forEach((row, i) => {
    const li = document.createElement("li");
    if (i === selected) li.className = "selected";
    const icon = document.createElement("div");
    icon.className = "row-icon";
    if (typeof row.icon === "string" && row.icon.startsWith("data:")) {
      const img = document.createElement("img");
      img.src = row.icon;
      img.alt = "";
      icon.append(img);
    }
    // No icon: the 32px box stays blank. No character or emoji placeholder.
    const text = document.createElement("div");
    text.className = "row-text";
    const title = document.createElement("div");
    title.className = "title";
    title.textContent = row.title;
    text.append(title);
    if (row.subtitle) {
      const sub = document.createElement("div");
      sub.className = "subtitle";
      sub.textContent = row.subtitle;
      text.append(sub);
    }
    li.append(icon, text);
    li.addEventListener("click", () => { selected = i; renderRows(); runSelected(); });
    resultsEl.append(li);
  });
  syncWindowHeight();
}

function showSettings() {
  refreshState().then(() => {
    document.getElementById("search-view").hidden = true;
    document.getElementById("settings-view").hidden = false;
    // Settings need a tall window; the search bar is only 180 high.
    invoke("set_window_height", { height: 700 }).catch(() => {});
  });
}

function showSearch() {
  document.getElementById("settings-view").hidden = true;
  document.getElementById("search-view").hidden = false;
  input.focus();
  syncWindowHeight();
}

// Enter does NOT hide the window (blur hides it). Only a completed
// copy action hides; open_settings switches to the settings view.
async function runAction(action) {
  if (!action || action.type === "no_action") return;
  if (action.type === "open_settings") {
    showSettings();
    return;
  }
  if (action.type === "copy_text") {
    try {
      await navigator.clipboard.writeText(action.text);
      await invoke("hide_window");
    } catch (_) {
      // Copy failed: leave the window open so the user can retry.
    }
    return;
  }
  await invoke("perform_action", { action });
}

async function runSelected() {
  const row = rows[selected];
  if (!row) return;
  if (row.kind === "plugin-entry") {
    // Fill the plugin's trigger word into the input and query again.
    // Trigger word is in the subtitle, e.g. "触发词：calc".
    const m = /触发词[:：]\s*([A-Za-z0-9_.-]+)/.exec(row.subtitle || "");
    if (m) {
      input.value = m[1];
      await doQuery();
      input.focus();
      return;
    }
  }
  await runAction(row.action);
}

// Ctrl+Enter: open the highlighted row's containing folder. The local
// row's subtitle is its path; rows without a path are ignored.
async function openContainingFolder() {
  const row = rows[selected];
  if (!row || !row.subtitle) return;
  try {
    await invoke("perform_action", {
      action: { type: "open_containing_folder", path: row.subtitle },
    });
  } catch (_) {
    // Ignore: opening the folder must not break the search flow.
  }
}

async function doQuery() {
  const text = input.value;
  if (text.trim() === "=") {
    showCalculator();
    return;
  }
  hideCalculator();
  if (!text.trim()) {
    rows = [];
    selected = 0;
    renderRows();
    return;
  }
  // TEMPORARY diagnostic: "__dbg <q>" dumps raw local-search hits.
  if (text.startsWith("__dbg ")) {
    try {
      const dbg = await invoke("debug_local_search", { query: text.slice(6) });
      const header = `ipc=${dbg.ipc_present} cli=${dbg.cli_available} walk=${dbg.walk_available} err=${dbg.error || ""}`;
      rows = [{ title: header, subtitle: "", icon: "", kind: "single", action: { type: "no_action" }, secondary_actions: [] }]
        .concat((dbg.hits || []).map((h) => ({
          title: h.name,
          subtitle: h.path,
          icon: "",
          kind: h.is_dir ? "single" : "double",
          action: { type: "no_action" },
          secondary_actions: [],
        })));
      selected = 0;
      renderRows();
    } catch (e) {
      rows = [{ title: "dbg error: " + e, subtitle: "", icon: "", kind: "single", action: { type: "no_action" }, secondary_actions: [] }];
      selected = 0;
      renderRows();
    }
    return;
  }
  const res = await invoke("query", { input: text, mode: searchMode });
  if (res.kind === "rows") {
    rows = res.rows;
    selected = 0;
    renderRows();
  } else if (res.kind === "action") {
    await runAction(res.action);
  }
}

// ---- Graphical calculator (dark panel, shown for input "=") ----

const CALC_BUTTONS = [
  { label: "x²", token: "^2" },
  { label: "xʸ", token: "^" },
  { label: "√", token: "sqrt(" },
  { label: "ⁿ√", token: "^(1/" },
  { label: "ln", token: "ln(" },
  { label: "log", token: "log10(" },
  { label: "!", token: "!" },
  { label: "C", action: "clear" },
  { label: "sin", token: "sin(" },
  { label: "cos", token: "cos(" },
  { label: "tan", token: "tan(" },
  { label: "Ans", action: "ans" },
  { label: "Rand", action: "rand" },
  { label: "e", action: "const-e" },
  { label: "π", action: "const-pi" },
  { label: "⌫", action: "back" },
  { label: "7", token: "7" },
  { label: "8", token: "8" },
  { label: "9", token: "9" },
  { label: "÷", token: "/" },
  { label: "(", token: "(" },
  { label: ")", token: ")" },
  { label: "%", token: "%" },
  { label: "±", action: "sign" },
  { label: "4", token: "4" },
  { label: "5", token: "5" },
  { label: "6", token: "6" },
  { label: "×", token: "*" },
  { label: "1", token: "1" },
  { label: "2", token: "2" },
  { label: "3", token: "3" },
  { label: "−", token: "-" },
  { label: "0", token: "0" },
  { label: ".", token: "." },
  { label: "=", action: "equals" },
  { label: "+", token: "+" },
];

for (const b of CALC_BUTTONS) {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "calc-key";
  if (b.label === "=") btn.classList.add("calc-eq");
  if (["÷", "×", "−", "+"].includes(b.label)) btn.classList.add("calc-op");
  btn.textContent = b.label;
  btn.addEventListener("click", () => onCalcKey(b));
  calcKeys.append(btn);
}

function calcSetDisplay(text) {
  calcDisplay.textContent = text;
}

function appendCalcToken(token) {
  if (calcError) {
    calcExpr = "";
    calcError = false;
  }
  if (calcJustEvaluated) {
    // After "=", a new value starts a fresh expression; an operator chains.
    if (/^[0-9.(a-z]/.test(token)) calcExpr = "";
    calcJustEvaluated = false;
  }
  const last = calcExpr.slice(-1);
  if (/^[0-9]$/.test(token)) {
    if (last === ")" || last === "!" || last === "%") calcExpr += "*";
    calcExpr += token;
  } else if (token === ".") {
    calcExpr += token;
  } else if (token === "(" || /^[a-z]/.test(token)) {
    // Value-starting token: implicit multiplication after a value.
    if (/[0-9.)!%]/.test(last)) calcExpr += "*";
    calcExpr += token;
  } else {
    calcExpr += token;
  }
  calcSetDisplay(calcExpr);
}

function appendCalcValue(text) {
  if (calcError) {
    calcExpr = "";
    calcError = false;
  }
  if (calcJustEvaluated) {
    calcExpr = "";
    calcJustEvaluated = false;
  }
  const last = calcExpr.slice(-1);
  if (/[0-9.)!%]/.test(last)) calcExpr += "*";
  calcExpr += text;
  calcSetDisplay(calcExpr);
}

function onCalcKey(b) {
  if (b.action === "clear") {
    calcExpr = "";
    calcError = false;
    calcJustEvaluated = false;
    calcSetDisplay("0");
    return;
  }
  if (b.action === "back") {
    calcExpr = calcExpr.slice(0, -1);
    calcSetDisplay(calcExpr || "0");
    return;
  }
  if (b.action === "equals") {
    evalCalc();
    return;
  }
  if (b.action === "sign") {
    if (calcExpr.startsWith("-")) calcExpr = calcExpr.slice(1);
    else calcExpr = "-" + calcExpr;
    calcSetDisplay(calcExpr || "0");
    return;
  }
  if (b.action === "ans") {
    if (calcAns !== null && calcAns !== undefined) appendCalcValue(String(calcAns));
    return;
  }
  if (b.action === "rand") {
    appendCalcValue(String(Math.random()));
    return;
  }
  if (b.action === "const-e") {
    appendCalcValue(String(Math.E));
    return;
  }
  if (b.action === "const-pi") {
    appendCalcValue(String(Math.PI));
    return;
  }
  appendCalcToken(b.token);
}

async function evalCalc() {
  if (!calcExpr.trim()) return;
  let expr = calcExpr;
  // Auto-close parens left open by √ / sin / ⁿ√ etc.
  const open = (expr.match(/\(/g) || []).length - (expr.match(/\)/g) || []).length;
  if (open > 0) expr += ")".repeat(open);
  try {
    const res = await invoke("eval_calc", { expr });
    const value = (typeof res === "object" && res !== null)
      ? (res.result !== undefined ? res.result : (res.value !== undefined ? res.value : res))
      : res;
    calcAns = value;
    calcExpr = String(value);
    calcError = false;
    calcJustEvaluated = true;
    calcSetDisplay(calcExpr);
  } catch (_) {
    calcError = true;
    calcJustEvaluated = false;
    calcExpr = "";
    calcSetDisplay("算式错误");
  }
}

function showCalculator() {
  rows = [];
  resultsEl.innerHTML = "";
  resultsEl.hidden = true;
  calcExpr = "";
  calcError = false;
  calcJustEvaluated = false;
  calcSetDisplay("0");
  calcEl.hidden = false;
  syncWindowHeight();
}

function hideCalculator() {
  if (calcEl.hidden) return;
  calcEl.hidden = true;
  resultsEl.hidden = false;
  syncWindowHeight();
}

// ---- Input handling (IME-aware) ----

input.addEventListener("input", () => {
  if (composing) return;
  clearTimeout(debounce);
  debounce = setTimeout(doQuery, 150);
});

input.addEventListener("compositionstart", () => {
  composing = true;
  clearTimeout(debounce);
});

input.addEventListener("compositionend", () => {
  composing = false;
  clearTimeout(debounce);
  doQuery();
});

input.addEventListener("keydown", async (e) => {
  // Let the IME own this keystroke.
  if (e.isComposing || e.keyCode === 229) return;
  if (e.key === "ArrowDown") {
    e.preventDefault();
    if (rows.length) { selected = Math.min(selected + 1, rows.length - 1); renderRows(); }
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    if (rows.length) { selected = Math.max(selected - 1, 0); renderRows(); }
  } else if (e.key === "Enter") {
    e.preventDefault();
    if (e.ctrlKey) {
      await openContainingFolder();
    } else if (!calcEl.hidden) {
      await evalCalc();
    } else {
      await runSelected();
    }
  } else if (e.key === "Escape") {
    if (!calcEl.hidden) hideCalculator();
    await invoke("hide_window");
  } else if (e.key === "Tab") {
    e.preventDefault();
    searchMode = searchMode === "local" ? "web" : "local";
    updateModeMark();
    try {
      await invoke("set_default_search", { mode: searchMode });
    } catch (_) {
      // Parent adds this command later; the toggle still works for now.
    }
    await doQuery();
  }
});

// Esc while a calculator key has focus (input keydown never fires then).
document.addEventListener("keydown", async (e) => {
  if (e.key !== "Escape") return;
  if (document.getElementById("search-view").hidden) return;
  if (calcEl.hidden) return;
  hideCalculator();
  await invoke("hide_window");
});

// ---- Settings view (all controls kept; no in-page settings button) ----

document.getElementById("back-btn").addEventListener("click", showSearch);

async function saveSettings() {
  const cfg = {
    hotkey: document.getElementById("cfg-hotkey").value,
    max_results: parseInt(document.getElementById("cfg-max-results").value, 10) || 30,
    hide_on_blur: document.getElementById("cfg-hide-on-blur").checked,
    autostart: document.getElementById("cfg-autostart").checked,
    show_tray: document.getElementById("cfg-show-tray").checked,
    default_search: document.getElementById("cfg-default-search").value,
    remember_last_query: state ? state.config.remember_last_query : false,
    everything_ipc: document.getElementById("cfg-everything-ipc").checked,
    walk_fallback_enabled: document.getElementById("cfg-walk-fallback").checked,
    walk_roots: document.getElementById("cfg-walk-roots").value.split(/[;,]/).map((s) => s.trim()).filter(Boolean),
    double_ctrl_enabled: state ? state.config.double_ctrl_enabled !== false : true,
    double_ctrl_interval_ms: state ? (state.config.double_ctrl_interval_ms || 500) : 500,
  };
  await invoke("set_config", { config: cfg });
  await refreshState();
}
for (const id of ["cfg-hotkey", "cfg-max-results", "cfg-hide-on-blur", "cfg-autostart", "cfg-show-tray", "cfg-default-search", "cfg-everything-ipc", "cfg-walk-fallback", "cfg-walk-roots"]) {
  document.getElementById(id).addEventListener("change", saveSettings);
}

document.getElementById("export-btn").addEventListener("click", async () => {
  const bundle = await invoke("export_config");
  const blob = new Blob([bundle], { type: "application/json" });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = "launcher-config.json";
  a.click();
});
document.getElementById("import-file").addEventListener("change", async (e) => {
  const file = e.target.files[0];
  if (!file) return;
  const text = await file.text();
  try {
    await invoke("import_config", { bundle: text });
    statusEl.textContent = "配置已导入";
    await refreshState();
  } catch (err) {
    statusEl.textContent = "导入失败：" + err;
  }
});

// Tray menu "Settings" asks the shell to open the settings view.
if (window.__TAURI__ && window.__TAURI__.event) {
  window.__TAURI__.event.listen("open-settings", () => {
    showSettings();
  });
}

refreshState().then(() => {
  input.focus();
  syncWindowHeight();
});
