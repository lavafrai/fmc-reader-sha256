(() => {
  "use strict";
  const $ = id => document.getElementById(id);
  const esc = text => String(text).replaceAll("&", "&amp;").replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;").replaceAll('"', "&quot;");
  const btn = (action, label, symbol, css = "") =>
    `<button type="button" class="${css}" data-do="${action}">${symbol ? icon(symbol) : ""}${esc(label)}</button>`;
  const tool = (action, label, symbol) =>
    `<button type="button" class="tool" data-do="${action}" title="${label}" aria-label="${label}">${icon(symbol)}</button>`;
  const fileActions = () => btn("new", "Создать", "plus", "primary") + btn("file", "Открыть файл", "upload");
  const supported = isSecureContext && !!navigator.bluetooth?.requestDevice;
  const dialog = $("dialog");
  const progress = $("busy");
  const mdLimit = 256 * 1024;
  let api, state, selected, rename, source;
  let query = "", libraryScroll = 0, previewScroll = 0, textScroll = 0, preview = false;

  function validateName(input) {
    const name = input.value.trim();
    const error = !name ? "Введите название документа."
      : new TextEncoder().encode(name).length > 1024 ? "Сократите название до 1024 байт UTF-8." : "";
    input.setCustomValidity(error);
    if (!error) return true;
    input.focus();
    input.reportValidity();
    return false;
  }
  function modal(title, content, actions, submit) {
    dialog.innerHTML = `<form><h2 id="heading">${esc(title)}</h2>${content}
      <footer>${actions}</footer></form>`;
    dialog.querySelector("form").onsubmit = event => {
      event.preventDefault();
      submit?.();
    };
    if (!dialog.open) dialog.showModal();
    dialog.scrollTop = 0;
    const heading = $("heading");
    if (heading.scrollHeight > heading.clientHeight + 1) {
      const expand = document.createElement("button");
      expand.className = "expand";
      expand.type = "button";
      expand.textContent = "Показать полностью";
      expand.onclick = () => {
        expand.textContent = heading.classList.toggle("expanded") ? "Свернуть" : "Показать полностью";
      };
      heading.after(expand);
    }
    const input = dialog.querySelector("input");
    input?.focus();
    input?.select();
  }
  const cancel = () => btn("close", "Отмена");
  function confirmAction(title, message, label, callback, danger = false) {
    const confirm = `<button type="submit" class="${danger ? "danger" : "primary"}">${esc(label)}</button>`;
    modal(title, `<p>${esc(message)}</p>`, cancel() + confirm, () => {
      dialog.close();
      callback();
    });
    if (danger) dialog.querySelector("button").focus();
  }
  function message(title, details) {
    modal(title, `<p>${esc(details)}</p>`, btn("close", "Понятно", null, "primary"));
  }
  function requestTitle(title, name, submit, hint = "", label = "Сохранить") {
    modal(title, `${hint}<input autofocus id="name" aria-label="Название" maxlength="1024" value="${esc(name)}">`,
      cancel() + `<button type="submit" class="primary">${esc(label)}</button>`, () => {
        if (!validateName($("name"))) return;
        submit($("name").value.trim());
      });
    $("name").oninput = () => $("name").setCustomValidity("");
  }

  // Never apply a pending rename just because a device reconnected.
  function showRename() {
    const doc = state.documents.find(item => item.id === rename.id);
    const same = state.deviceId === rename.deviceId && !!doc;
    const changed = same && doc.titleHash !== rename.titleHash;
    const hint = changed ? `На часах название изменилось на «${doc.title}». Заменить его?`
      : same || state.error ? "" : "Исходный документ недоступен. Название можно скопировать.";
    const message = [state.error, hint].filter(Boolean).join("\n");
    requestTitle("Переименовать", rename.name, value => {
      if (!same) return;
      if (value === doc.title) return action("close");
      rename.sending = true;
      api.rename(doc.id, value);
    }, message ? `<p role="status">${esc(message)}</p>` : "", changed ? "Заменить" : "Сохранить");
    $("name").addEventListener("input", () => { rename.name = $("name").value; });
    if (!same) {
      const footer = dialog.querySelector("footer");
      footer.innerHTML = btn("close", "Закрыть") +
        (state.device ? "" : btn("connect", "Подключить часы", "bluetooth", "primary"));
    }
  }
  function renderBar() {
    const device = state.device
      ? `<span class="device">${icon("watch")}<span>${esc(state.device)}</span></span>` +
        tool("refresh", "Обновить библиотеку", "reset") + tool("disconnect", "Отключить часы", "logout")
      : "";
    const dark = document.body.classList.contains("night");
    $("bar").innerHTML = `${brand()}<div class="grow"></div>${device}
      ${tool("theme", dark ? "Светлая тема" : "Тёмная тема", dark ? "sun" : "moon")}`;
  }
  function landing() {
    const title = supported ? "Документы на часах" : "Bluetooth недоступен";
    const text = supported ? api.openReaderHint
      : !isSecureContext ? "Откройте Reader по HTTPS или на localhost. Черновики можно редактировать и здесь."
      : "Для подключения нужен браузер с Web Bluetooth. Здесь можно создать документ или открыть файл.";
    $("main").innerHTML = `<section class="landing">
      <div class="picture">${art(supported ? "connect" : "offline")}</div>
      <div class="intro"><h1>${title}</h1><p>${text}</p>
      ${supported ? `<div class="actions">${btn("connect", "Подключить", "bluetooth", "primary")}${btn("help", "Инструкция")}</div>` : ""}
      <div class="actions offline">${fileActions()}</div></div></section>`;
  }
  function size(bytes) {
    return bytes < 1024 ? `${bytes} Б`
      : bytes < 1048576 ? `${(bytes / 1024).toFixed(1)} КиБ` : `${(bytes / 1048576).toFixed(2)} МиБ`;
  }
  function number(doc) {
    return state.documents.some(d => d.id !== doc.id && d.title === doc.title) ? ` · №${doc.id}` : "";
  }
  function full() {
    return state.device && state.documents.length >= state.capacity;
  }
  function rows() {
    const matches = state.documents.filter(d => d.title.toLowerCase().includes(query.trim().toLowerCase()));
    $("rows").innerHTML = matches.map(d => `<div class="row" data-id="${d.id}">
      <button data-do="${d.available ? "open" : "menu"}" class="doc">
        ${fileIcon(d.markdown)}<span class="crop"><b>${esc(d.title)}</b>
        <small>${d.markdown ? "Markdown" : "TXT"} · ${size(d.size)}${number(d)}${d.issue ? " · " + esc(d.issue) : ""}</small></span>
      </button>${tool("menu", "Действия с документом" + number(d), "more")}</div>`).join("")
      || `<p class="empty">${query ? "Совпадений нет" : "На часах нет документов"}</p>`;
  }
  function library() {
    $("main").innerHTML = `<section class="library">
      <div class="actions"><h1>Библиотека</h1><small>${state.documents.length} из ${state.capacity}</small>
      <div class="grow"></div>${fileActions()}</div>
      ${full() && !state.hasPendingUpload ? '<p class="full">Все места заняты. Для нового документа удалите один из файлов на часах.</p>' : ""}
      <label class="search">${icon("search")}<input type="search" id="query" value="${esc(query)}" placeholder="Поиск по названию" aria-label="Поиск по названию"></label>
      <div id="rows"></div></section>`;
    $("query").oninput = event => { query = event.target.value; rows(); };
    rows();
    $("main").scrollTop = libraryScroll;
  }
  function documentMenu(doc) {
    selected = doc;
    if (doc.issue) {
      modal(doc.title, `<p><b>${esc(doc.issue)}</b><br>${esc(doc.guidance)}</p>
        <div class="menu">${btn("retry-edits", "Обновить библиотеку", "reset")}
        ${btn("download-base", "Скачать исходник", "download")}</div>`, btn("close", "Закрыть"));
      return;
    }
    const actions = btn("rename", "Переименовать", "edit") +
      btn("format", doc.markdown ? "Считать обычным текстом" : "Считать Markdown", "doc") +
      btn("download", "Скачать", "download") + btn("delete", "Удалить с часов", "trash", "red");
    modal(doc.title, `<p>${doc.markdown ? "Markdown" : "TXT"} · ${size(doc.size)}${number(doc)}</p>
      <div class="menu">${actions}</div>`, btn("close", "Закрыть"));
  }
  function download(doc, text) {
    const link = document.createElement("a");
    link.href = URL.createObjectURL(new Blob([text], {type: "text/plain;charset=utf-8"}));
    link.download = (doc.title.trim() || "Документ").replace(/[\\/:*?"<>|\x00-\x1f]/g, "_") + (doc.markdown ? ".md" : ".txt");
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 30000);
  }
  function editor() {
    preview = false;
    previewScroll = 0;
    source?.dispose();
    const d = state.draft;
    $("main").innerHTML = `<section class="editor">
      <h1 class="sr-only">Редактор документа</h1>
      <div class="toolbar">
        ${tool("back", "Закрыть документ", "back")}
        <input id="title" placeholder="Название" aria-label="Название" maxlength="1024" ${d.id == null ? "" : "readonly"}>
        <div class="actions">
          <select id="format" aria-label="Формат"><option value="md">Markdown</option><option value="txt">TXT</option></select>
          ${tool("preview", "Предпросмотр", "eye")}${tool("export", "Скачать", "download")}
          ${btn("save", "На часы", "save", "primary")}
        </div>
      </div>
      <div id="stale" hidden>${btn("reload", "Обновить с часов", "reset")}</div>
      <div id="preview-limit" role="status" hidden>
        Предпросмотр доступен до 262 144 знаков. Текст можно редактировать и сохранять целиком.
        ${tool("hide-limit", "Скрыть подсказку", "x")}
      </div>
      <textarea id="text" placeholder="Начните писать…" aria-label="Содержимое" spellcheck="false"></textarea>
      <div id="preview" class="prose" tabindex="0" hidden></div>
      <footer><small id="status"></small><div class="grow"></div><small id="length"></small></footer>
    </section>`;
    $("title").value = d.title;
    $("format").value = d.markdown ? "md" : "txt";
    source = new ReaderSource($("text"), d.text, value => {
      if (value === null) {
        $("status").textContent = "Черновик в этой вкладке";
        document.querySelector('[data-do="save"]').disabled = false;
      } else api.edit(value, $("title").value, $("format").value === "md");
    });
    $("text").addEventListener("input", () => { $("preview-limit").hidden = true; });
    $("title").oninput = () => {
      $("title").setCustomValidity("");
      if (source.pending) source.flush();
      else api.edit(source.raw, $("title").value, $("format").value === "md");
    };
    $("format").onchange = () => {
      if (preview) togglePreview(false);
      $("title").oninput();
    };
    if (d.id == null && !d.title) $("title").focus();
    else $("text").focus();
  }

  function updateEditor() {
    const d = state.draft;
    $("title").readOnly = d.id != null;
    if ($("title").value !== d.title) $("title").value = d.title;
    $("format").value = d.markdown ? "md" : "txt";
    $("stale").hidden = !d.canReload;
    $("status").textContent = d.issue ? d.issue : d.stale ? "На часах другая версия"
      : source.pending || d.needsDiscard ? "Черновик в этой вкладке"
      : d.id == null ? "Не отправлено на часы"
      : state.device ? "Сохранено на часах" : "Нет подключения";
    $("length").textContent = `${d.text.length.toLocaleString("ru")} зн.`;
    const save = document.querySelector('[data-do="save"]');
    const label = d.issue ? "Сохранить копию" : state.device ? "На часы" : "Подключить часы";
    if (save.title !== label) {
      save.title = label;
      save.innerHTML = icon(state.device ? "save" : "bluetooth") + label;
    }
    save.disabled = !!state.device && d.id != null && !d.dirty && !source.pending;
    save.hidden = !supported;
  }

  function togglePreview(active) {
    if (active && $("text").textLength > mdLimit) {
      $("preview-limit").hidden = false;
      return;
    }
    if (source.pending) source.flush();
    if (active) textScroll = $("text").scrollTop;
    else previewScroll = $("preview").scrollTop;
    preview = active;
    $("text").hidden = active;
    $("preview").hidden = !active;
    const button = document.querySelector('[data-do="preview"]');
    button.innerHTML = icon(active ? "edit" : "eye");
    button.title = active ? "Редактировать" : "Предпросмотр";
    button.setAttribute("aria-label", button.title);
    if (!active) {
      $("preview").replaceChildren();
      $("text").focus({preventScroll:true});
      $("text").scrollTop = textScroll;
      return;
    }
    const article = document.createElement("article");
    if (state.draft.markdown) article.innerHTML = renderMarkdown(source.raw);
    else {
      article.className = "plain";
      article.textContent = source.raw;
    }
    for (const box of article.querySelectorAll("input[data-at]")) {
      const row = box.parentNode;
      box.setAttribute("aria-label", row.textContent || "Выполнено");
      row.onclick = event => {
        if (event.target.closest("button, input, li") === row) box.click();
      };
      box.onchange = () => {
        const scroll = $("preview").scrollTop;
        source.toggle(Number(box.dataset.at), box.checked);
        $("preview").scrollTop = scroll;
        box.focus({preventScroll:true});
      };
    }
    $("preview").replaceChildren(article);
    $("preview").scrollTop = previewScroll;
    $("preview").focus({preventScroll:true});
  }
  function reportError() {
    if (state.canDiscardUpload) {
      modal("Незавершённая передача", `<p>${esc(state.error)}</p><p>Чтобы отправить текущий текст после отмены, ещё раз нажмите «На часы».</p>`,
        btn("close", "К черновику") + btn("discard-upload", "Отменить прежнюю передачу", null, "danger"));
      return;
    }
    const fullDraft = state.draft && state.draft.id == null && full();
    const conflict = state.conflict && state.draft && state.device;
    const actions = fullDraft ? btn("export", "Скачать черновик", "download", "primary")
      : conflict ? btn("copy", "Сохранить копию", "copy", "primary") : "";
    modal(state.conflict ? "Документ изменился" : "Не удалось выполнить действие",
      `<p>${esc(state.error)}</p>`, btn("close", "Закрыть") + actions);
  }

  function render(next) {
    const prev = state;
    state = next;
    if (!prev || state.device !== prev.device || !!prev.draft !== !!state.draft) renderBar();
    if ($("rows")) libraryScroll = $("main").scrollTop;
    if (prev?.draft && !state.draft) {
      source.dispose();
      source = null;
    }
    if (state.draft) {
      if (!prev?.draft || prev.draft.key !== state.draft.key) editor();
      updateEditor();
    } else if (state.device) {
      if (!state.busy || !$("rows")) library();
    } else if (prev?.draft || prev?.device || !prev) {
      query = "";
      selected = null;
      libraryScroll = 0;
      landing();
    }
    if (state.busy) {
      $("operation").textContent = state.code ? "Сверьте код на часах" : state.busy;
      $("pair").innerHTML = (state.code ? `<strong>${esc(state.code)}</strong>` : "")
        + (state.busyHint ? `<p>${esc(state.busyHint)}</p>` : "");
      const meter = progress.querySelector("progress");
      if (state.progress == null) meter.removeAttribute("value");
      else meter.value = state.progress;
      const finishing = state.saving ? "Завершаем запись…" : "Проверяем документ…";
      $("percent").textContent = state.progress == null ? "" : state.progress === 99 ? finishing : `${state.progress} %`;
      progress.querySelector("button").hidden = !state.canCancel;
      if (!progress.open) progress.showModal();
      return;
    }
    progress.close();
    if (rename) {
      const applied = rename.sending && state.documents.some(d => d.id === rename.id && d.title === rename.name.trim());
      if (applied && !state.error) {
        rename = null;
        dialog.close();
      } else {
        rename.sending = false;
        showRename();
      }
    } else if (state.error && (state.error !== prev?.error || prev?.busy)) reportError();
  }

  function action(name) {
    const d = state.draft;
    const pending = source?.pending;
    if (pending && name !== "preview" && name !== "hide-limit") source.flush();
    switch (name) {
      case "theme": document.body.classList.toggle("night"); renderBar(); break;
      case "help": message("Подключение", `Включите Bluetooth. ${api.openReaderHint} Нажмите «Подключить», выберите CMF Watch Pro 2 и сверьте код. Если часы заняты другим устройством, откройте Reader на том же телефоне, что и Nothing X.`); break;
      case "connect": api.connect(); break;
      case "disconnect": api.disconnect(); break;
      case "refresh": api.refresh(); break;
      case "cancel": api.cancel(); break;
      case "close": rename = null; dialog.close(); break;
      case "discard-upload": dialog.close(); api.discardUpload(); break;
      case "new":
      case "file":
        if (full() && !state.hasPendingUpload) message("Библиотека заполнена", "Удалите один из документов с часов или отключитесь, чтобы поработать с файлом без отправки.");
        else if (name === "new") api.create();
        else $("file").click();
        break;
      case "rename":
        rename = {id:selected.id, deviceId:state.deviceId, titleHash:selected.titleHash, name:selected.title};
        showRename();
        break;
      case "format": dialog.close(); api.format(selected.id, !selected.markdown); break;
      case "retry-edits": dialog.close(); api.refresh(); break;
      case "download-base": {
        const doc = selected;
        confirmAction("Скачать исходник?",
          `В копию «${doc.title}» не попадут отметки, сделанные на часах. Документ на часах останется без изменений.`,
          "Скачать", () => api.downloadBase(doc.id, text => download({...doc, title:doc.title + " (исходник)"}, text)));
        break;
      }
      case "download": {
        const doc = selected;
        dialog.close();
        api.download(doc.id, text => download(doc, text));
        break;
      }
      case "delete":
        confirmAction("Удалить с часов?" + number(selected),
          `Документ, его отметки и закладки будут удалены без возможности восстановления.\n\n«${selected.title}»`,
          "Удалить", () => api.delete(selected.id), true);
        break;
      case "preview": togglePreview(!preview); break;
      case "hide-limit": $("preview-limit").hidden = true; break;
      case "export":
        dialog.close();
        download(d, source.raw);
        break;
      case "reload":
        if (pending || d.dirty) confirmAction("Загрузить с часов?", "Правки в черновике будут потеряны. Скачайте его, если хотите оставить копию.",
          "Загрузить", api.reloadDraft, true);
        else api.reloadDraft();
        break;
      case "back":
        if (pending || d.needsDiscard) confirmAction("Закрыть без сохранения?", "Изменения в черновике будут потеряны.", "Закрыть", api.dismiss, true);
        else api.dismiss();
        break;
      case "copy":
        requestTitle("Сохранить копию", d.title + " (копия)", title => {
          dialog.close();
          api.save(title, d.markdown, true);
        });
        break;
      case "save":
        if (!state.device) api.connect();
        else if (d.issue) action("copy");
        else if (!pending && d.formatOnly) api.save(d.title, d.markdown, false);
        else if (d.id != null) confirmAction("Заменить на часах?",
          `«${d.title}»\n\nПри изменении текста могут сброситься закладки и место чтения.`,
          "Сохранить", () => api.save(d.title, d.markdown, false));
        else if (validateName($("title"))) api.save($("title").value, d.markdown, false);
        break;
    }
  }
  function start(controller) {
    api = controller;
    document.body.classList.toggle("night", matchMedia("(prefers-color-scheme: dark)").matches);
    dialog.oncancel = () => { rename = null; };
    dialog.onclose = () => { if (state.error) api.clearError(); };
    progress.oncancel = event => { event.preventDefault(); if (state.canCancel) api.cancel(); };
    document.addEventListener("click", event => {
      const button = event.target.closest("button");
      if (!button) return;
      if (button.dataset.url) return message("Ссылка", button.dataset.url);
      const name = button.dataset.do;
      if (!name) return;
      if (name === "menu" || name === "open") {
        const id = Number(button.closest("[data-id]").dataset.id);
        const doc = state.documents.find(d => d.id === id);
        return name === "menu" ? documentMenu(doc) : api.open(doc.id);
      }
      action(name);
    });
    $("file").onchange = event => {
      const file = event.target.files[0];
      event.target.value = "";
      if (!file) return;
      if (file.size > api.limit) return message("Файл слишком большой", `Выберите документ до ${size(api.limit)}.`);
      api.importFile(file.name, file);
    };
    window.addEventListener("beforeunload", e => {
      if (source?.pending || state?.draft?.needsDiscard || state?.busy || rename) {
        e.preventDefault();
        e.returnValue = true;
      }
    });
    document.addEventListener("keydown", event => {
      if (dialog.open || progress.open || !state.draft) return;
      if ((event.ctrlKey || event.metaKey) && event.code === "KeyS") {
        event.preventDefault();
        document.querySelector(supported ? '[data-do="save"]' : '[data-do="export"]').click();
      }
    });
  }
  window.ReaderUi = {
    start, render,
    failed() {
      $("main").innerHTML = '<p>Не удалось загрузить Reader. Откройте страницу через HTTP-сервер и обновите её.</p>';
    }
  };
})();
