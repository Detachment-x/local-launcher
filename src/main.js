// Frontend for the launcher skeleton. Talks to Rust only through
// window.__TAURI__.core.invoke. No network requests are made here.
const { invoke } = window.__TAURI__.core;

const input = document.getElementById("query");
const resultsEl = document.getElementById("results");
const statusEl = document.getElementById("status");
const modeEl = document.getElementById("mode");

let rows = [];
let selected = 0;
let state = null;
let searchMode = "local"; // toggled with Tab
let debounce = null;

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
  searchMode = state.config.default_search;
  modeEl.textContent = searchMode === "local" ? "本地" : "网络";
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
    const title = document.createElement("div");
    title.className = "title";
    title.textContent = row.title;
    li.append(title);
    if (row.subtitle) {
      const sub = document.createElement("div");
      sub.className = "subtitle";
      sub.textContent = row.subtitle;
      li.append(sub);
    }
    li.addEventListener("click", () => { selected = i; renderRows(); runSelected(); });
    resultsEl.append(li);
  });
}

async function runAction(action) {
  if (!action || action.type === "no_action") return;
  if (action.type === "copy_text") {
    await navigator.clipboard.writeText(action.text);
    statusEl.textContent = "已复制";
    return;
  }
  await invoke("perform_action", { action });
}

async function runSelected() {
  const row = rows[selected];
  if (!row) return;
  await runAction(row.action);
  if (row.action && row.action.type !== "no_action") {
    await invoke("hide_window");
  }
}

async function doQuery() {
  const text = input.value;
  if (!text.trim()) { rows = []; renderRows(); return; }
  const res = await invoke("query", { input: text, mode: searchMode });
  if (res.kind === "rows") {
    rows = res.rows;
    selected = 0;
    renderRows();
  } else if (res.kind === "action") {
    await runAction(res.action);
    await invoke("hide_window");
  }
}

input.addEventListener("input", () => {
  clearTimeout(debounce);
  debounce = setTimeout(doQuery, 150);
});

input.addEventListener("keydown", async (e) => {
  if (e.key === "ArrowDown") { e.preventDefault(); if (rows.length) { selected = Math.min(selected + 1, rows.length - 1); renderRows(); } }
  else if (e.key === "ArrowUp") { e.preventDefault(); if (rows.length) { selected = Math.max(selected - 1, 0); renderRows(); } }
  else if (e.key === "Enter") { e.preventDefault(); await runSelected(); }
  else if (e.key === "Escape") { await invoke("hide_window"); }
  else if (e.key === "Tab") {
    e.preventDefault();
    searchMode = searchMode === "local" ? "web" : "local";
    modeEl.textContent = searchMode === "local" ? "本地" : "网络";
    await doQuery();
  }
});

document.getElementById("settings-btn").addEventListener("click", async () => {
  await refreshState();
  document.getElementById("search-view").hidden = true;
  document.getElementById("settings-view").hidden = false;
});
document.getElementById("back-btn").addEventListener("click", () => {
  document.getElementById("settings-view").hidden = true;
  document.getElementById("search-view").hidden = false;
  input.focus();
});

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
  window.__TAURI__.event.listen("open-settings", async () => {
    await refreshState();
    document.getElementById("search-view").hidden = true;
    document.getElementById("settings-view").hidden = false;
  });
}

refreshState().then(() => input.focus());
