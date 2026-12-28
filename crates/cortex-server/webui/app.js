/* cortex mobile UI — без зависимостей, общается с локальным API. */
"use strict";

const $ = (s) => document.querySelector(s);
const $$ = (s) => Array.from(document.querySelectorAll(s));

const state = {
  token: localStorage.getItem("cortex.token") || "",
  units: [],
  filter: "all",
  ingestKind: "url",
  tasks: [],
};

try {
  if (!state.token && window.CortexShell && CortexShell.token) {
    const t = CortexShell.token();
    if (t) {
      state.token = t;
      localStorage.setItem("cortex.token", t);
    }
  }
} catch (e) {
  /* running in a normal browser, not the APK shell */
}

/* ── транспорт ─────────────────────────────────────────── */
async function api(method, path, body) {
  const headers = {};
  if (body !== undefined) headers["Content-Type"] = "application/json";
  if (state.token) headers["Authorization"] = "Bearer " + state.token;
  const res = await fetch(path, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (res.status === 401 && !state.token) {
    const t = prompt("Сервер требует токен. Введите его (или оставьте пустым):") || "";
    if (t) {
      state.token = t;
      localStorage.setItem("cortex.token", t);
      return api(method, path, body);
    }
  }
  let data = null;
  const text = await res.text();
  if (text) {
    try { data = JSON.parse(text); } catch { data = { error: text }; }
  }
  if (!res.ok) {
    const msg = (data && data.error) || "HTTP " + res.status;
    throw new Error(msg);
  }
  return data;
}

let toastTimer = null;
function toast(msg, kind) {
  const el = $("#toast");
  el.textContent = msg;
  el.className = "toast" + (kind ? " " + kind : "");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.add("hidden"), 3500);
}

function esc(s) {
  return String(s == null ? "" : s).replace(/[&<>"']/g, (c) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  }[c]));
}

/* ── навигация ─────────────────────────────────────────── */
$$(".tab").forEach((tab) => {
  tab.addEventListener("click", () => {
    $$(".tab").forEach((t) => t.classList.remove("active"));
    tab.classList.add("active");
    $$(".panel").forEach((p) => p.classList.add("hidden"));
    $("#panel-" + tab.dataset.tab).classList.remove("hidden");
    if (tab.dataset.tab === "units") loadUnits();
    if (tab.dataset.tab === "tasks") loadTasks();
    if (tab.dataset.tab === "more") loadMore();
  });
});

/* ── шапка ─────────────────────────────────────────────── */
async function loadHealth() {
  const dot = $("#health-dot");
  try {
    const h = await api("GET", "/api/v1/health");
    dot.className = "dot ok";
    dot.title = "сервис отвечает, версия " + h.version;
    $("#model-badge").textContent = "модель: " + h.model.name + " (" + h.model.backend + ")";
    const ok = h.store.audit_ok;
    const audit = $("#audit-badge");
    audit.textContent = "аудит: " + (ok ? "цел" : "нарушен") + ", записей " + h.store.audit_entries;
    audit.className = "badge " + (ok ? "ok" : "bad");
    $("#model-badge").className = "badge" + (h.model.backend === "fixture" ? " warn" : "");
  } catch (e) {
    dot.className = "dot bad";
    dot.title = String(e.message || e);
  }
}

/* ── поиск ─────────────────────────────────────────────── */
$("#search-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const q = $("#search-input").value.trim();
  const box = $("#search-results");
  if (!q) { box.innerHTML = '<div class="empty">Введите запрос.</div>'; return; }
  box.innerHTML = '<div class="empty">Ищем…</div>';
  try {
    const r = await api("GET", "/api/v1/search?q=" + encodeURIComponent(q) + "&limit=10");
    if (!r.hits.length) {
      box.innerHTML = '<div class="empty">Ничего не найдено. Память пуста по этому запросу — это тоже ответ.</div>';
      return;
    }
    box.innerHTML = r.hits.map(hitCard).join("");
  } catch (err) {
    box.innerHTML = "";
    toast(err.message, "bad");
  }
});

function statusTag(status) {
  const cls = status === "verified" ? "ok" : (status === "inferred" ? "warn" : "bad");
  const ru = { verified: "проверено", inferred: "вывод", hypothesis: "гипотеза", unknown: "неизвестно" }[status] || status;
  return '<span class="tag ' + cls + '">' + esc(ru) + "</span>";
}

function hitCard(h) {
  return (
    '<article class="card">' +
    "<h3>" + esc(h.title) + "</h3>" +
    '<div class="meta"><span class="tag kind">' + esc(h.kind) + "</span>" +
    statusTag(h.status) +
    '<span class="tag">' + esc(h.confidence) + "</span>" +
    '<span class="tag">score ' + esc(h.score.toFixed ? h.score.toFixed(3) : h.score) + "</span></div>" +
    '<p class="excerpt">' + esc(h.excerpt) + "</p>" +
    '<div class="src">' + esc(h.source) + "</div>" +
    "</article>"
  );
}

/* ── память ────────────────────────────────────────────── */
$$('[data-filter]').forEach((b) => {
  b.addEventListener("click", () => {
    $$('[data-filter]').forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    state.filter = b.dataset.filter;
    loadUnits();
  });
});
$("#units-refresh").addEventListener("click", loadUnits);

async function loadUnits() {
  const r = await api(
    "GET",
    "/api/v1/units?limit=50&status=" + encodeURIComponent(state.filter)
  );
  state.units = r.units || [];
  renderUnits();
}

function renderUnits() {
  const box = $("#units-list");
  if (!state.units.length) {
    box.innerHTML = '<div class="empty">Пока нечего показать. Добавьте ссылку или текст ниже.</div>';
    return;
  }
  const ru = state.units.filter((u) => {
    if (state.filter === "verified") return u.status === "verified";
    if (state.filter === "unverified") return u.status !== "verified";
    return true;
  });
  if (!ru.length) {
    box.innerHTML = '<div class="empty">Нет единиц с таким статусом.</div>';
    return;
  }
  box.innerHTML = ru.map(
    (u) =>
      '<article class="card">' +
      "<h3>" + esc(u.title) + "</h3>" +
      '<div class="meta"><span class="tag kind">' + esc(u.kind) + "</span>" +
      statusTag(u.status) +
      '<span class="tag">' + esc(u.confidence) + "</span></div>" +
      '<p class="excerpt">' + esc(u.excerpt) + "</p>" +
      '<div class="src">' + esc(u.source) + "</div>" +
      '<div class="hash">' + esc(u.content_hash.slice(0, 12)) + " · " + esc(u.updated_at) + "</div>" +
      "</article>"
  ).join("");
}

/* ── добавление в память ───────────────────────────────── */
$$('[data-ingest-kind]').forEach((b) => {
  b.addEventListener("click", () => {
    $$('[data-ingest-kind]').forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    state.ingestKind = b.dataset.ingestKind;
    $("#ingest-url").style.display = state.ingestKind === "text" ? "none" : "";
    $("#ingest-title").style.display = state.ingestKind === "text" ? "" : "none";
    $("#ingest-text").style.display = state.ingestKind === "text" ? "" : "none";
  });
});
$("#ingest-url").style.display = "";
$("#ingest-title").style.display = "none";
$("#ingest-text").style.display = "none";

$("#ingest-go").addEventListener("click", async () => {
  const out = $("#ingest-result");
  out.textContent = "выполняется…";
  try {
    let body;
    if (state.ingestKind === "text") {
      body = { kind: "text", title: $("#ingest-title").value.trim() || "текст", text: $("#ingest-text").value };
      if (!body.text.trim()) { out.textContent = "пустой текст"; return; }
    } else if (state.ingestKind === "url") {
      body = { kind: "url", url: $("#ingest-url").value.trim() };
      if (!body.url) { out.textContent = "укажите ссылку"; return; }
    } else {
      body = { kind: "path", path: $("#ingest-url").value.trim() };
      if (!body.path) { out.textContent = "укажите путь"; return; }
    }
    const r = await api("POST", "/api/v1/ingest", body);
    out.textContent = JSON.stringify(r, null, 2);
    toast("Добавлено: " + r.units_added + ", дублей: " + r.duplicates, "ok");
    loadUnits();
    loadHealth();
  } catch (e) {
    out.textContent = e.message;
  }
});

/* ── задачи ────────────────────────────────────────────── */
$("#plan-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const goal = $("#plan-goal").value.trim();
  if (!goal) return;
  const warn = $("#plan-warning");
  warn.classList.add("hidden");
  try {
    const r = await api("POST", "/api/v1/plan", { goal });
    if (r.warnings && r.warnings.length) {
      warn.textContent = "План принят с замечаниями:\n" + r.warnings.join("\n");
      warn.classList.remove("hidden");
    }
    toast("План создан: " + r.task.id);
    loadTasks();
  } catch (err) {
    warn.textContent = err.message;
    warn.classList.remove("hidden");
  }
});

async function loadTasks() {
  const box = $("#tasks-list");
  try {
    const r = await api("GET", "/api/v1/tasks");
    state.tasks = r.tasks || [];
    if (!state.tasks.length) {
      box.innerHTML = '<div class="empty">Задач нет. Сформулируйте цель выше — план появится здесь.</div>';
      return;
    }
    box.innerHTML = state.tasks.map(taskCard).join("");
  } catch (e) {
    box.innerHTML = "";
    toast(e.message, "bad");
  }
}

function taskCard(t) {
  const steps = Array.isArray(t.steps) ? t.steps : [];
  const stepsHtml = steps.map((s) => {
    const id = s.id || "";
    const st = s.status || "proposed";
    const cls = st === "verified" ? "ok" : (st === "failed" ? "bad" : (st === "running" ? "warn" : ""));
    return (
      '<div class="step">' +
      '<div class="row"><b>' + esc(s.title || id) + '</b>' +
      '<span class="tag ' + cls + '">' + esc(st) + "</span></div>" +
      (s.detail ? '<p class="excerpt">' + esc(s.detail) + "</p>" : "") +
      '<div class="actions">' +
      '<button class="btn small ghost" data-step-action="run" data-task="' + esc(t.id) + '" data-step="' + esc(id) + '">запустить</button>' +
      '<button class="btn small ghost" data-step-action="propose" data-task="' + esc(t.id) + '" data-step="' + esc(id) + '">предложение</button>' +
      '<button class="btn small ghost" data-step-action="verify" data-task="' + esc(t.id) + '" data-step="' + esc(id) + '">проверить</button>' +
      "</div></div>"
    );
  }).join("");
  return (
    '<article class="card">' +
    "<h3>" + esc(t.title) + "</h3>" +
    '<div class="meta"><span class="tag">' + esc(t.id) + '</span><span class="tag ' +
    (t.status === "done" ? "ok" : (t.status === "blocked" ? "bad" : "warn")) + '">' + esc(t.status) + "</span></div>" +
    '<p class="excerpt">' + esc(t.goal) + "</p>" +
    '<div class="progress"><i style="width:' + Math.max(0, Math.min(100, Math.round(t.progress * 100))) + '%"></i></div>' +
    stepsHtml +
    "</article>"
  );
}

$("#tasks-list").addEventListener("click", async (e) => {
  const b = e.target.closest("[data-step-action]");
  if (!b) return;
  const orig = b.textContent;
  b.textContent = "…";
  b.disabled = true;
  try {
    const r = await api(
      "POST",
      "/api/v1/step/" + encodeURIComponent(b.dataset.task) + "/" +
        encodeURIComponent(b.dataset.step) + "/" + b.dataset.stepAction,
      {}
    );
    toast(r.step_id + " → " + r.status + (r.note ? " · " + r.note : ""), r.status === "failed" ? "bad" : "ok");
    loadTasks();
  } catch (err) {
    toast(err.message, "bad");
    b.textContent = orig;
    b.disabled = false;
  }
});

/* ── вопрос ────────────────────────────────────────────── */
$("#ask-go").addEventListener("click", async () => {
  const q = $("#ask-input").value.trim();
  const box = $("#ask-answer");
  if (!q) return;
  box.classList.remove("hidden");
  box.innerHTML = '<p class="hint">Думаем…</p>';
  try {
    const r = await api("POST", "/api/v1/ask", { question: q });
    const ru = { verified: "проверено", inferred: "вывод из контекста", hypothesis: "гипотеза" }[r.status] || r.status;
    box.innerHTML =
      '<div class="meta">' + statusTag(r.status) +
      '<span class="tag">' + esc(ru) + "</span>" +
      '<span class="tag">' + (r.verified ? "можно опираться" : "нельзя считать фактом") + "</span></div>" +
      '<p class="text">' + esc(r.answer) + "</p>" +
      (r.sources && r.sources.length
        ? '<div class="sources src">источники: ' + r.sources.map(esc).join("<br>") + "</div>"
        : '<div class="sources src">источников нет — ответ не подкреплён памятью</div>');
  } catch (e) {
    box.innerHTML = '<p class="hint">Ошибка: ' + esc(e.message) + "</p>";
  }
});

/* ── ещё ───────────────────────────────────────────────── */
async function loadMore() {
  try {
    const [stats, model, audit, selfLog] = await Promise.all([
      api("GET", "/api/v1/stats"),
      api("GET", "/api/v1/model"),
      api("GET", "/api/v1/audit/log?n=12"),
      api("GET", "/api/v1/self?n=8"),
    ]);
    $("#stats").innerHTML =
      kv("память", stats.store.units + " единиц") +
      kv("задачи", stats.store.tasks) +
      kv("записей аудита", stats.store.audit_entries) +
      kv("цепочка аудита", stats.store.audit_ok ? "цела" : "нарушена") +
      kv("каталог", stats.store.path);
    $("#model-view").innerHTML =
      kv("backend", model.backend) + kv("модель", model.model) +
      kv("base_url", model.base_url) + kv("контекст", model.context_window) +
      kv("model_path", model.model_path || "—");
    $("#audit-list").innerHTML = (audit.entries || []).map(
      (e) => '<div class="card"><div class="meta"><span class="tag">#' + esc(e.seq) + '</span>' +
        '<span class="tag kind">' + esc(e.action) + '</span></div>' +
        '<div class="src">' + esc(e.ts) + " · " + esc(e.actor) + "</div>" +
        '<p class="excerpt">' + esc(e.detail) + "</p></div>"
    ).join("") || '<div class="empty">Журнал пуст.</div>';
    $("#self-log").innerHTML = (selfLog.log || []).map(
      (l) => '<div class="card"><div class="src">' + esc(l) + "</div></div>"
    ).join("") || '<div class="empty">Самомодификаций пока не было.</div>';

    $("#model-backend").value = model.backend;
    $("#model-base-url").value = model.base_url;
    $("#model-name").value = model.model;
    $("#model-path").value = model.model_path || "";
    $("#model-context").value = model.context_window;
  } catch (e) {
    toast(e.message, "bad");
  }
}

function kv(k, v) {
  return "<div><b>" + esc(k) + "</b><span>" + esc(v) + "</span></div>";
}

$("#model-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const out = $("#model-result");
  out.textContent = "сохраняем…";
  try {
    const r = await api("POST", "/api/v1/model", {
      backend: $("#model-backend").value,
      base_url: $("#model-base-url").value,
      model: $("#model-name").value,
      model_path: $("#model-path").value || null,
      context_window: parseInt($("#model-context").value, 10),
    });
    out.textContent = JSON.stringify(r, null, 2);
    toast("Модель переключена без пересборки системы", "ok");
    loadHealth();
  } catch (err) {
    out.textContent = err.message;
  }
});

$("#model-train").addEventListener("click", async () => {
  const out = $("#model-result");
  out.textContent = "обучаю свою сеть на памяти…";
  try {
    const r = await api("POST", "/api/v1/model/train", { steps: 80 });
    out.textContent = JSON.stringify(r, null, 2);
    toast("Сеть дообучена на памяти проекта", "ok");
    loadHealth();
  } catch (err) {
    out.textContent = err.message;
  }
});

$("#update-go").addEventListener("click", async () => {
  const url = $("#update-url").value.trim();
  const out = $("#update-result");
  if (!url) { out.textContent = "укажите URL манифеста"; return; }
  out.textContent = "проверяем и применяем…";
  try {
    const r = await api("POST", "/api/v1/update", { manifest_url: url });
    out.textContent = JSON.stringify(r, null, 2);
    const ok = (r.failed || []).length === 0;
    toast(ok ? "Обновление применено и проверено" : "Часть пакетов не установлена — см. отчёт", ok ? "ok" : "bad");
  } catch (e) {
    out.textContent = e.message;
  }
});

$("#update-rollback").addEventListener("click", async () => {
  const out = $("#update-result");
  try {
    const r = await api("POST", "/api/v1/update/rollback", {});
    out.textContent = JSON.stringify(r, null, 2);
    toast("Откат выполнен", "ok");
  } catch (e) {
    out.textContent = e.message;
  }
});

/* ── старт ─────────────────────────────────────────────── */
loadHealth();
loadTasks();
