let state = {
  courses: [],
  assignments: [],
  selectedCourseId: "",
  filterMode: "pending", // "pending" | "no_due" | "done" | "all"
  selectedAssignmentId: null,
  currentDetail: null,
};

async function api(url, opts = {}) {
  const res = await fetch(url, opts);
  const data = await res.json().catch(() => ({}));
  if (!res.ok) {
    throw new Error(data.error || `Ошибка HTTP ${res.status}`);
  }
  return data;
}

function showToast(msg, isError = false) {
  const el = document.getElementById("toast");
  el.textContent = msg;
  el.style.background = isError ? "#b91c1c" : "#1e293b";
  el.classList.remove("hidden");
  setTimeout(() => el.classList.add("hidden"), 4000);
}

function openModal(id) {
  document.getElementById(id).classList.remove("hidden");
}
function closeModal(id) {
  document.getElementById(id).classList.add("hidden");
}

let wasBusy = false;
let pollTimer = null;

async function loadStatus() {
  try {
    const st = await api("/api/status");
    const gBadge = document.getElementById("googleStatusBadge");
    if (st.google_connected) {
      gBadge.textContent = "Подключён";
      gBadge.className = "badge badge-ok";
    } else if (st.google_configured) {
      gBadge.textContent = "Нужен вход";
      gBadge.className = "badge badge-warn";
    } else {
      gBadge.textContent = "Не настроен";
      gBadge.className = "badge badge-warn";
    }

    const aiBadge = document.getElementById("aiStatusBadge");
    if (st.ai_configured) {
      aiBadge.textContent = st.ai_model || st.ai_provider;
      aiBadge.className = "badge badge-ok";
    } else {
      aiBadge.textContent = "Нет ключа";
      aiBadge.className = "badge badge-warn";
    }

    const redirectHint = document.getElementById("redirectUriHint");
    if (redirectHint) {
      redirectHint.textContent = `${window.location.origin}/oauth2callback`;
    }
    if (st.mobile_url) {
      state.mobileUrl = st.mobile_url;
    }

    const ss = st.sync_status || {};
    const busy = Boolean(ss.syncing || ss.auto_solving);
    const syncBtn = document.getElementById("syncBtn");

    if (busy) {
      syncBtn.disabled = true;
      syncBtn.textContent = "⏳ " + (ss.message || "Синхронизация...");
      if (!pollTimer) {
        pollTimer = setInterval(async () => {
          await loadStatus();
          await loadCourses();
          await loadAssignments();
          if (state.selectedAssignmentId) {
            selectAssignment(state.selectedAssignmentId);
          }
        }, 2500);
      }
    } else {
      syncBtn.disabled = false;
      syncBtn.textContent = "🔄 Обновить сейчас";
      if (pollTimer) {
        clearInterval(pollTimer);
        pollTimer = null;
      }
      if (wasBusy) {
        await loadCourses();
        await loadAssignments();
        if (state.selectedAssignmentId) {
          await selectAssignment(state.selectedAssignmentId);
        }
        if (ss.last_error) {
          showToast(ss.last_error, true);
        } else if (ss.message) {
          showToast(ss.message);
        }
      }
    }
    wasBusy = busy;
  } catch (e) {
    console.error(e);
  }
}

async function loadCourses() {
  state.courses = await api("/api/courses");
  const list = document.getElementById("coursesList");
  list.innerHTML = `<li class="course-item ${state.selectedCourseId === "" ? "active" : ""}" data-course="">Все задания</li>`;
  for (const c of state.courses) {
    const li = document.createElement("li");
    li.className = `course-item ${state.selectedCourseId === c.id ? "active" : ""}`;
    li.dataset.course = c.id;
    li.textContent = c.name;
    list.appendChild(li);
  }
  list.querySelectorAll(".course-item").forEach((el) => {
    el.addEventListener("click", () => {
      state.selectedCourseId = el.dataset.course;
      document.getElementById("currentCourseTitle").textContent = el.textContent;
      loadCourses();
      loadAssignments();
    });
  });
}

async function loadAssignments() {
  const q = state.selectedCourseId ? `?course_id=${encodeURIComponent(state.selectedCourseId)}` : "";
  state.assignments = await api(`/api/assignments${q}`);
  renderAssignmentsList();
}

function isAssignmentDone(a) {
  return Boolean(
    a.copied_to_notebook ||
      a.submission_state === "TURNED_IN" ||
      a.submission_state === "RETURNED"
  );
}

function renderAssignmentsList() {
  const container = document.getElementById("assignmentsList");
  const filtered = state.assignments.filter((a) => {
    const done = isAssignmentDone(a);
    if (state.filterMode === "pending") return !done && Boolean(a.due_date);
    if (state.filterMode === "no_due") return !done && !a.due_date;
    if (state.filterMode === "done") return done;
    return true;
  });

  if (filtered.length === 0) {
    container.innerHTML = `<div class="empty-state">В этой вкладке заданий нет.</div>`;
    return;
  }

  container.innerHTML = "";
  for (const a of filtered) {
    const done = isAssignmentDone(a);
    const card = document.createElement("div");
    card.className = `assignment-card ${a.id === state.selectedAssignmentId ? "active" : ""} ${done ? "copied" : ""}`;

    let statusBadge = `<span class="badge badge-warn">Не решено</span>`;
    if (a.copied_to_notebook) {
      statusBadge = `<span class="badge badge-ok">Переписано ✓</span>`;
    } else if (a.submission_state === "TURNED_IN" || a.submission_state === "RETURNED") {
      statusBadge = `<span class="badge badge-ok">Сдано в Classroom ✓</span>`;
    } else if (a.has_solution) {
      statusBadge = `<span class="badge badge-info">Решено</span>`;
    }

    card.innerHTML = `
      <div class="card-top">
        <span class="card-course">${escapeHtml(a.course_name)}</span>
        ${statusBadge}
      </div>
      <div class="card-title">${escapeHtml(a.title)}</div>
      <div class="card-meta">
        <span>${a.due_date ? "Срок: " + escapeHtml(a.due_date) : "Без срока"}</span>
        <span>${a.materials.length > 0 ? "📎 " + a.materials.length : ""}</span>
      </div>
    `;
    card.addEventListener("click", () => selectAssignment(a.id));
    container.appendChild(card);
  }
}

async function selectAssignment(id) {
  state.selectedAssignmentId = id;
  renderAssignmentsList();
  try {
    const data = await api(`/api/assignments/${encodeURIComponent(id)}`);
    state.currentDetail = data;
    renderDetailPane(data.assignment, data.solution);
    await loadChatMessages(id, data.assignment.title);
  } catch (e) {
    showToast(e.message, true);
  }
}

function renderDetailPane(a, sol) {
  const pane = document.getElementById("detailPane");

  const materialsHtml = a.materials
    .map((m) => {
      const linkHtml = m.url ? `<a href="${escapeHtml(m.url)}" target="_blank">Открыть</a>` : "";
      const imgHtml =
        m.mime_type && m.mime_type.startsWith("image/") && m.local_path
          ? `<div style="margin-top:8px;"><img src="/api/attachments/${escapeHtml(m.local_path.split("/").pop())}" style="max-width:100%;max-height:240px;border-radius:6px;" /></div>`
          : "";
      const textHtml = m.extracted_text
        ? `<div class="material-text">${escapeHtml(m.extracted_text)}</div>`
        : "";
      return `
        <div class="material-item">
          <div style="display:flex;justify-content:space-between;gap:8px;">
            <b>[${escapeHtml(m.kind)}] ${escapeHtml(m.title)}</b>
            ${linkHtml}
          </div>
          ${imgHtml}
          ${textHtml}
        </div>
      `;
    })
    .join("");

  const textbookHtml = a.textbook_context
    ? `<div class="material-item"><b>📖 Найдено в учебнике:</b><div class="material-text">${escapeHtml(a.textbook_context)}</div></div>`
    : "";

  const copiedBtnText = a.copied_to_notebook ? "✅ Переписано в тетрадь" : "⬜ Отметить «Переписал в тетрадь»";
  const copiedBtnClass = a.copied_to_notebook ? "btn-success" : "btn-secondary";

  pane.innerHTML = `
    <div class="detail-header">
      <div style="display:flex;justify-content:space-between;align-items:center;">
        <span class="card-course">${escapeHtml(a.course_name)}</span>
        ${a.alternate_link ? `<a href="${escapeHtml(a.alternate_link)}" target="_blank" style="font-size:12px;">Открыть в Classroom ↗</a>` : ""}
      </div>
      <h2>${escapeHtml(a.title)}</h2>
      ${a.description ? `<div class="detail-desc">${escapeHtml(a.description)}</div>` : ""}
      <div class="detail-actions">
        <button class="btn btn-primary" id="solveBtn">${sol ? "🔄 Перерешать ДЗ" : "✨ Решить ДЗ"}</button>
        <button class="btn ${copiedBtnClass}" id="toggleCopiedBtn">${copiedBtnText}</button>
        <button class="btn btn-ghost" id="openChatBtn">💬 Чат по ДЗ</button>
      </div>
      ${
        sol
          ? `<div class="quick-refine">
               <button class="btn btn-ghost btn-sm" onclick="refineSolution('Сделай решение короче и проще, как будто ученик сам писал в тетрадь')">✂️ Написать короче</button>
               <button class="btn btn-ghost btn-sm" onclick="refineSolution('Обязательно нарисуй подробный и понятный SVG-чертёж ко всем геометрическим задачам')">📐 Улучшить чертёж</button>
               <button class="btn btn-ghost btn-sm" onclick="refineSolution('Объясни каждый шаг чуть подробнее, чтобы я сам понял как это решать')">💡 Объяснить подробнее</button>
             </div>`
          : ""
      }
    </div>

    <details class="context-box" ${!sol ? "open" : ""}>
      <summary>📎 Материалы, учебник и фото (${a.materials.length})</summary>
      ${materialsHtml}
      ${textbookHtml}
      <div class="manual-add-row">
        <textarea id="manualContextInput" rows="2" placeholder="Если в задании нет текста задачи (или закрыта форма) — вставьте условие сюда...">${escapeHtml(a.manual_context || "")}</textarea>
        <button class="btn btn-secondary btn-sm" id="saveContextBtn">Сохранить текст</button>
      </div>
      <div style="margin-top:10px;display:flex;align-items:center;gap:10px;flex-wrap:wrap;">
        <label style="font-size:12px;color:var(--muted);">Прикрепить фото/скриншоты (можно 20–30 шт):</label>
        <input type="file" id="uploadImageInput" accept="image/*" multiple style="font-size:12px;" />
      </div>
    </details>

    <div id="solutionContainer" class="solution-section">
      ${sol ? renderSolutionHtml(sol) : `<div class="empty-state">Нажмите <b>«✨ Решить ДЗ»</b>, чтобы получить готовое решение для тетради.</div>`}
    </div>
  `;

  document.getElementById("solveBtn").addEventListener("click", () => solveCurrent());
  document.getElementById("toggleCopiedBtn").addEventListener("click", () => toggleCopied(a.id, !a.copied_to_notebook));
  document.getElementById("openChatBtn").addEventListener("click", () => setChatOpen(true));
  document.getElementById("saveContextBtn").addEventListener("click", async () => {
    const txt = document.getElementById("manualContextInput").value;
    await api(`/api/assignments/${encodeURIComponent(a.id)}/context`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ manual_context: txt }),
    });
    showToast("Условие сохранено");
  });

  document.getElementById("uploadImageInput").addEventListener("change", async (e) => {
    const files = Array.from(e.target.files || []);
    if (files.length === 0) return;
    try {
      await uploadFilesBatched(a.id, files);
      showToast(`Прикреплено фото: ${files.length} шт.`);
      selectAssignment(a.id);
    } catch (err) {
      showToast(err.message, true);
    }
  });

  renderMath(pane);
}

function renderSolutionHtml(sol) {
  let html = "";
  if (sol.summary) {
    html += `<div style="font-size:13px;color:#475569;padding:0 4px;"><b>Кратко:</b> ${escapeHtml(sol.summary)}</div>`;
  }
  if (sol.artifacts && sol.artifacts.length > 0) {
    for (const art of sol.artifacts) {
      const icon = art.kind === "docx" ? "📄" : art.kind === "pptx" ? "📊" : "🎨";
      const label = art.kind === "docx" ? "Word (.docx)" : art.kind === "pptx" ? "Презентация (.pptx)" : "Инфографика (.svg)";
      html += `
        <div class="artifact-card">
          <div class="artifact-header">
            <div>
              <span class="badge badge-info">${label}</span>
              <b style="margin-left:8px;">${icon} ${escapeHtml(art.title || art.filename)}</b>
            </div>
            <a class="btn btn-success btn-sm" href="${escapeHtml(art.download_url)}" download="${escapeHtml(art.filename)}">⬇️ Скачать</a>
          </div>
          <details class="artifact-preview-wrap" open>
            <summary>👁️ Предпросмотр документа</summary>
            <div class="artifact-preview-body">${art.preview_html || ""}</div>
          </details>
        </div>
      `;
    }
  }
  for (const t of sol.tasks) {
    const stepsHtml = window.marked ? marked.parse(t.steps_markdown || "") : escapeHtml(t.steps_markdown || "");
    const givenHtml = t.given_find
      ? `<div class="task-given">${window.marked ? marked.parse(t.given_find) : escapeHtml(t.given_find)}</div>`
      : "";
    const svgHtml = t.svg_diagram ? `<div class="svg-wrapper">${t.svg_diagram}</div>` : "";
    const condHtml = t.condition ? `<div class="task-condition"><b>Условие:</b> ${escapeHtml(t.condition)}</div>` : "";
    const ansHtml = t.final_answer ? `<div class="task-answer">Ответ: ${escapeHtml(t.final_answer)}</div>` : "";

    html += `
      <div class="task-card">
        <div class="task-header">
          <h3 class="task-title">${escapeHtml(t.task_title)}</h3>
        </div>
        ${condHtml}
        ${givenHtml}
        ${svgHtml}
        <div class="task-steps">${stepsHtml}</div>
        ${ansHtml}
      </div>
    `;
  }
  return html;
}

function renderMath(el) {
  if (window.renderMathInElement) {
    renderMathInElement(el, {
      delimiters: [
        { left: "$$", right: "$$", display: true },
        { left: "$", right: "$", display: false },
      ],
      throwOnError: false,
    });
  }
}

async function solveCurrent(extraInstruction = null) {
  const id = state.selectedAssignmentId;
  if (!id) return;
  const btn = document.getElementById("solveBtn");
  btn.disabled = true;
  btn.textContent = "⏳ Решаю...";
  try {
    await api(`/api/assignments/${encodeURIComponent(id)}/solve`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ extra_instruction: extraInstruction }),
    });
    showToast("Решаю задание в фоне...");
    await loadStatus();
  } catch (e) {
    showToast(e.message, true);
    btn.disabled = false;
    btn.textContent = "✨ Решить ДЗ";
  }
}

window.refineSolution = function (instruction) {
  solveCurrent(instruction);
};

async function toggleCopied(id, copied) {
  try {
    await api(`/api/assignments/${encodeURIComponent(id)}/copied`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ copied }),
    });
    await loadAssignments();
    await selectAssignment(id);
  } catch (e) {
    showToast(e.message, true);
  }
}

// Sidebar & Modal Event Listeners
document.getElementById("syncBtn").addEventListener("click", async () => {
  try {
    await api("/api/google/sync", { method: "POST" });
    await loadStatus();
  } catch (e) {
    showToast(e.message, true);
  }
});

document.getElementById("settingsBtn").addEventListener("click", async () => {
  const cfg = await api("/api/config");
  document.getElementById("cfgProvider").value = cfg.ai.provider || "agy";
  document.getElementById("cfgApiKey").value = cfg.ai.api_key || "";
  document.getElementById("cfgModel").value = cfg.ai.model || "gemini-4-hydrogen-medium";
  document.getElementById("cfgBaseUrl").value = cfg.ai.openai_base_url || "https://api.openai.com/v1";
  document.getElementById("cfgBackupKey").value = cfg.ai.backup_api_key || "";
  document.getElementById("cfgBackupModel").value = cfg.ai.backup_model || "qwen/qwen2.5-vl-72b-instruct:free";
  document.getElementById("cfgBackupUrl").value = cfg.ai.backup_base_url || "https://openrouter.ai/api/v1";
  document.getElementById("cfgClientId").value = cfg.google.client_id || "";
  document.getElementById("cfgClientSecret").value = cfg.google.client_secret || "";
  document.getElementById("cfgLanguage").value = cfg.student.language || "uk";
  document.getElementById("cfgStyle").value = cfg.student.style_note || "";
  toggleProviderFields();
  openModal("settingsModal");
});

function toggleProviderFields() {
  const p = document.getElementById("cfgProvider").value;
  document.getElementById("openaiBaseGroup").classList.toggle("hidden", p !== "openai_compatible");
  document.getElementById("apiKeyGroup").classList.toggle("hidden", p === "agy");
  document.getElementById("agyModelHint").classList.toggle("hidden", p !== "agy");
}
document.getElementById("cfgProvider").addEventListener("change", () => {
  const p = document.getElementById("cfgProvider").value;
  const modelEl = document.getElementById("cfgModel");
  if (p === "agy" && (!modelEl.value || modelEl.value === "gemini-2.5-flash")) {
    modelEl.value = "gemini-4-hydrogen-medium";
  } else if (p === "gemini" && (!modelEl.value || modelEl.value.startsWith("gemini-4-hydrogen"))) {
    modelEl.value = "gemini-2.5-flash";
  }
  toggleProviderFields();
});

document.getElementById("saveConfigBtn").addEventListener("click", async () => {
  const cur = await api("/api/config");
  cur.ai.provider = document.getElementById("cfgProvider").value;
  cur.ai.api_key = document.getElementById("cfgApiKey").value.trim();
  cur.ai.model = document.getElementById("cfgModel").value.trim();
  cur.ai.openai_base_url = document.getElementById("cfgBaseUrl").value.trim();
  cur.ai.backup_api_key = document.getElementById("cfgBackupKey").value.trim();
  cur.ai.backup_model = document.getElementById("cfgBackupModel").value.trim();
  cur.ai.backup_base_url = document.getElementById("cfgBackupUrl").value.trim();
  cur.google.client_id = document.getElementById("cfgClientId").value.trim();
  cur.google.client_secret = document.getElementById("cfgClientSecret").value.trim();
  cur.student.language = document.getElementById("cfgLanguage").value;
  cur.student.style_note = document.getElementById("cfgStyle").value.trim();

  await api("/api/config", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(cur),
  });
  showToast("Настройки сохранены");
  closeModal("settingsModal");
  loadStatus();
});

document.getElementById("googleAuthBtn").addEventListener("click", async () => {
  const cur = await api("/api/config");
  cur.google.client_id = document.getElementById("cfgClientId").value.trim();
  cur.google.client_secret = document.getElementById("cfgClientSecret").value.trim();
  await api("/api/config", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(cur),
  });

  try {
    const redirectUri = `${window.location.origin}/oauth2callback`;
    const res = await api("/api/google/auth-url", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ redirect_uri: redirectUri }),
    });
    window.location.href = res.auth_url;
  } catch (e) {
    showToast(e.message, true);
  }
});

document.getElementById("textbooksBtn").addEventListener("click", async () => {
  await refreshTextbooksList();
  openModal("textbooksModal");
});

async function refreshTextbooksList() {
  const list = await api("/api/textbooks");
  const el = document.getElementById("textbooksList");
  if (list.length === 0) {
    el.innerHTML = `<div class="empty-state">Папка <code>textbooks/</code> пуста.</div>`;
    return;
  }
  el.innerHTML = list
    .map(
      (t) => `
      <div class="textbook-row">
        <span>📄 <b>${escapeHtml(t.filename)}</b> (${t.size_mb.toFixed(1)} МБ)</span>
        <span class="badge ${t.indexed ? "badge-ok" : "badge-warn"}">${t.indexed ? "Проиндексирован" : "Не индексирован"}</span>
      </div>
    `
    )
    .join("");
}

document.getElementById("indexTextbooksBtn").addEventListener("click", async () => {
  const btn = document.getElementById("indexTextbooksBtn");
  btn.disabled = true;
  btn.textContent = "⏳ Индексация...";
  try {
    const res = await api("/api/textbooks/index", { method: "POST" });
    showToast(`Проиндексировано новых учебников: ${res.newly_indexed}`);
    await refreshTextbooksList();
  } catch (e) {
    showToast(e.message, true);
  } finally {
    btn.disabled = false;
    btn.textContent = "🔍 Проиндексировать учебники";
  }
});

async function uploadFilesBatched(assignmentId, files) {
  const batchSize = 5;
  for (let i = 0; i < files.length; i += batchSize) {
    const batch = files.slice(i, i + batchSize);
    const fd = new FormData();
    for (const f of batch) fd.append("file", f);
    showToast(`Загружаю фото ${Math.min(i + batch.length, files.length)}/${files.length}...`);
    await api(`/api/assignments/${encodeURIComponent(assignmentId)}/upload`, {
      method: "POST",
      body: fd,
    });
  }
}

document.getElementById("phoneBtn").addEventListener("click", () => {
  const url = state.mobileUrl || `${window.location.origin}/mobile`;
  const qrBox = document.getElementById("phoneQrBox");
  const link = document.getElementById("phoneUrlLink");
  qrBox.innerHTML = "";
  link.href = url;
  link.textContent = url;
  if (window.QRCode) {
    new QRCode(qrBox, { text: url, width: 200, height: 200, colorDark: "#090a10", colorLight: "#ffffff" });
  }
  openModal("phoneModal");
});

document.getElementById("manCourseSelect").addEventListener("change", () => {
  const isCustom = document.getElementById("manCourseSelect").value === "__custom__";
  document.getElementById("manCourse").classList.toggle("hidden", !isCustom);
});

document.getElementById("manualBtn").addEventListener("click", () => openModal("manualModal"));
document.getElementById("createManualBtn").addEventListener("click", async () => {
  const selVal = document.getElementById("manCourseSelect").value;
  const course_name =
    selVal === "__custom__"
      ? document.getElementById("manCourse").value.trim() || "Предмет"
      : selVal;
  const title = document.getElementById("manTitle").value.trim() || "Домашнее задание";
  const description = document.getElementById("manDesc").value.trim();
  const due_date = document.getElementById("manDue").value || null;
  const files = Array.from(document.getElementById("manPhotos").files || []);

  const btn = document.getElementById("createManualBtn");
  btn.disabled = true;
  try {
    const created = await api("/api/assignments/manual", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ course_name, title, description, due_date }),
    });
    if (files.length > 0) {
      await uploadFilesBatched(created.id, files);
    }
    document.getElementById("manTitle").value = "";
    document.getElementById("manDesc").value = "";
    document.getElementById("manPhotos").value = "";
    closeModal("manualModal");
    await loadCourses();
    await loadAssignments();
    selectAssignment(created.id);
    showToast("Задание создано!");
  } catch (e) {
    showToast(e.message, true);
  } finally {
    btn.disabled = false;
  }
});

document.querySelectorAll(".pill").forEach((p) => {
  p.addEventListener("click", () => {
    document.querySelectorAll(".pill").forEach((x) => x.classList.remove("active"));
    p.classList.add("active");
    state.filterMode = p.dataset.filter;
    renderAssignmentsList();
  });
});

function escapeHtml(str) {
  return String(str || "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

// Theme toggle (dark by default)
function applyTheme(theme) {
  document.documentElement.setAttribute("data-theme", theme);
  localStorage.setItem("theme", theme);
  const btn = document.getElementById("themeToggleBtn");
  if (btn) btn.textContent = theme === "dark" ? "☀️" : "🌙";
}
applyTheme(localStorage.getItem("theme") || "dark");
document.getElementById("themeToggleBtn").addEventListener("click", () => {
  const cur = document.documentElement.getAttribute("data-theme") || "dark";
  applyTheme(cur === "dark" ? "light" : "dark");
});

// Right Chat Sidebar
function setChatOpen(open) {
  const main = document.querySelector(".main-content");
  if (open) main.classList.remove("chat-closed");
  else main.classList.add("chat-closed");
}
document.getElementById("toggleChatBtn").addEventListener("click", () => setChatOpen(false));

async function loadChatMessages(assignmentId, title) {
  const label = document.getElementById("chatAssignmentLabel");
  if (label) label.textContent = title || "Задание";
  const box = document.getElementById("chatMessages");
  try {
    const msgs = await api(`/api/assignments/${encodeURIComponent(assignmentId)}/chat`);
    renderChatMessages(msgs);
  } catch (e) {
    box.innerHTML = `<div class="empty-state">Не удалось загрузить чат</div>`;
  }
}

function renderChatMessages(msgs) {
  const box = document.getElementById("chatMessages");
  if (!msgs || msgs.length === 0) {
    box.innerHTML = `<div class="empty-state">Задайте любой вопрос по этому ДЗ или попросите изменить решение/документ!</div>`;
    return;
  }
  box.innerHTML = "";
  for (const m of msgs) {
    const div = document.createElement("div");
    div.className = `chat-bubble ${m.role === "user" ? "user" : "assistant"}`;
    if (m.role === "assistant" && window.marked) {
      div.innerHTML = marked.parse(m.content || "");
    } else {
      div.textContent = m.content || "";
    }
    box.appendChild(div);
  }
  renderMath(box);
  box.scrollTop = box.scrollHeight;
}

async function sendChatMessage(overrideText = null) {
  const id = state.selectedAssignmentId;
  if (!id) {
    showToast("Сначала выберите задание", true);
    return;
  }
  const input = document.getElementById("chatInput");
  const text = (overrideText !== null ? overrideText : input.value).trim();
  if (!text) return;
  if (overrideText === null) input.value = "";

  const box = document.getElementById("chatMessages");
  const empty = box.querySelector(".empty-state");
  if (empty) empty.remove();

  const userDiv = document.createElement("div");
  userDiv.className = "chat-bubble user";
  userDiv.textContent = text;
  box.appendChild(userDiv);

  const typingDiv = document.createElement("div");
  typingDiv.className = "chat-bubble assistant";
  typingDiv.textContent = "⏳ Думаю...";
  box.appendChild(typingDiv);
  box.scrollTop = box.scrollHeight;

  const sendBtn = document.getElementById("chatSendBtn");
  sendBtn.disabled = true;
  try {
    const res = await api(`/api/assignments/${encodeURIComponent(id)}/chat`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ message: text }),
    });
    typingDiv.innerHTML = window.marked ? marked.parse(res.assistant_msg.content || "") : escapeHtml(res.assistant_msg.content || "");
    renderMath(typingDiv);
    box.scrollTop = box.scrollHeight;

    if (res.updated_solution && state.currentDetail) {
      showToast("Решение обновлено по твоей правке!");
      state.currentDetail.solution = res.updated_solution;
      renderDetailPane(state.currentDetail.assignment, res.updated_solution);
    }
  } catch (e) {
    typingDiv.textContent = "Ошибка: " + e.message;
  } finally {
    sendBtn.disabled = false;
  }
}

window.sendQuickChat = function (txt) {
  setChatOpen(true);
  sendChatMessage(txt);
};

document.getElementById("chatSendBtn").addEventListener("click", () => sendChatMessage());
document.getElementById("chatInput").addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey) {
    e.preventDefault();
    sendChatMessage();
  }
});

// Init
loadStatus();
loadCourses();
loadAssignments();
