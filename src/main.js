// Frontend for the launcher. Talks to Rust only through
// window.__TAURI__.core.invoke. No network requests are made here.
const { invoke } = window.__TAURI__.core;

const input = document.getElementById("query");
const resultsEl = document.getElementById("results");
const statusEl = document.getElementById("status");
const modeMark = document.getElementById("mode-mark");
const inputRow = document.querySelector(".input-row");
const calcEl = document.getElementById("calc");
const calcDisplay = document.getElementById("calc-display");
const calcKeys = document.getElementById("calc-keys");
const gridHint = document.getElementById("grid-hint");
const pinForm = document.getElementById("pin-form");

let rows = [];
let selected = 0;
let state = null;
let gridMode = false;
let searchMode = "web"; // toggled with Tab; initial value comes from state.config.default_search
let debounce = null;
let composing = false;
let activeTab = "features";

// Graphical calculator state (shown when the input is exactly "=").
let calcExpr = "";
let calcAns = null;
let calcError = false;
let calcJustEvaluated = false;

const TABS = [
  { id: "help", label: "使用帮助" },
  { id: "features", label: "功能开关" },
  { id: "general", label: "通用" },
  { id: "chat", label: "聊天传输" },
  { id: "web", label: "网络搜索" },
  { id: "local", label: "本地搜索" },
  { id: "miniapps", label: "小程序" },
  { id: "skin", label: "皮肤" },
];

const MINIAPPS = [
  "小程序", "快捷启动", "截图", "综合导航", "百度网盘解析", "文件夹切换",
  "浏览器收藏", "类型筛选", "计算器", "QQ 联系人", "词典", "火柴记事本",
  "火柴剪贴板", "系统命令", "终端", "快递查询", "二维码生成器", "天气",
];

// Simple inline icons for the highlighted row actions (own drawing).
const SVG_EXTERNAL = '<svg viewBox="0 0 24 24"><path d="M14 3h7v7h-2V6.41l-8.29 8.3-1.42-1.42L17.59 5H14V3zM5 5h6v2H7v10h10v-4h2v6H5V5z"/></svg>';
const SVG_OPEN = '<svg viewBox="0 0 24 24"><path d="M10 4H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-8l-2-2z"/></svg>';
const SVG_FOLDER = '<svg viewBox="0 0 24 24"><path d="M10 4H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-8l-2-2z"/><path d="M16 11l-4 4-4-4h8z"/></svg>';
const SVG_GLOBE = '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" fill="none" stroke="#2563eb" stroke-width="1.6"/><ellipse cx="12" cy="12" rx="4" ry="9" fill="none" stroke="#2563eb" stroke-width="1.6"/><path d="M3.6 12h16.8" stroke="#2563eb" stroke-width="1.4"/></svg>';
const SVG_FILE = '<svg viewBox="0 0 24 24"><path d="M13 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V9l-6-6z" fill="none" stroke="#5f6368" stroke-width="1.6"/><path d="M13 3v6h6" fill="none" stroke="#5f6368" stroke-width="1.6"/></svg>';

function el(id) { return document.getElementById(id); }
function val(id) { return el(id).value; }
function checked(id) { return el(id).checked; }
function setVal(id, v) { el(id).value = v; }
function setChecked(id, v) { el(id).checked = !!v; }
function intVal(id, fallback) { const n = parseInt(val(id), 10); return Number.isFinite(n) ? n : fallback; }
function displayResults() {
  return state && state.config ? (state.config.display_results || 9) : 9;
}

function updateModeMark() {
  modeMark.hidden = searchMode !== "web";
}

// Window hugs the content tightly: 10px padding around a 780px search
// bar, and the height is measured from the real DOM so it always
// follows the number of visible rows (48px each).
const W_PAD = 10, W_BAR = 60, W_GAP = 10, W_ROW = 48;
const W_MIN = W_PAD + W_BAR + W_PAD + W_GAP;            // 90: bar + margins, empty list
const W_MAX = 720;
const W_MAX_ROWS = Math.floor((W_MAX - W_MIN) / W_ROW); // rows that fit above W_MAX
async function syncWindowHeight() {
  const view = document.getElementById("search-view");
  let height = 0;
  if (view && !view.hidden) {
    height = Math.ceil(view.getBoundingClientRect().height);
  }
  if (!height) height = W_MIN;
  height = Math.max(W_MIN, Math.min(W_MAX, height));
  try {
    await invoke("set_window_height", { height });
  } catch (_) {
    // Parent adds this command later; ignore until then.
  }
}

function buildTabs() {
  const nav = el("settings-tabs");
  nav.innerHTML = "";
  for (const t of TABS) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "tab-btn";
    btn.dataset.page = t.id;
    btn.textContent = t.label;
    btn.addEventListener("click", () => activateTab(t.id));
    nav.append(btn);
  }
}

function activateTab(id) {
  activeTab = id;
  for (const b of document.querySelectorAll("#settings-tabs .tab-btn")) {
    b.classList.toggle("active", b.dataset.page === id);
  }
  for (const p of document.querySelectorAll("#settings-pages .page")) {
    p.classList.toggle("active", p.dataset.page === id);
  }
}

async function refreshState() {
  state = await invoke("get_state");
  const c = state.config;
  setVal("cfg-hotkey", c.hotkey);
  setVal("cfg-max-results", c.max_results);
  setVal("cfg-display-results", c.display_results);
  setChecked("cfg-hide-on-blur", c.hide_on_blur);
  setChecked("cfg-autostart", c.autostart);
  setChecked("cfg-show-tray", c.show_tray);
  setVal("cfg-default-search", c.default_search);
  setVal("cfg-settings-keyword", c.settings_keyword);
  setChecked("cfg-quick-switch-at", c.quick_switch_at);
  setChecked("cfg-quick-switch-tab", c.quick_switch_tab);
  setChecked("cfg-quick-launch", c.quick_launch_enabled);
  setChecked("cfg-four-sides", c.four_sides_enabled);
  setChecked("cfg-navigation", c.navigation_enabled);
  setChecked("cfg-chat-enabled", c.chat_enabled);
  setChecked("cfg-chat-switch", c.chat_enabled);
  setVal("cfg-chat-theme-single", c.chat_theme_single);
  setVal("cfg-chat-theme-group", c.chat_theme_group);
  setChecked("cfg-chat-enter-send", c.chat_enter_send);
  setVal("cfg-chat-receive-dir", c.chat_receive_dir);
  setChecked("cfg-chat-video", c.chat_short_video_as_message);
  setChecked("cfg-chat-animation", c.chat_window_animation);
  setChecked("cfg-search-suggestions", c.search_suggestions);
  setVal("cfg-browser", c.browser);
  setChecked("cfg-case-sensitive", c.case_sensitive);
  setVal("cfg-dir-display", c.dir_display);
  setChecked("cfg-ctrl-enter-dir", c.ctrl_enter_opens_dir);
  setChecked("cfg-arrow-dir", c.arrow_keys_navigate_dir);
  setChecked("cfg-ctrl-preview", c.ctrl_preview);
  setVal("cfg-monitor-mode", c.monitor_mode);
  el("autostart-state").textContent = state.autostart_registered
    ? "开机启动：已在系统注册（Windows Run 键）"
    : "开机启动：未注册";
  searchMode = c.default_search || "web";
  updateModeMark();
  renderTriggerTable();
  renderDirMapTable();
  renderFilters();
  renderMiniapps();
  if (state.conflicts && state.conflicts.length) {
    statusEl.textContent = "触发词冲突：" + state.conflicts
      .map((x) => `${x.trigger}（${x.first} vs ${x.second}）`).join("；");
  }
}

async function saveSettings() {
  const c = { ...(state ? state.config : {}) };
  c.hotkey = val("cfg-hotkey");
  c.max_results = intVal("cfg-max-results", 30);
  c.display_results = intVal("cfg-display-results", 9);
  c.hide_on_blur = checked("cfg-hide-on-blur");
  c.autostart = checked("cfg-autostart");
  c.show_tray = checked("cfg-show-tray");
  c.default_search = val("cfg-default-search");
  c.settings_keyword = val("cfg-settings-keyword");
  c.quick_switch_at = checked("cfg-quick-switch-at");
  c.quick_switch_tab = checked("cfg-quick-switch-tab");
  c.quick_launch_enabled = checked("cfg-quick-launch");
  c.four_sides_enabled = checked("cfg-four-sides");
  c.navigation_enabled = checked("cfg-navigation");
  c.chat_enabled = checked("cfg-chat-enabled");
  setChecked("cfg-chat-switch", c.chat_enabled);
  c.chat_theme_single = val("cfg-chat-theme-single");
  c.chat_theme_group = val("cfg-chat-theme-group");
  c.chat_enter_send = checked("cfg-chat-enter-send");
  c.chat_receive_dir = val("cfg-chat-receive-dir");
  c.chat_short_video_as_message = checked("cfg-chat-video");
  c.chat_window_animation = checked("cfg-chat-animation");
  c.search_suggestions = checked("cfg-search-suggestions");
  c.browser = val("cfg-browser");
  c.case_sensitive = checked("cfg-case-sensitive");
  c.dir_display = val("cfg-dir-display");
  c.ctrl_enter_opens_dir = checked("cfg-ctrl-enter-dir");
  c.arrow_keys_navigate_dir = checked("cfg-arrow-dir");
  c.ctrl_preview = checked("cfg-ctrl-preview");
  c.monitor_mode = val("cfg-monitor-mode");
  await invoke("set_config", { config: c });
  await refreshState();
}

// ---- Settings: tabbed pages with tables ---- //

function showSettings(tab) {
  refreshState().then(() => {
    el("search-view").hidden = true;
    el("settings-view").hidden = false;
    activateTab(tab || "features");
    syncSettingsHeight();
  });
}

async function syncSettingsHeight() {
  try {
    await invoke("set_window_height", { height: 700 });
  } catch (_) { /* older shell without the command */ }
}

function showSearch() {
  el("settings-view").hidden = true;
  el("search-view").hidden = false;
  input.focus();
  syncWindowHeight();
}

function renderTriggerTable() {
  const tbody = el("trigger-rows");
  tbody.innerHTML = "";
  const external = new Set(["tb", "wx"]);
  const tableRows = (state.keywords || []).filter((k) => !external.has(k.trigger));
  for (const k of tableRows) {
    tbody.append(triggerRow(k));
  }
  // The trailing empty add row (spec §3.2).
  tbody.append(triggerRow({ trigger: "", name: "", target: "", enabled: true, builtin: false }));
}

function triggerRow(k) {
  const tr = document.createElement("tr");
  tr.className = "data-row";
  tr.dataset.builtin = k.builtin ? "1" : "0";
  const tdE = document.createElement("td");
  const box = document.createElement("input");
  box.type = "checkbox";
  box.className = "t-enabled";
  box.checked = !!k.enabled;
  tdE.append(box);
  const tdT = document.createElement("td");
  const inpT = document.createElement("input");
  inpT.className = "t-trigger";
  inpT.type = "text";
  inpT.value = k.trigger || "";
  inpT.placeholder = "触发词";
  tdT.append(inpT);
  const tdN = document.createElement("td");
  const inpN = document.createElement("input");
  inpN.className = "t-name";
  inpN.type = "text";
  inpN.value = k.name || "";
  inpN.placeholder = "名称";
  tdN.append(inpN);
  const tdU = document.createElement("td");
  const inpU = document.createElement("input");
  inpU.className = "t-url";
  inpU.type = "text";
  inpU.value = k.target || "";
  inpU.placeholder = "网址（%s 代搜索词）";
  tdU.append(inpU);
  const tdD = document.createElement("td");
  tdD.className = "del-cell";
  if (!k.builtin && (k.trigger || k.name || k.target)) {
    const del = document.createElement("button");
    del.type = "button";
    del.className = "del-btn";
    del.title = "删除这一行";
    del.textContent = "✕";
    del.addEventListener("click", () => { tr.remove(); });
    tdD.append(del);
  } else if (!k.trigger && !k.name && !k.target) {
    tdD.textContent = "新增";
  } else {
    tdD.textContent = "内置";
  }
  tr.append(tdE, tdT, tdN, tdU, tdD);
  return tr;
}

function collectTriggerRows() {
  const out = [];
  for (const tr of el("trigger-rows").querySelectorAll("tr.data-row")) {
    const trigger = tr.querySelector(".t-trigger").value.trim();
    const name = tr.querySelector(".t-name").value.trim();
    const target = tr.querySelector(".t-url").value.trim();
    if (!trigger && !name && !target) continue;
    out.push({
      trigger,
      name: name || trigger,
      target,
      type: "url",
      browser: null,
      enabled: tr.querySelector(".t-enabled").checked,
      builtin: tr.dataset.builtin === "1",
    });
  }
  return out;
}

async function saveTriggers() {
  const external = (state.keywords || []).filter((k) => k.trigger === "tb" || k.trigger === "wx");
  const next = external.concat(collectTriggerRows());
  try {
    await invoke("set_keywords", { keywords: next });
    statusEl.textContent = "触发词已保存";
    await refreshState();
  } catch (err) {
    statusEl.textContent = "保存失败：" + err;
  }
}

function renderDirMapTable() {
  const tbody = el("dir-map-rows");
  tbody.innerHTML = "";
  for (const fixed of [
    { kw: "/", target: "我的电脑" },
    { kw: "~", target: "用户目录" },
  ]) {
    const tr = document.createElement("tr");
    tr.dataset.fixed = "1";
    const td1 = document.createElement("td");
    const i1 = document.createElement("input");
    i1.type = "text";
    i1.value = fixed.kw;
    i1.readOnly = true;
    td1.append(i1);
    const td2 = document.createElement("td");
    const i2 = document.createElement("input");
    i2.type = "text";
    i2.value = fixed.target;
    i2.readOnly = true;
    td2.append(i2);
    tr.append(td1, td2);
    tbody.append(tr);
  }
  let maps = state.config.dir_mappings || [];
  while (maps.length < 5) maps = maps.concat({ keyword: "", path: "" });
  for (const m of maps) {
    const tr = document.createElement("tr");
    tr.dataset.fixed = "0";
    const td1 = document.createElement("td");
    const i1 = document.createElement("input");
    i1.type = "text";
    i1.className = "map-keyword";
    i1.value = m.keyword || "";
    i1.placeholder = "关键字";
    td1.append(i1);
    const td2 = document.createElement("td");
    const i2 = document.createElement("input");
    i2.type = "text";
    i2.className = "map-path";
    i2.value = m.path || "";
    i2.placeholder = "目标路径";
    td2.append(i2);
    tr.append(td1, td2);
    tbody.append(tr);
  }
}

async function saveDirMap() {
  const mappings = [];
  for (const tr of el("dir-map-rows").querySelectorAll("tr[data-fixed='0']")) {
    const keyword = tr.querySelector(".map-keyword").value.trim();
    const path = tr.querySelector(".map-path").value.trim();
    if (keyword || path) mappings.push({ keyword, path });
  }
  const c = { ...state.config, dir_mappings: mappings };
  try {
    await invoke("set_config", { config: c });
    statusEl.textContent = "目录映射已保存";
    await refreshState();
  } catch (err) {
    statusEl.textContent = "保存失败：" + err;
  }
}

function renderFilters() {
  setVal("cfg-suffix-filter", state.config.suffix_filter || "");
  setVal("cfg-dir-filter", (state.config.dir_filter || []).join("\n"));
}

async function saveFilters() {
  const c = {
    ...state.config,
    suffix_filter: val("cfg-suffix-filter"),
    dir_filter: val("cfg-dir-filter").split(/\r?\n/).map((s) => s.trim()).filter(Boolean),
  };
  try {
    await invoke("set_config", { config: c });
    statusEl.textContent = "过滤表已保存";
    await refreshState();
  } catch (err) {
    statusEl.textContent = "保存失败：" + err;
  }
}

function renderMiniapps() {
  el("miniapp-list").innerHTML = MINIAPPS
    .map((n) => `<div class="miniapp-item">${n}</div>`)
    .join("");
}

// ---- Row rendering ---- //

function renderRows() {
  gridMode = rows.length > 0 && rows.every(
    (r) => r.kind === "grid-pin" || r.kind === "grid-add"
  );
  resultsEl.classList.toggle("grid", gridMode);
  gridHint.hidden = !gridMode;
  if (gridMode) {
    resultsEl.style.maxHeight = "";
  } else {
    resultsEl.style.maxHeight = (Math.min(displayResults(), W_MAX_ROWS) * W_ROW) + "px";
  }
  resultsEl.innerHTML = "";
  if (gridMode) {
    renderGrid();
  } else {
    renderListRows();
  }
  syncWindowHeight();
}

function rowActionButton(svg, title, handler) {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "row-action-btn";
  btn.title = title;
  btn.innerHTML = svg;
  btn.addEventListener("click", (e) => { e.stopPropagation(); handler(); });
  return btn;
}

function externalOpenButton(row) {
  return rowActionButton(SVG_EXTERNAL, "外部打开", () => runAction(row.action));
}
function openButton(row) {
  return rowActionButton(SVG_OPEN, "打开", () => runAction(row.action));
}
function openFolderButton(row) {
  const secondary = (row.secondary_actions || []).find((a) => a.type === "open_containing_folder");
  return rowActionButton(SVG_FOLDER, "打开所在文件夹", () => { if (secondary) runAction(secondary); });
}

function renderListRows() {
  const hideDir = state && state.config && state.config.dir_display === "never";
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
    } else {
      const t = row.action && row.action.type;
      icon.innerHTML = (t === "open_url" || t === "open_settings") ? SVG_GLOBE : SVG_FILE;
    }
    const text = document.createElement("div");
    text.className = "row-text";
    const title = document.createElement("div");
    title.className = "title";
    title.textContent = row.title;
    text.append(title);
    if (row.subtitle && !(hideDir && row.action && row.action.type === "open_path")) {
      const sub = document.createElement("div");
      sub.className = "subtitle";
      sub.textContent = row.subtitle;
      text.append(sub);
    }
    const actions = document.createElement("div");
    actions.className = "row-actions";
    if (i === selected) {
      const t = row.action && row.action.type;
      if (t === "open_url" || t === "open_settings") {
        actions.append(externalOpenButton(row));
      } else if (t === "open_path" && row.kind === "double") {
        actions.append(openButton(row));
        actions.append(openFolderButton(row));
      } else if (t === "open_path") {
        actions.append(openButton(row));
      }
    }
    li.append(icon, text, actions);
    li.addEventListener("click", () => { selected = i; renderRows(); runSelected(); });
    resultsEl.append(li);
  });
}

function renderGrid() {
  rows.forEach((row, i) => {
    const li = document.createElement("li");
    li.className = "grid-tile";
    if (i === selected) li.classList.add("selected");
    li.title = row.subtitle || "";
    const icon = document.createElement("div");
    icon.className = "row-icon";
    if (row.kind === "grid-pin" && typeof row.icon === "string" && row.icon.startsWith("data:")) {
      const img = document.createElement("img");
      img.src = row.icon;
      img.alt = "";
      icon.append(img);
    } else {
      icon.textContent = row.kind === "grid-add" ? "＋" : "▸";
    }
    const label = document.createElement("div");
    label.className = "tile-label";
    label.textContent = row.title;
    li.append(icon, label);
    li.addEventListener("click", () => { selected = i; renderRows(); runSelected(); });
    if (row.kind === "grid-pin") {
      li.addEventListener("contextmenu", async (e) => {
        e.preventDefault();
        try {
          await invoke("remove_pinned", { name: row.title });
          await doQuery();
        } catch (_) { /* removing must never break the grid */ }
      });
    }
    resultsEl.append(li);
  });
}

// ---- Actions ---- //

async function runAction(action) {
  if (!action || action.type === "no_action") return;
  if (action.type === "open_settings") {
    showSettings("general");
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
  if (row.kind === "grid-add") {
    showPinForm();
    return;
  }
  if (row.kind === "plugin-entry") {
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
    if (state && state.config.quick_launch_enabled) {
      const res = await invoke("query", { input: "", mode: searchMode });
      if (res.kind === "rows") {
        rows = res.rows;
        selected = 0;
        renderRows();
      }
    } else {
      rows = [];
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

// ---- Graphical calculator ---- //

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

function calcSetDisplay(text) { calcDisplay.textContent = text; }

function appendCalcToken(token) {
  if (calcError) { calcExpr = ""; calcError = false; }
  if (calcJustEvaluated) {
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
    if (/[0-9.)!%]/.test(last)) calcExpr += "*";
    calcExpr += token;
  } else {
    calcExpr += token;
  }
  calcSetDisplay(calcExpr);
}

function appendCalcValue(text) {
  if (calcError) { calcExpr = ""; calcError = false; }
  if (calcJustEvaluated) { calcExpr = ""; calcJustEvaluated = false; }
  const last = calcExpr.slice(-1);
  if (/[0-9.)!%]/.test(last)) calcExpr += "*";
  calcExpr += text;
  calcSetDisplay(calcExpr);
}

function onCalcKey(b) {
  if (b.action === "clear") {
    calcExpr = ""; calcError = false; calcJustEvaluated = false;
    calcSetDisplay("0");
    return;
  }
  if (b.action === "back") {
    calcExpr = calcExpr.slice(0, -1);
    calcSetDisplay(calcExpr || "0");
    return;
  }
  if (b.action === "equals") { evalCalc(); return; }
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
  if (b.action === "rand") { appendCalcValue(String(Math.random())); return; }
  if (b.action === "const-e") { appendCalcValue(String(Math.E)); return; }
  if (b.action === "const-pi") { appendCalcValue(String(Math.PI)); return; }
  appendCalcToken(b.token);
}

async function evalCalc() {
  if (!calcExpr.trim()) return;
  let expr = calcExpr;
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
    input.value = "=" + calcExpr;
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
  calcExpr = ""; calcError = false; calcJustEvaluated = false;
  calcSetDisplay("0");
  calcEl.hidden = false;
  syncWindowHeight();
  input.focus();
}

function hideCalculator() {
  if (calcEl.hidden) return;
  calcEl.hidden = true;
  resultsEl.hidden = false;
  syncWindowHeight();
}

// ---- Input handling (IME-aware) ---- //

input.addEventListener("input", () => {
  if (composing) return;
  if (!calcEl.hidden) {
    syncCalcFromInput();
    return;
  }
  clearTimeout(debounce);
  debounce = setTimeout(doQuery, 150);
});

function syncCalcFromInput() {
  const v = input.value;
  if (!v.startsWith("=")) {
    hideCalculator();
    clearTimeout(debounce);
    debounce = setTimeout(doQuery, 150);
    return;
  }
  calcExpr = v.slice(1);
  calcError = false;
  calcJustEvaluated = false;
  calcSetDisplay(calcExpr || "0");
}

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
  if (e.isComposing || e.keyCode === 229) return;
  if (e.key === "ArrowDown" || e.key === "ArrowRight") {
    e.preventDefault();
    if (rows.length) { selected = Math.min(selected + 1, rows.length - 1); renderRows(); }
  } else if (e.key === "ArrowUp" || e.key === "ArrowLeft") {
    e.preventDefault();
    if (rows.length) { selected = Math.max(selected - 1, 0); renderRows(); }
  } else if (e.key === "Enter") {
    e.preventDefault();
    if (e.ctrlKey) {
      const enabled = state && state.config ? state.config.ctrl_enter_opens_dir !== false : true;
      if (enabled) await openContainingFolder();
    } else if (!calcEl.hidden) {
      await evalCalc();
    } else {
      await runSelected();
    }
  } else if (e.key === "Escape") {
    if (!pinForm.hidden) { hidePinForm(); return; }
    if (!calcEl.hidden) hideCalculator();
    await invoke("hide_window");
  } else if (e.key === "Tab") {
    e.preventDefault();
    const enabled = state && state.config ? state.config.quick_switch_tab !== false : true;
    if (!enabled) return;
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

// Esc while a calculator key has focus, or while the settings view is open.
document.addEventListener("keydown", async (e) => {
  if (e.key !== "Escape") return;
  if (el("search-view").hidden) {
    showSearch();
    await invoke("hide_window");
    return;
  }
  if (calcEl.hidden) return;
  hideCalculator();
  await invoke("hide_window");
});

// ---- Quick-launch grid: add-pin form + gear shortcut ---- //

function showPinForm() {
  pinForm.hidden = false;
  setVal("pin-name", "");
  setVal("pin-path", "");
  el("pin-name").focus();
}

function hidePinForm() {
  pinForm.hidden = true;
  input.focus();
}

el("pin-save").addEventListener("click", async () => {
  const name = val("pin-name").trim();
  const path = val("pin-path").trim();
  try {
    await invoke("add_pinned", { name, path });
    hidePinForm();
    await doQuery();
  } catch (err) {
    statusEl.textContent = "添加失败：" + err;
  }
});

el("pin-cancel").addEventListener("click", hidePinForm);
for (const id of ["pin-name", "pin-path"]) {
  el(id).addEventListener("keydown", async (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      el("pin-save").click();
    }
  });
}

el("grid-gear").addEventListener("click", () => { showSettings("features"); });

// ---- Settings events ---- //

el("back-btn") && el("back-btn").remove(); // no back button in the new layout

const SAVE_IDS = [
  "cfg-hotkey", "cfg-max-results", "cfg-display-results", "cfg-hide-on-blur",
  "cfg-autostart", "cfg-show-tray", "cfg-default-search", "cfg-settings-keyword",
  "cfg-quick-switch-at", "cfg-quick-switch-tab", "cfg-quick-launch",
  "cfg-four-sides", "cfg-navigation", "cfg-chat-enabled",
  "cfg-chat-theme-single", "cfg-chat-theme-group", "cfg-chat-enter-send",
  "cfg-chat-receive-dir", "cfg-chat-video", "cfg-chat-animation",
  "cfg-search-suggestions", "cfg-browser", "cfg-case-sensitive", "cfg-dir-display",
  "cfg-ctrl-enter-dir", "cfg-arrow-dir", "cfg-ctrl-preview", "cfg-monitor-mode",
];
for (const id of SAVE_IDS) {
  el(id).addEventListener("change", () => {
    if (id === "cfg-chat-switch") return;
    saveSettings();
  });
}
el("cfg-chat-switch").addEventListener("change", () => {
  setChecked("cfg-chat-enabled", checked("cfg-chat-switch"));
  saveSettings();
});

el("save-triggers-btn").addEventListener("click", saveTriggers);
el("save-dir-map-btn").addEventListener("click", saveDirMap);
el("save-filter-btn").addEventListener("click", saveFilters);

el("export-btn").addEventListener("click", async () => {
  const bundle = await invoke("export_config");
  const blob = new Blob([bundle], { type: "application/json" });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = "launcher-config.json";
  a.click();
});

el("import-file").addEventListener("change", async (e) => {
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

el("reset-default-btn").addEventListener("click", async () => {
  try {
    await invoke("reset_config");
    statusEl.textContent = "已恢复默认设置";
    await refreshState();
  } catch (err) {
    statusEl.textContent = "恢复失败：" + err;
  }
});

el("reset-position-btn").addEventListener("click", async () => {
  try {
    await invoke("reset_window_position");
  } catch (_) { /* ignore */ }
});

el("chat-clear-cache").addEventListener("click", () => {
  statusEl.textContent = "清理缓存功能暂未实现";
});

// Tray menu "Settings" asks the shell to open the settings view.
if (window.__TAURI__ && window.__TAURI__.event) {
  window.__TAURI__.event.listen("open-settings", () => {
    showSettings("features");
  });
}

// Each fresh summon shows an empty search box (上次搜索词 = 清空).
if (window.__TAURI__ && window.__TAURI__.window && window.__TAURI__.window.getCurrentWindow) {
  try {
    const appWindow = window.__TAURI__.window.getCurrentWindow();
    appWindow.onFocusChanged(({ payload: focused }) => {
      if (!focused) return;
      if (el("search-view").hidden) return;
      if (state && state.config.remember_last_query) return;
      input.value = "";
      rows = [];
      selected = 0;
      renderRows();
      if (!calcEl.hidden) hideCalculator();
    });
  } catch (_) {
    // Focus-event clearing is a polish feature; never break startup.
  }
}

buildTabs();
refreshState().then(() => {
  input.focus();
  syncWindowHeight();
});
