// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-01
// タブ・ファイル・検索と置換・マクロ・ズームを管理する

import { t } from "./i18n.js";
import { createMarkdown, escapeHTML } from "./markdown.js";
import { defaultPreferences, preferences, savePreferences, shortcutAction } from "./settings.js";
import { app, basename, confirmAction, displayError, getCurrentWindow, getElement, invoke, open, save, setMessage, setTranslatedMessage } from "./workspace.js";

/// ワークスペースごとに左ペインの幅を復元し、ドラッグとキーボードで調整できるようにする
export function bindSidebarResizer(container, handle, preferenceKey, onSaveError) {
  let pointerId = null;
  function setWidth(requestedWidth) {
    const available = container.clientWidth || app.clientWidth;
    const maximum = available > 0 ? Math.max(150, Math.min(420, available - 270)) : 420;
    const numericWidth = Number(requestedWidth);
    const width = Math.round(Math.min(maximum, Math.max(150,
      Number.isFinite(numericWidth) ? numericWidth : defaultPreferences[preferenceKey])));
    preferences[preferenceKey] = width;
    container.style.setProperty("--sidebar-width", `${width}px`);
    handle.setAttribute("aria-valuenow", String(width));
    handle.setAttribute("aria-valuemax", String(maximum));
  }
  async function persistWidth() {
    try {
      await savePreferences();
    } catch (error) {
      onSaveError(error);
    }
  }
  function finishResize(event) {
    if (event.pointerId !== pointerId) return;
    pointerId = null;
    container.classList.remove("sidebar-resizing");
    handle.classList.remove("dragging");
    persistWidth();
  }
  setWidth(preferences[preferenceKey]);
  handle.addEventListener("pointerdown", (event) => {
    if (event.button !== 0 || pointerId !== null) return;
    event.preventDefault();
    pointerId = event.pointerId;
    container.classList.add("sidebar-resizing");
    handle.classList.add("dragging");
    handle.setPointerCapture(pointerId);
  });
  handle.addEventListener("pointermove", (event) => {
    if (event.pointerId === pointerId) setWidth(event.clientX - container.getBoundingClientRect().left);
  });
  for (const event of ["pointerup", "pointercancel", "lostpointercapture"]) {
    handle.addEventListener(event, finishResize);
  }
  handle.addEventListener("keydown", (event) => {
    const width = preferences[preferenceKey];
    const values = { ArrowLeft: width - 16, ArrowRight: width + 16, Home: 150, End: 420 };
    if (!Object.hasOwn(values, event.key)) return;
    event.preventDefault();
    setWidth(values[event.key]);
    persistWidth();
  });
  if (typeof ResizeObserver === "function") {
    new ResizeObserver(() => {
      if (container.clientWidth > 0) setWidth(preferences[preferenceKey]);
    }).observe(container);
  }
}

/// エディタを初期化し、別画面から使う文書操作だけを公開する
export function createEditor(onPageChanged) {
  let tabs = [];
  let activeTabId = 0;
  let currentDirectory = "";
  let folderEntries = [];
  let macroRecording = false;
  let macroOperations = [];
  let lastMacroText = "";
  let searchTerm = "";
  let searchIndex = -1;
  let lastCaptureMode = "";
  let lastSourceCapture = null;
  let lastPreviewCapture = null;
  let isComposing = false;
  let pendingInputType = "";
  let editorResizeObserver = null;

  const editor = getElement("editor");
  const previewContent = getElement("preview-content");
  const editorSurface = getElement("edit-surface");
  const workspace = getElement("workspace");
  const sidebarResizer = getElement("sidebar-resizer");
  const previewSurface = getElement("preview-surface");
  const lineNumbers = getElement("line-numbers");
  const highlight = getElement("highlight");
  const headingPanel = getElement("heading-panel");
  const fileList = getElement("file-list");
  const searchInput = getElement("search-input");
  const replaceInput = getElement("replace-input");

  const { collectHeadings, renderHeadings, renderMarkdown, handlePreviewLink, exportHTML } = createMarkdown({
    activeTab, openPath, revealSourceHeading,
  });

  /// 目次で選んだ見出しの位置を編集欄へ表示する
  function revealSourceHeading(heading) {
    editor.focus();
    editor.setSelectionRange(heading.offset, heading.offset + heading.title.length);
    editor.scrollTop = Math.max(0, (heading.line - 2) * lineHeight());
  }

  /// 新しい空文書をタブ配列へ加え、そのタブを編集対象にする
  /// 無題文書は保存先を持たず、最初の保存時にネイティブ保存ダイアログを表示する
  function createTab() {
    const tab = { id: Date.now() + Math.random(), path: null, text: "", savedText: "", lineEnding: "\n", lineEndingLabel: "LF", info: null, preview: false, selectionStart: 0, selectionEnd: 0 };
    tabs.push(tab);
    activeTabId = tab.id;
    renderAll();
    editor.focus();
  }

  /// IDに一致するタブを返し、終了済みIDや未初期化状態を安全に扱う
  /// 呼び出し側はnullを確認してから文書状態を変更する
  function activeTab() {
    return tabs.find((tab) => tab.id === activeTabId) ?? null;
  }

  /// 現在の本文、保存状態、見出し、ファイル情報をまとめて画面へ反映する
  /// タブ単位のプレビュー状態を切り替え、表示中の文書へ操作対象を揃える
  function renderAll() {
    renderTabs();
    const tab = activeTab();
    if (!tab) {
      editor.value = "";
      editorSurface.classList.remove("hidden");
      previewSurface.classList.add("hidden");
      applyZoomStyles();
      renderHeadings("");
      updateInsertMenuState();
      updateStatus();
      return;
    }
    editor.value = tab.text;
    editorSurface.classList.toggle("hidden", tab.preview);
    previewSurface.classList.toggle("hidden", !tab.preview);
    onPageChanged(Boolean(tab.preview));
    updateInsertMenuState();
    applyZoomStyles();
    if (tab.preview) renderMarkdown(tab);
    renderOverlay();
    renderHeadings(tab.text);
    updateStatus();
  }

  /// 現在のタブに合わせて挿入メニューの有効状態を更新する
  /// 編集タブでは操作を有効にし、Markdownレンダリング中はメニューを閉じて無効にする
  function updateInsertMenuState() {
    const canEdit = Boolean(activeTab() && !activeTab().preview);
    getElement("insert-menu-toggle").disabled = !canEdit;
    if (!canEdit) closeInsertMenu();
  }

  /// 挿入ポップアップを閉じ、アクセシビリティ状態と表示を同期する
  /// 日時やテキストを選んだ後に編集本文へ戻りやすい状態を保つ
  function closeInsertMenu() {
    getElement("insert-menu-panel").classList.add("hidden");
    getElement("insert-menu-toggle").setAttribute("aria-expanded", "false");
  }

  /// 挿入ポップアップの表示を反転し、編集モードで選べる項目を表示する
  /// プレビュー中やタブ未選択時はメニューを開かない
  function toggleInsertMenu() {
    if (!activeTab() || activeTab().preview) return;
    const panel = getElement("insert-menu-panel");
    const open = panel.classList.toggle("hidden") === false;
    getElement("insert-menu-toggle").setAttribute("aria-expanded", String(open));
  }

  /// 編集領域とMarkdown領域の倍率を独立して画面へ反映する
  /// 編集側では文字・行間・行番号・ルーラを揃え、レンダリング側では本文全体の寸法を調整する
  function applyZoomStyles() {
    const root = document.documentElement;
    const editorScale = normalizeZoomPercent(preferences.editorZoom) / 100;
    const previewScale = normalizeZoomPercent(preferences.previewZoom) / 100;
    root.style.setProperty("--agent-text-size", (16 * normalizeZoomPercent(preferences.agentZoom) / 100) + "px");
    root.style.setProperty("--editor-size", `${13 * editorScale}px`);
    root.style.setProperty("--editor-line", `${22 * editorScale}px`);
    root.style.setProperty("--line-number-size", `${12 * editorScale}px`);
    root.style.setProperty("--gutter-width", `${45 * editorScale}px`);
    root.style.setProperty("--line-number-padding", `${8 * editorScale}px`);
    root.style.setProperty("--editor-padding-top", `${10 * editorScale}px`);
    root.style.setProperty("--editor-padding-inline", `${14 * editorScale}px`);
    root.style.setProperty("--editor-padding-bottom", `${24 * editorScale}px`);
    root.style.setProperty("--ruler-size", `${10 * editorScale}px`);
    root.style.setProperty("--ruler-line-height", `${23 * editorScale}px`);
    root.style.setProperty("--ruler-height", `${24 * editorScale}px`);
    root.style.setProperty("--preview-size", `${14 * previewScale}px`);
    root.style.setProperty("--preview-code-size", `${12 * previewScale}px`);
    root.style.setProperty("--preview-padding-block", `${26 * previewScale}px`);
    root.style.setProperty("--preview-padding-inline", `${36 * previewScale}px`);
    root.style.setProperty("--preview-padding-bottom", `${80 * previewScale}px`);
    root.style.setProperty("--preview-max-width", `${980 * previewScale}px`);
    getElement("ruler").style.setProperty("--character-width", `${characterWidth()}px`);
    renderRuler();
    updateZoomControls();
  }

  /// 設定値を50〜200%の10%刻みに整え、画面で使う倍率へ丸める
  /// 保存済み設定とボタン操作で同じ倍率範囲を使う
  function normalizeZoomPercent(value) {
    const numericValue = Number(value);
    if (!Number.isFinite(numericValue)) return 100;
    return Math.min(200, Math.max(50, Math.round(numericValue / 10) * 10));
  }

  /// 表示中の領域に対応する倍率・操作説明・境界ボタンの状態を更新する
  /// 編集とMarkdownの倍率を別々に保ちながら、現在の操作先を表示する
  function activeZoomKey() {
    if (app.classList.contains("showing-agent")) return "agentZoom";
    return activeTab()?.preview ? "previewZoom" : "editorZoom";
  }

  function updateZoomControls() {
    const key = activeZoomKey();
    const percent = normalizeZoomPercent(preferences[key]);
    const mode = key === "agentZoom" ? t("AI対話") : key === "previewZoom" ? t("Markdownレンダリング") : t("編集領域");
    getElement("zoom-controls").setAttribute("aria-label", t("{mode}の表示倍率", { mode }));
    getElement("zoom-reset").textContent = `${percent}%`;
    getElement("zoom-reset").setAttribute("aria-label", t("{mode}の表示倍率 {percent}%。押すと100%に戻します", { mode, percent }));
    getElement("zoom-reset").title = t("表示倍率を100%に戻す（⌘0 / Ctrl+0）");
    getElement("zoom-out").disabled = percent <= 50;
    getElement("zoom-in").disabled = percent >= 200;
    getElement("zoom-reset").disabled = percent === 100;
  }

  /// 現在の領域だけ倍率を変更し、次回起動にも設定を引き継ぐ
  /// 画面を作り直さずCSS変数を更新し、プレビューのスクロール位置や本文の選択状態を保つ
  async function changeActiveZoom(delta) {
    const key = activeZoomKey();
    const current = normalizeZoomPercent(preferences[key]);
    const next = normalizeZoomPercent(current + delta);
    if (next === current) return;
    preferences[key] = next;
    try {
      await savePreferences();
    } catch (error) {
      setTranslatedMessage("表示倍率を保存できません: {error}", { error });
    }
    applyZoomStyles();
    if (key !== "agentZoom") renderOverlay();
  }

  /// 現在表示している編集・Markdown領域の倍率を100%へ戻す
  /// もう一方の領域に保存した倍率は維持する
  async function resetActiveZoom() {
    const key = activeZoomKey();
    if (normalizeZoomPercent(preferences[key]) === 100) return;
    preferences[key] = 100;
    try {
      await savePreferences();
    } catch (error) {
      setTranslatedMessage("表示倍率を保存できません: {error}", { error });
    }
    applyZoomStyles();
    if (key !== "agentZoom") renderOverlay();
  }

  /// CommandまたはControlと+・-・0の組み合わせで現在の領域を拡大縮小する
  /// ネイティブWebViewのページ倍率操作を抑え、アプリ内の本文倍率へ割り当てる
  function handleZoomShortcut(event) {
    if (!(event.metaKey || event.ctrlKey) || event.altKey || document.querySelector("dialog[open]")) return false;
    if (event.key === "+" || event.key === "=" && event.shiftKey || event.code === "NumpadAdd") {
      event.preventDefault();
      changeActiveZoom(10);
      return true;
    }
    if (event.key === "-" || event.key === "_" || event.code === "NumpadSubtract") {
      event.preventDefault();
      changeActiveZoom(-10);
      return true;
    }
    if (event.key === "0" && !event.shiftKey) {
      event.preventDefault();
      resetActiveZoom();
      return true;
    }
    return false;
  }

  /// 開いているタブをファイル名・変更状態付きで描画する
  /// タブ選択は本文の保存済みカーソル位置も復元して編集を続けやすくする
  function renderTabs() {
    const strip = getElement("tab-strip");
    strip.replaceChildren();
    for (const tab of tabs) {
      const button = document.createElement("button");
      button.className = `tab ${tab.id === activeTabId ? "active" : ""}`;
      const title = tab.path || tab.suggestedPath ? basename(tab.path ?? tab.suggestedPath) : tab.replyPreview ? (tab.replyName || t("回答プレビュー")) : t("無題");
      button.title = tab.path ?? tab.suggestedPath ?? (tab.replyPreview ? title : t("新規文書"));
      const name = document.createElement("span");
      name.textContent = title;
      const dirty = document.createElement("span");
      dirty.className = "dirty-mark";
      dirty.textContent = tab.text === tab.savedText ? "" : "●";
      const close = document.createElement("span");
      close.className = "tab-close";
      close.textContent = "×";
      close.title = t("タブを閉じる");
      button.append(name, dirty, close);
      button.addEventListener("click", (event) => {
        const target = event.target;
        if (target === close) closeTab(tab.id);
        else activateTab(tab.id);
      });
      button.addEventListener("contextmenu", (event) => { event.preventDefault(); void copyTabPath(tab); });
      strip.append(button);
    }
    const add = document.createElement("button");
    add.className = "tab-add";
    add.textContent = "+";
    add.title = t("新しいタブ");
    add.addEventListener("click", createTab);
    strip.append(add);
  }

  /// 指定タブへ切り替え、以前の編集カーソルと選択範囲を本文へ戻す
  /// 切り替え前の範囲は現在タブの状態へ保持され、戻ったとき同じ位置から再開する
  function activateTab(id) {
    const previous = activeTab();
    if (previous) {
      previous.selectionStart = editor.selectionStart;
      previous.selectionEnd = editor.selectionEnd;
    }
    activeTabId = id;
    renderAll();
    const current = activeTab();
    if (current && !current.preview) editor.setSelectionRange(current.selectionStart, current.selectionEnd);
  }

  /// 未保存の文書を確認しながら閉じ、残るタブを選択して表示する
  /// 保存を選んだ場合は書き込み成功後に閉じ、キャンセル時はタブ状態を維持する
  async function closeTab(id) {
    const tab = tabs.find((item) => item.id === id);
    if (!tab) return;
    if (tab.text !== tab.savedText) {
      const answer = await confirmAction(t("{name} に未保存の変更があります。保存しますか？", { name: tab.path ? basename(tab.path) : t("無題") }), "保存", "保存しない");
      if (answer && !(await saveTab(tab))) return;
      if (!answer && !await confirmAction(t("変更を破棄してタブを閉じますか？"), "変更を破棄")) return;
    }
    tabs = tabs.filter((item) => item.id !== id);
    if (activeTabId === id) activeTabId = tabs.at(-1)?.id ?? 0;
    renderAll();
  }

  /// ネイティブファイル選択画面から選ばれたテキストをタブとして読み込む
  /// すでに同じパスが開かれていれば既存タブへ切り替え、重複文書を作らない
  async function openFiles(paths) {
    const selected = paths ?? await open({ multiple: true, directory: false, title: t("テキストファイルを開く") });
    if (!selected) return;
    for (const path of Array.isArray(selected) ? selected : [selected]) await openPath(path);
  }

  /// RustコマンドでUTF-8ファイルを開き、本文・更新情報・親フォルダーを設定する
  /// UTF-8検査に失敗したファイルは通知し、同時に選択した残りのファイルを続けて処理する
  async function openPath(path) {
    const existing = tabs.find((tab) => tab.path === path);
    if (existing) {
      activateTab(existing.id);
      return;
    }
    try {
      const [diskText, info] = await invoke("read_text_file", { path });
      const ending = detectLineEnding(diskText);
      const text = diskText.replace(/\r\n|\r/g, "\n");
      const tab = { id: Date.now() + Math.random(), path, text, savedText: text, lineEnding: ending.value, lineEndingLabel: ending.label, info, preview: isMarkdownPath(path), selectionStart: 0, selectionEnd: 0 };
      tabs.push(tab);
      activeTabId = tab.id;
      await loadDirectory(parentPath(path));
      renderAll();
      if (!tab.preview) editor.focus();
    } catch (error) {
      setMessage(`${basename(path)}: ${displayError(error)}`);
    }
  }

  /// Gitの無視設定を開き、未作成の場合は保存まではディスクへ書かない
  async function openGitIgnore(path, exists) {
    if (exists) {
      await openPath(path);
      return;
    }
    const existing = tabs.find((tab) => tab.suggestedPath === path || tab.path === path);
    if (existing) {
      activateTab(existing.id);
      return;
    }
    createTab();
    activeTab().suggestedPath = path;
    renderAll();
  }

  const savingTabs = new WeakSet();

  /// 現在文書を保存し、初回保存ではネイティブ保存ダイアログでパスを決める
  /// 書き込み成功後に保存本文とディスク情報を更新し、失敗時は変更状態を保つ
  async function saveTab(tab = activeTab(), destination = null) {
    if (!tab || savingTabs.has(tab)) return false;
    savingTabs.add(tab);
    let path = destination ?? tab.path;
    try {
      if (!path) {
        path = await save({ title: t("保存先を選択"), defaultPath: tab.suggestedPath ?? (tab.replyPreview ? (tab.replyName || "Reply.md") : "Untitled.txt") });
        if (!path) return false;
      }
      const same = tab.path && (path === tab.path
        || await invoke("same_file_path", { sourcePath: tab.path, destinationPath: path }));
      const text = tab.text;
      const serialized = text.replace(/\n/g, tab.lineEnding);
      const createOnly = !!tab.suggestedPath && (path === tab.suggestedPath
        || await invoke("same_file_path", { sourcePath: tab.suggestedPath, destinationPath: path }));
      const info = await invoke("write_text_file", { path, content: serialized, expected: same ? tab.info : null, createOnly });
      tab.path = path;
      tab.suggestedPath = undefined;
      tab.savedText = text;
      tab.info = info;
      tab.lineEndingLabel = detectLineEnding(serialized).label;
      await loadDirectory(parentPath(path));
      renderAll();
      setTranslatedMessage("UTF-8（BOMなし）で保存しました");
      return true;
    } catch (error) {
      setTranslatedMessage("保存できません: {error}", { error });
      return false;
    } finally {
      savingTabs.delete(tab);
    }
  }

  /// 現在の本文を別のファイル名へ書き出し、成功時にそのパスを文書へ設定する
  /// 保存ダイアログを閉じた場合は既存の保存先と変更状態をそのまま保つ
  async function saveAs() {
    const tab = activeTab();
    if (!tab) return;
    const chosen = await save({ title: t("別名で保存"), defaultPath: tab.path ? basename(tab.path) : tab.replyPreview ? (tab.replyName || "Reply.md") : "Untitled.txt" });
    if (!chosen) return;
    await saveTab(tab, chosen);
  }

  /// ディレクトリ一覧をRustから取得し、表示順を適用してファイルペインを更新する
  /// 起動時の設定から決めた場所と、開いた文書の親フォルダーの両方に対応する
  async function loadDirectory(path) {
    const destination = String(path ?? "");
    if (!destination) return;
    if (currentDirectory && currentDirectory !== destination) {
      preferences.previousDirectory = currentDirectory;
      try { await savePreferences(); }
      catch (error) { setTranslatedMessage("前のフォルダーを保存できません: {error}", { error }); }
    }
    currentDirectory = destination;
    try {
      folderEntries = await invoke("list_directory", { path: destination });
      renderFileList();
    } catch (error) {
      folderEntries = [];
      renderFileList();
      setMessage(displayError(error));
    }
  }

  /// ファイル・フォルダーを種類、選択した並び順、名前の順に画面へ配置する
  /// フォルダーはファイルより前へ置き、項目のtitleへサイズと更新日時を含める
  function renderFileList() {
    const sortSelect = getElement("sort-mode");
    sortSelect.value = preferences.sortMode;
    getElement("directory-name").textContent = currentDirectory;
    renderFolderNavigation();
    const sorted = [...folderEntries].sort((a, b) => {
      if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
      const mode = preferences.sortMode;
      if (mode === "modified-new") return b.modifiedMs - a.modifiedMs || a.name.localeCompare(b.name);
      if (mode === "modified-old") return a.modifiedMs - b.modifiedMs || a.name.localeCompare(b.name);
      if (mode === "size-large") return b.size - a.size || a.name.localeCompare(b.name);
      if (mode === "size-small") return a.size - b.size || a.name.localeCompare(b.name);
      return a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" });
    });
    fileList.replaceChildren();
    for (const entry of sorted) {
      const button = document.createElement("button");
      button.className = "file-item";
      button.title = `${entry.isDir ? t("フォルダー") : formatBytes(entry.size)} · ${formatDate(entry.modifiedMs)}\n${entry.path}`;
      const icon = document.createElement("span");
      icon.textContent = entry.isDir ? "▸" : fileGlyph(entry.extension);
      const label = document.createElement("span");
      label.textContent = entry.name;
      button.append(icon, label);
      button.addEventListener("dblclick", () => entry.isDir ? loadDirectory(entry.path) : openPath(entry.path));
      fileList.append(button);
    }
  }

  /// 前のフォルダーと最大5件のお気に入りをドロップダウンへ表示する
  /// 項目には完全なパスを保持し、同名フォルダーもtitle属性から判別できるようにする
  function renderFolderNavigation() {
    const select = getElement("folder-jump");
    const button = getElement("bookmark-folder");
    select.replaceChildren(new Option(t("移動先…"), ""));
    let hasDestination = false;
    if (preferences.previousDirectory && preferences.previousDirectory !== currentDirectory) {
      const group = document.createElement("optgroup");
      group.label = t("前のフォルダー");
      group.append(createFolderOption(preferences.previousDirectory, t("前: {name}", { name: basename(preferences.previousDirectory) })));
      select.append(group);
      hasDestination = true;
    }
    const favorites = Array.isArray(preferences.favoriteDirectories) ? preferences.favoriteDirectories : [];
    if (favorites.length) {
      const group = document.createElement("optgroup");
      group.label = t("お気に入り（最大5件）");
      for (const path of favorites) group.append(createFolderOption(path, `★ ${basename(path)}`));
      select.append(group);
      hasDestination = true;
    }
    if (!hasDestination) {
      const empty = new Option(t("移動先がありません"), "");
      empty.disabled = true;
      select.add(empty);
    }
    select.disabled = !hasDestination;
    const isSaved = favorites.includes(currentDirectory);
    button.classList.toggle("saved", isSaved);
    button.setAttribute("aria-pressed", String(isSaved));
    button.title = isSaved
      ? t("お気に入り登録済み。もう一度押してもFIFO順を保ちます（最大5件）")
      : t("現在のフォルダーをお気に入りへ登録（最大5件、古い登録から入れ替え）");
  }

  /// フォルダーパスと表示名を持つ安全な選択肢を作成する
  /// 表示名はtextContent相当で設定し、完全なパスは選択値とツールチップへ保持する
  function createFolderOption(path, label) {
    const option = document.createElement("option");
    option.value = path;
    option.textContent = label;
    option.title = path;
    return option;
  }

  /// 現在のフォルダーが未登録の場合だけFIFO末尾へ追加し、最大5件を保存する
  /// すでに登録済みなら順序と件数を変えず、利用者へ登録状態を知らせる
  async function addCurrentFolderFavorite() {
    if (!currentDirectory) return;
    const favorites = Array.isArray(preferences.favoriteDirectories) ? preferences.favoriteDirectories : [];
    if (favorites.includes(currentDirectory)) return setTranslatedMessage("このフォルダーはすでにお気に入りに登録されています");
    const nextFavorites = [...favorites, currentDirectory].slice(-5);
    const previousFavorites = preferences.favoriteDirectories;
    preferences.favoriteDirectories = nextFavorites;
    try { await savePreferences(); }
    catch (error) {
      preferences.favoriteDirectories = previousFavorites;
      return setTranslatedMessage("お気に入りを保存できません: {error}", { error });
    }
    renderFolderNavigation();
    setTranslatedMessage("フォルダーをお気に入りに登録しました");
  }

  /// ドロップダウンで選ばれたフォルダーへ移動し、選択表示を初期状態へ戻す
  /// 履歴の更新と一覧の取得は共通のloadDirectoryへ任せる
  function navigateFromFolderJump(event) {
    const select = event.currentTarget;
    const destination = select.value;
    select.value = "";
    if (destination) void loadDirectory(destination);
  }

  /// 一行内のコメント範囲を調べ、複数行に続く記号の状態を次の行へ渡す
  /// 引用符の内側にある記号を読み飛ばし、#見出しやURLの//をコメント色に含めない
  function commentRangesForLine(line, state) {
    const ranges = [];
    const leading = line.length - line.trimStart().length;
    let index = 0;
    while (index < line.length) {
      if (state.block) {
        const close = line.indexOf("*/", index);
        if (close < 0) { ranges.push({ start: index, end: line.length }); return ranges; }
        ranges.push({ start: index, end: close + 2 });
        state.block = false;
        index = close + 2;
        continue;
      }
      if (state.triple) {
        const close = line.indexOf(state.triple, index);
        if (close < 0) { ranges.push({ start: index, end: line.length }); return ranges; }
        ranges.push({ start: index, end: close + state.triple.length });
        index = close + state.triple.length;
        state.triple = "";
        continue;
      }
      if (state.quote) {
        if (line[index] === "\\") { index += 2; continue; }
        if (line[index] === state.quote) state.quote = "";
        index += 1;
        continue;
      }
      const startsLineComment = line.startsWith("//", index) && (index === leading || /\s/.test(line[index - 1] ?? ""));
      if (startsLineComment) {
        ranges.push({ start: index, end: line.length });
        break;
      }
      if (line.startsWith("/*", index)) {
        const close = line.indexOf("*/", index + 2);
        if (close < 0) { ranges.push({ start: index, end: line.length }); state.block = true; return ranges; }
        ranges.push({ start: index, end: close + 2 });
        index = close + 2;
        continue;
      }
      const triple = ["'''", '"""', "’’’"].find((marker) => line.startsWith(marker, index));
      if (triple) {
        const close = line.indexOf(triple, index + triple.length);
        if (close < 0) { ranges.push({ start: index, end: line.length }); state.triple = triple; return ranges; }
        ranges.push({ start: index, end: close + triple.length });
        index = close + triple.length;
        continue;
      }
      if (line[index] === "'" || line[index] === '"' || line[index] === "`") {
        state.quote = line[index];
        index += 1;
        continue;
      }
      index += 1;
    }
    if (state.quote !== "`") state.quote = "";
    return ranges;
  }

  /// 検出した見出しとコメントだけへ色を付け、折り返し行と論理行番号を同期する
  /// #見出し候補外のプリプロセッサ行や文字列中のURLを通常色に保ち、表示高を番号へ反映する
  function renderOverlay() {
    const text = editor.value;
    const lines = text.split("\n");
    const headingLines = new Set(collectHeadings(text).map((heading) => heading.line));
    const lexicalState = { block: false, triple: "", quote: "" };
    highlight.innerHTML = lines.map((line, index) => {
      const ranges = preferences.highlightComments ? commentRangesForLine(line, lexicalState) : [];
      let renderedLine = "";
      let position = 0;
      for (const range of ranges) {
        renderedLine += escapeHTML(line.slice(position, range.start));
        renderedLine += `<span class="comment-token">${escapeHTML(line.slice(range.start, range.end))}</span>`;
        position = range.end;
      }
      renderedLine += escapeHTML(line.slice(position));
      if (!ranges.length && headingLines.has(index + 1)) renderedLine = `<span class="heading-token">${renderedLine || "&#8203;"}</span>`;
      return `<span class="source-line">${renderedLine || "&#8203;"}</span>`;
    }).join("");
    highlight.style.transform = `translate(${-editor.scrollLeft}px, ${-editor.scrollTop}px)`;
    const renderedLines = Array.from(highlight.querySelectorAll(".source-line"));
    lineNumbers.innerHTML = renderedLines.map((line, index) => {
      const height = Math.max(lineHeight(), line.getBoundingClientRect().height);
      return `<span class="line-number-row" style="height:${height}px">${index + 1}</span>`;
    }).join("");
    lineNumbers.scrollTop = editor.scrollTop;
    renderRuler();
  }

  /// 本文領域のサイズ変更通知を受け、折り返し行と行番号を最新レイアウトへ合わせる
  /// ResizeObserverから呼ばれ、折り返しに影響する幅変更を画面へ反映する
  function handleEditorResize() {
    renderOverlay();
  }

  /// 本文編集欄を監視し、左ペインのドラッグやウィンドウ幅変更を検出する
  /// 現行のWebViewにResizeObserverがある場合、編集領域の寸法変更を行表示へ反映する
  function observeEditorResize() {
    if (typeof ResizeObserver !== "function") return;
    editorResizeObserver = new ResizeObserver(handleEditorResize);
    editorResizeObserver.observe(editor);
  }

  /// 等幅フォントの半角文字幅を基準に水平ルーラを作る
  /// 表示幅を画面に合わせて制限し、長いファイルでもDOM要素数を過剰に増やさない
  function renderRuler() {
    const rulerRow = getElement("ruler-row");
    rulerRow.classList.toggle("hidden", !preferences.ruler);
    const ruler = getElement("ruler");
    const count = Math.min(300, Math.ceil(editor.clientWidth / characterWidth()) + 20);
    ruler.innerHTML = Array.from({ length: count }, (_, index) => `<span class="ruler-mark ${index % 10 === 0 ? "numbered" : ""}">${index % 10 === 0 ? index + 1 : "·"}</span>`).join("");
    ruler.style.transform = `translateX(${-editor.scrollLeft}px)`;
  }

  /// 現在のカーソルに対応する行・列・文字位置とファイル情報を1行へ表示する
  /// 位置は1始まりのUnicodeコードポイント数で示し、UTF-8バイト数や画面幅と区別する
  function updateStatus() {
    const tab = activeTab();
    const text = tab?.text ?? "";
    const position = tab?.preview ? previewCaretOffset() : editor.selectionStart;
    const before = text.slice(0, position);
    const line = before.split(/\r\n|\r|\n/).length;
    const lineText = before.split(/\r\n|\r|\n/).at(-1) ?? "";
    const column = Array.from(lineText).length + 1;
    const charPosition = Array.from(before).length + 1;
    getElement("status-position").textContent = t("行 {line}/{lines} 列 {column} 位置 {offset}", { line, lines: text.split(/\r\n|\r|\n/).length, column, offset: charPosition });
    const ending = tab?.lineEndingLabel ?? "LF";
    getElement("status-format").textContent = `UTF-8 ${ending}`;
    getElement("status-size").textContent = formatBytes(new TextEncoder().encode(text).length);
    getElement("status-folder").textContent = tab?.path ? basename(parentPath(tab.path)) : basename(currentDirectory);
  }

  /// Markdownプレビューのキャレット位置を本文上の概算UTF-16位置へ変換する
  /// プレビューではソースと表示文字の対応表がないため、選択文字列を先頭から探索して更新する
  function previewCaretOffset() {
    const selection = window.getSelection();
    const selected = selection?.toString() ?? "";
    return selected ? Math.max(0, (activeTab()?.text ?? "").indexOf(selected)) : 0;
  }

  /// タブで開いているファイルのフルパスをクリップボードへコピーする
  /// 無題文書には保存先がないため、保存済みパスがある場合だけOSクリップボードへ渡す
  async function copyTabPath(tab) {
    if (!tab.path) return setTranslatedMessage("保存後にファイルパスをコピーできます");
    try {
      await navigator.clipboard.writeText(tab.path);
      setTranslatedMessage("ファイルパスをコピーしました");
    } catch (error) { setTranslatedMessage("クリップボードへコピーできません: {error}", { error }); }
  }

  /// ファイルパスから親フォルダー文字列を得る
  /// ルートフォルダーは区切り文字を保ち、同じ場所の再読み込みを安定させる
  function parentPath(path) {
    if (path === "/" || path === "\\" || /^[A-Za-z]:[\\/]$/.test(path)) return path;
    if (/^\\\\[^\\]+\\[^\\]+[\\/]?$/.test(path)) return path.replace(/[\\/]*$/, "\\");
    const normalized = path.replace(/[\\/]+$/, "");
    const index = Math.max(normalized.lastIndexOf("/"), normalized.lastIndexOf("\\"));
    if (/^[A-Za-z]:[\\/]/.test(normalized) && index === 2) return normalized.slice(0, 3);
    return index <= 0 ? normalized.slice(0, 1) || normalized : normalized.slice(0, index);
  }

  /// Markdown拡張子を小文字で判定し、開いた直後の初期表示を決める
  /// 元の拡張子は変更せず、Markdownモードをタブごとに保持する
  function isMarkdownPath(path) {
    return /\.(md|markdown|mdown|mkd)$/i.test(path);
  }

  /// バイト数を読みやすい単位に整形する
  /// ステータスバーとファイル一覧で同じ単位表記を使い、一覧の比較は元の整数値で行う
  function formatBytes(size) {
    if (size < 1024) return `${size} B`;
    const units = ["KiB", "MiB", "GiB", "TiB"];
    let value = size / 1024;
    let index = 0;
    while (value >= 1024 && index < units.length - 1) { value /= 1024; index++; }
    return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[index]}`;
  }

  /// Unix epochのミリ秒値をOSロケールに合わせた年月日時刻へ変換する
  /// 属性を取得できなかったゼロ値は「日時なし」とし、誤った1970年表示を避ける
  function formatDate(milliseconds) {
    return milliseconds ? new Date(milliseconds).toLocaleString() : t("日時なし");
  }

  /// 読み込んだ改行列から代表形式と表示用ラベルを決める
  /// 混在文書は状態欄に示し、保存形式には最も多く使われた改行を引き継ぐ
  function detectLineEnding(text) {
    const crlf = (text.match(/\r\n/g) ?? []).length;
    const withoutCRLF = text.replace(/\r\n/g, "");
    const lf = (withoutCRLF.match(/\n/g) ?? []).length;
    const cr = (withoutCRLF.match(/\r/g) ?? []).length;
    const kinds = [crlf ? "CRLF" : "", lf ? "LF" : "", cr ? "CR" : ""].filter(Boolean);
    const value = crlf >= lf && crlf >= cr && crlf > 0 ? "\r\n" : cr > lf && cr > 0 ? "\r" : "\n";
    return { value, label: kinds.length > 1 ? t("混在") : kinds[0] ?? "LF" };
  }

  /// 拡張子からファイル一覧で使う簡易の文字アイコンを選ぶ
  /// 種別表示は視覚的な補助で、ファイルを開く動作は拡張子によらずUTF-8で行う
  function fileGlyph(extension) {
    return({ swift: "S", rs: "R", js: "J", ts: "T", kt: "K", md: "M", json: "{}" })[extension] ?? "·";
  }

  /// 等幅フォントの半角1文字幅を画面上のピクセル値で返す
  /// Canvasの実測値を使い、ルーラと本文の列位置を同じフォント基準に揃える
  function characterWidth() {
    const canvas = document.createElement("canvas");
    const context = canvas.getContext("2d");
    if (!context) return 8;
    context.font = getComputedStyle(editor).font;
    return Math.max(1, context.measureText("0").width);
  }

  /// エディターの計算済み行高を取得し、ソース見出しへスクロールするときに使う
  /// CSSから値を読むことでフォントやOSスケーリングに応じたジャンプ量にする
  function lineHeight() {
    return Number.parseFloat(getComputedStyle(editor).lineHeight) || 22;
  }

  /// 現在の本文で指定語を次または前へ検索し、該当範囲を選択する
  /// 大文字小文字を区別する単純検索とし、末尾に達したら文書の先頭へ回り込む
  /// 検索欄で文字を入力している間はフォーカスを保ち、入力途中は現在の選択位置から再検索する
  function findText(direction, restartFromSelection = false) {
    const tab = activeTab();
    if (!tab || !searchTerm) return;
    if (tab.preview) {
      const walker = document.createTreeWalker(previewContent, NodeFilter.SHOW_TEXT);
      const nodes = [];
      while (walker.nextNode()) nodes.push(walker.currentNode);
      const matches = [];
      nodes.forEach((node) => {
        let start = 0;
        while ((start = node.data.indexOf(searchTerm, start)) !== -1) { matches.push({ node, start }); start += searchTerm.length; }
      });
      if (!matches.length) return setTranslatedMessage("見つかりません");
      searchIndex = (searchIndex + direction + matches.length) % matches.length;
      const match = matches[searchIndex];
      const range = document.createRange();
      range.setStart(match.node, match.start);
      range.setEnd(match.node, match.start + searchTerm.length);
      window.getSelection()?.removeAllRanges();
      window.getSelection()?.addRange(range);
      match.node.parentElement?.scrollIntoView({ block: "center" });
      getElement("search-count").textContent = `${searchIndex + 1}/${matches.length}`;
      return;
    }
    const searchFieldFocused = document.activeElement === searchInput;
    const startAt = direction > 0 ? (restartFromSelection ? editor.selectionStart : editor.selectionEnd) : editor.selectionStart - searchTerm.length;
    let found = direction > 0 ? tab.text.indexOf(searchTerm, startAt) : tab.text.lastIndexOf(searchTerm, startAt);
    if (found < 0) found = direction > 0 ? tab.text.indexOf(searchTerm) : tab.text.lastIndexOf(searchTerm);
    if (found < 0) return setTranslatedMessage("見つかりません");
    if (!searchFieldFocused && document.activeElement !== replaceInput) editor.focus();
    editor.setSelectionRange(found, found + searchTerm.length);
    editor.scrollTop = Math.max(0, tab.text.slice(0, found).split("\n").length - 2) * lineHeight();
    updateStatus();
  }

  /// 置換操作の対象を本文エディターへ揃え、検索開始位置を返す
  /// Markdown表示中はソース編集へ切り替え、選択中の文字に対応する本文位置を起点にする
  function prepareReplacementEditor() {
    const tab = activeTab();
    if (!tab) return null;
    const sourcePosition = tab.preview ? previewCaretOffset() : editor.selectionEnd;
    if (tab.preview) {
      tab.preview = false;
      renderAll();
      editor.setSelectionRange(sourcePosition, sourcePosition);
    }
    editor.focus();
    return { tab, sourcePosition };
  }

  /// 本文の指定範囲を置換後の文字列へ差し替え、通常入力と同じ変更通知を発生させる
  /// WebKitの編集コマンドでUndo履歴へ登録し、利用できない環境では範囲置換と入力通知へ切り替える
  function replaceEditorRange(tab, start, end, replacement) {
    editor.focus();
    editor.setSelectionRange(start, end);
    const before = editor.value;
    const original = before.slice(start, end);
    pendingInputType = "insertReplacementText";
    const applied = document.execCommand("insertText", false, replacement);
    if ((!applied || editor.value === before) && original !== replacement) {
      editor.setRangeText(replacement, start, end, "end");
      editor.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertReplacementText", data: replacement }));
    }
    if (tab.text !== editor.value) recordInput();
    return editor.value !== before;
  }

  /// 編集モードの選択範囲またはカーソル位置へ文字列を挿入する
  /// 既存のUndo対応置換経路を使い、本文・タブ状態・検索用表示・マクロ記録を同期する
  function insertTextAtEditorSelection(text) {
    const tab = activeTab();
    if (!tab) return;
    if (tab.preview) return setTranslatedMessage("挿入メニューは編集モードで利用できます");
    const start = editor.selectionStart;
    const end = editor.selectionEnd;
    closeInsertMenu();
    replaceEditorRange(tab, start, end, text);
    editor.focus();
    updateStatus();
  }

  /// 現在日時の年月日をローカル時刻でyyyy-MM-dd形式へ整える
  /// Dateのローカル時刻成分を使い、利用者のシステム時刻に沿った日付を返す
  function formatCurrentDate(date) {
    const month = String(date.getMonth() + 1).padStart(2, "0");
    const day = String(date.getDate()).padStart(2, "0");
    return `${date.getFullYear()}-${month}-${day}`;
  }

  /// 時刻の各要素をローカル時刻で24時間表記へ整える
  /// 時・分・秒を二桁にそろえ、挿入先のソースで見やすい値を返す
  function formatCurrentTime(date) {
    const hour = String(date.getHours()).padStart(2, "0");
    const minute = String(date.getMinutes()).padStart(2, "0");
    const second = String(date.getSeconds()).padStart(2, "0");
    return `${hour}:${minute}:${second}`;
  }

  /// 現在日付を編集本文の選択位置へ挿入する
  /// 既存選択があればその範囲を置き換え、入力イベントを通して文書変更を記録する
  function insertCurrentDate() {
    insertTextAtEditorSelection(formatCurrentDate(new Date()));
  }

  /// 現在時刻を編集本文の選択位置へ挿入する
  /// ローカル時刻を24時間表記で秒まで含め、本文のUndo履歴へ登録する
  function insertCurrentTime() {
    insertTextAtEditorSelection(formatCurrentTime(new Date()));
  }

  /// 現在の日付と時刻を一つの時点から作って編集本文へ挿入する
  /// 日付境界付近でも年月日と時刻の値が一致するよう、同じDateを両方の書式へ渡す
  function insertCurrentDateTime() {
    const now = new Date();
    insertTextAtEditorSelection(`${formatCurrentDate(now)} ${formatCurrentTime(now)}`);
  }

  /// 直前に利用した二行を初期値にし、テキストブロック入力ダイアログを表示する
  /// 編集モードを確認してから開き、キャンセル時は本文やカーソル位置を保つ
  function openTwoLineBlockDialog() {
    if (!activeTab() || activeTab().preview) return setTranslatedMessage("テキストブロックは編集モードで利用できます");
    const lines = Array.isArray(preferences.lastInsertBlockLines) ? preferences.lastInsertBlockLines : ["", ""];
    getElement("insert-block-line-1").value = lines[0] ?? "";
    getElement("insert-block-line-2").value = lines[1] ?? "";
    closeInsertMenu();
    const dialog = getElement("insert-block-dialog");
    if (!dialog.open) dialog.showModal();
    getElement("insert-block-line-1").focus();
  }

  /// 二つの入力行を保存し、改行一つで結んだ本文ブロックを挿入する
  /// 各入力欄の改行を空白へ整え、貼り付けでもブロック全体を二行に保つ
  async function confirmTwoLineBlockInsertion() {
    const lines = [getElement("insert-block-line-1"), getElement("insert-block-line-2")]
      .map((input) => input.value.replace(/[\r\n]+/g, " "));
    const previousLines = preferences.lastInsertBlockLines;
    preferences.lastInsertBlockLines = lines;
    try { await savePreferences(); }
    catch (error) {
      preferences.lastInsertBlockLines = previousLines;
      setTranslatedMessage("テキストブロックを保存できません: {error}", { error });
    }
    getElement("insert-block-dialog").close();
    insertTextAtEditorSelection(lines.join("\n"));
  }

  /// 選択中の検索語またはカーソル以降の次の一致箇所を一件置換する
  /// 置換後は次の検索結果へ移動し、利用者が続けて同じ操作を行える状態にする
  function replaceCurrentMatch() {
    searchTerm = searchInput.value;
    if (!searchTerm) return setTranslatedMessage("検索語を入力してください");
    const prepared = prepareReplacementEditor();
    if (!prepared) return;
    const { tab, sourcePosition } = prepared;
    const selectedStart = editor.selectionStart;
    const selectedEnd = editor.selectionEnd;
    const selectedText = editor.value.slice(selectedStart, selectedEnd);
    let found = selectedText === searchTerm ? selectedStart : editor.value.indexOf(searchTerm, Math.max(sourcePosition, selectedEnd));
    if (found < 0 && selectedText !== searchTerm) found = editor.value.indexOf(searchTerm);
    if (found < 0) return setTranslatedMessage("置換する語が見つかりません");
    const replacement = replaceInput.value;
    const changed = replaceEditorRange(tab, found, found + searchTerm.length, replacement);
    if (!changed) return setTranslatedMessage("検索語と置換後の文字列が同じです");
    searchIndex = -1;
    getElement("search-count").textContent = "";
    if (tab.text.includes(searchTerm)) findText(1);
    setTranslatedMessage("1件を置換しました");
  }

  /// 本文内にある検索語を一括置換し、変更全体をUndoで戻せる入力として反映する
  /// 検索語は現在の大文字小文字を区別する検索仕様に合わせ、挿入した文字列は再走査しない
  function replaceAllMatches() {
    searchTerm = searchInput.value;
    if (!searchTerm) return setTranslatedMessage("検索語を入力してください");
    const prepared = prepareReplacementEditor();
    if (!prepared) return;
    const { tab, sourcePosition } = prepared;
    const matchCount = tab.text.split(searchTerm).length - 1;
    if (!matchCount) return setTranslatedMessage("置換する語が見つかりません");
    const replacement = replaceInput.value;
    if (replacement === searchTerm) return setTranslatedMessage("検索語と置換後の文字列が同じです");
    let matchesBeforeCursor = 0;
    let scanPosition = 0;
    while ((scanPosition = tab.text.indexOf(searchTerm, scanPosition)) !== -1 && scanPosition + searchTerm.length <= sourcePosition) {
      matchesBeforeCursor += 1;
      scanPosition += searchTerm.length;
    }
    const nextText = tab.text.split(searchTerm).join(replacement);
    const nextCursor = Math.max(0, sourcePosition + matchesBeforeCursor * (replacement.length - searchTerm.length));
    replaceEditorRange(tab, 0, editor.value.length, nextText);
    editor.setSelectionRange(Math.min(nextCursor, editor.value.length), Math.min(nextCursor, editor.value.length));
    const currentLine = editor.value.slice(0, nextCursor).split("\n").length;
    editor.scrollTop = Math.max(0, currentLine - 2) * lineHeight();
    searchIndex = -1;
    getElement("search-count").textContent = `${matchCount}件置換`;
    setTranslatedMessage("{count}件を置換しました", { count: matchCount });
  }

  /// 検索欄の置換行を開閉し、展開後は置換文字列をすぐ入力できるようにする
  /// ボタンのアクセシビリティ状態を更新し、開閉状態を支援技術へ伝える
  function toggleReplaceRow() {
    const row = getElement("replace-row");
    const button = getElement("toggle-replace");
    const expanded = row.classList.toggle("hidden") === false;
    button.setAttribute("aria-expanded", String(expanded));
    if (expanded) replaceInput.focus();
    else searchInput.focus();
  }

  /// Unicode文字を英字・数字・日本語の種類または区切りとして分類する
  /// 空白・句読点・記号、英字の大小、日本語スクリプトの切り替わりを検索語の境界に使う
  function captureCharacterKind(value) {
    if (/\p{M}/u.test(value)) return "mark";
    if (/[\s\p{P}\p{S}]/u.test(value)) return "delimiter";
    if (/\p{Script=Han}/u.test(value)) return "han";
    if (/\p{Script=Hiragana}/u.test(value)) return "hiragana";
    if (/\p{Script=Katakana}/u.test(value)) return "katakana";
    if (/\p{Lu}/u.test(value)) return "uppercase";
    if (/\p{Ll}/u.test(value)) return "lowercase";
    if (/\p{N}/u.test(value)) return "digit";
    if (/\p{L}/u.test(value)) return "letter";
    return "delimiter";
  }

  /// 前後の文字種から、CamelCaseや漢字・かなの境界を判定する
  /// 連続した大文字の末尾に次の英単語が続く場合も境界として扱う
  function isCaptureBoundary(previous, current, next) {
    const japanese = new Set(["han", "hiragana", "katakana"]);
    const previousJapanese = japanese.has(previous);
    const currentJapanese = japanese.has(current);
    if (previousJapanese !== currentJapanese) return true;
    if (previousJapanese && currentJapanese && previous !== current) return true;
    if (current === "uppercase" && (previous === "lowercase" || previous === "digit")) return true;
    return previous === "uppercase" && current === "uppercase" && next === "lowercase";
  }

  /// 指定位置から次の区切り語を求め、連続取り込み時は既存範囲の末尾を伸ばす
  /// JavaScriptのUTF-16位置を保ち、選択範囲をサロゲートや合成文字の途中へ分割しない
  function nextCaptureRange(text, startOffset, endOffset, extending) {
    const units = [];
    let offset = 0;
    for (const value of text) {
      units.push({ value, start: offset, end: offset + value.length, kind: captureCharacterKind(value) });
      offset += value.length;
    }
    const cursor = extending ? endOffset : startOffset;
    let index = units.findIndex((unit) => unit.end > cursor);
    if (index < 0) return null;
    while (index < units.length && units[index].kind === "delimiter") index += 1;
    if (index >= units.length) {
      return extending && startOffset < text.length ? { start: startOffset, end: text.length } : null;
    }
    const tokenStart = units[index].start;
    let tokenEnd = units[index].end;
    let previous = units[index].kind;
    index += 1;
    while (index < units.length) {
      const current = units[index].kind;
      if (current === "delimiter" || isCaptureBoundary(previous, current, units[index + 1]?.kind)) break;
      tokenEnd = units[index].end;
      if (current !== "mark") previous = current;
      index += 1;
    }
    return extending ? { start: startOffset, end: tokenEnd } : { start: tokenStart, end: tokenEnd };
  }

  /// プレビューのカーソル以降にあるテキストをDOM範囲と対応付けて連結する
  /// インライン要素をまたいで語を読めるようにし、段落や見出しの間には区切りを挿入する
  function collectPreviewCaptureText(root, startNode, startOffset) {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const nodes = [];
    while (walker.nextNode()) nodes.push(walker.currentNode);
    const firstIndex = nodes.indexOf(startNode);
    if (firstIndex < 0) return null;
    const chunks = [];
    let previousBlock = null;
    for (let index = firstIndex; index < nodes.length; index += 1) {
      const node = nodes[index];
      const block = node.parentElement?.closest("p,h1,h2,h3,h4,h5,h6,li,pre,blockquote,td,th,nav") || root;
      if (previousBlock && previousBlock !== block) chunks.push({ text: "\n", node: null, offset: 0 });
      const nodeOffset = index === firstIndex ? startOffset : 0;
      chunks.push({ text: node.data.slice(nodeOffset), node, offset: nodeOffset });
      previousBlock = block;
    }
    return {
      text: chunks.map((chunk) => chunk.text).join(""),
      boundary(position, preferFollowing) {
        let consumed = 0;
        for (const chunk of chunks) {
          const end = consumed + chunk.text.length;
          if (chunk.node && (position < end || (!preferFollowing && position === end))) {
            return { node: chunk.node, offset: chunk.offset + position - consumed };
          }
          consumed = end;
        }
        for (let index = chunks.length - 1; index >= 0; index -= 1) {
          const chunk = chunks[index];
          if (chunk.node) return { node: chunk.node, offset: chunk.offset + chunk.text.length };
        }
        return null;
      },
    };
  }

  /// 選択点が要素ノードにある場合、そこから後ろに続く最初のテキスト位置を返す
  /// プレビューで見出しや段落の余白をクリックした場合も、本文側の文字へ進める
  function findPreviewCapturePoint(node, offset, root) {
    if (node?.nodeType === Node.TEXT_NODE) return { node, offset };
    let child = node?.childNodes[offset] ?? null;
    while (child) {
      if (child.nodeType === Node.TEXT_NODE) return { node: child, offset: 0 };
      const walker = document.createTreeWalker(child, NodeFilter.SHOW_TEXT);
      const firstText = walker.nextNode();
      if (firstText) return { node: firstText, offset: 0 };
      child = child.nextSibling;
    }
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    return walker.nextNode() ? { node: walker.currentNode, offset: 0 } : null;
  }

  /// Ctrl+Lのプレビュー操作で選択範囲を次の区切り語まで伸ばし、検索語だけを更新する
  /// 保存したDOM範囲と一致する場合だけ連続取り込みとし、検索ヒットへの移動は呼び出さない
  function capturePreviewSearch(tab) {
    const selection = window.getSelection();
    if (!selection || !selection.rangeCount) return setTranslatedMessage("プレビュー上にカーソルを置いてください");
    const root = previewContent;
    if (!root.contains(selection.focusNode)) return setTranslatedMessage("プレビュー上にカーソルを置いてください");
    const original = selection.getRangeAt(0).cloneRange();
    const saved = lastPreviewCapture;
    const extending = lastCaptureMode === "preview" && saved?.tabId === tab.id
      && saved.startNode === original.startContainer && saved.startOffset === original.startOffset
      && saved.endNode === original.endContainer && saved.endOffset === original.endOffset
      && saved.text === original.toString();
    let range = original;
    if (original.collapsed || extending) {
      const pointNode = extending ? original.endContainer : original.startContainer;
      const pointOffset = extending ? original.endOffset : original.startOffset;
      const point = findPreviewCapturePoint(pointNode, pointOffset, root);
      if (!point) return setTranslatedMessage("次の文字列が見つかりません");
      const forward = collectPreviewCaptureText(root, point.node, point.offset);
      const segment = forward ? nextCaptureRange(forward.text, 0, 0, false) : null;
      if (!segment) return setTranslatedMessage("次の文字列が見つかりません");
      const start = forward.boundary(segment.start, true);
      const end = forward.boundary(segment.end, false);
      if (!start || !end) return setTranslatedMessage("次の文字列が見つかりません");
      range = document.createRange();
      if (extending) range.setStart(original.startContainer, original.startOffset);
      else range.setStart(start.node, start.offset);
      range.setEnd(end.node, end.offset);
    }
    selection.removeAllRanges();
    selection.addRange(range);
    const query = selection.toString();
    if (!query.trim()) return setTranslatedMessage("プレビュー上に検索語がありません");
    lastPreviewCapture = {
      tabId: tab.id, startNode: range.startContainer, startOffset: range.startOffset,
      endNode: range.endContainer, endOffset: range.endOffset, text: query,
    };
    lastCaptureMode = "preview";
    searchTerm = query;
    searchIndex = -1;
    searchInput.value = query;
    getElement("search-bar").classList.remove("hidden");
    getElement("search-count").textContent = "";
    previewContent.focus();
    updateStatus();
  }

  /// ソースまたはプレビューの現在選択を検索語へ取り込み、連続押下では後方へ伸ばす
  /// Ctrl+Lは範囲選択と検索欄の更新だけを行い、次・前検索の移動はそれぞれの操作に任せる
  function captureSearch() {
    const tab = activeTab();
    if (!tab) return;
    if (tab.preview) return capturePreviewSearch(tab);
    const start = editor.selectionStart;
    const end = editor.selectionEnd;
    const current = editor.value.slice(start, end);
    const extending = lastCaptureMode === "source" && lastSourceCapture?.tabId === tab.id
      && lastSourceCapture.start === start && lastSourceCapture.end === end
      && lastSourceCapture.text === current && searchInput.value === current && end > start;
    const range = end > start && !extending
      ? { start, end }
      : nextCaptureRange(editor.value, start, end, extending);
    if (!range) return setTranslatedMessage("カーソルの後ろに検索語がありません");
    const query = editor.value.slice(range.start, range.end);
    if (!query.trim()) return setTranslatedMessage("検索語として取り込める文字列がありません");
    editor.setSelectionRange(range.start, range.end);
    lastSourceCapture = { tabId: tab.id, start: range.start, end: range.end, text: query };
    lastCaptureMode = "source";
    searchTerm = query;
    searchIndex = -1;
    searchInput.value = query;
    getElement("search-bar").classList.remove("hidden");
    getElement("search-count").textContent = "";
    editor.focus();
    updateStatus();
  }

  /// 記録モード中に本文へ入った確定文字または削除・移動キーをマクロへ蓄積する
  /// IME変換中はイベントを記録せず、日本語入力の変換候補をキー操作として誤保存しない
  function recordKey(event) {
    if (!macroRecording || isComposing || event.metaKey || event.ctrlKey || event.altKey) return;
    const operation = ({ ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down", Home: "home", End: "end", PageUp: "pageup", PageDown: "pagedown" })[event.key];
    if (operation) appendMacroOperation({ kind: operation });
  }

  /// 記録中の操作を一万件まで保管し、上限到達時は記録状態を安全に解除する
  /// 記録数を画面へ通知し、巨大な操作列がメモリに積み上がる状態を防ぐ
  function appendMacroOperation(operation) {
    if (!macroRecording) return;
    if (macroOperations.length >= 10_000) {
      macroRecording = false;
      getElement("toggle-record").classList.remove("recording");
      setTranslatedMessage("マクロ操作数が10,000件に達したため、記録を終了しました");
      return;
    }
    macroOperations.push(operation);
  }

  /// 入力イベントで確定した文字の差分を記録中のマクロへ追加する
  /// beforeinputで得た変更前本文と比較し、ペーストや日本語確定の文字列も1操作として記録する
  function recordInput() {
    const tab = activeTab();
    if (macroRecording && tab && tab.text !== editor.value) {
      const previous = lastMacroText;
      let prefix = 0;
      while (prefix < previous.length && prefix < editor.value.length && previous[prefix] === editor.value[prefix]) prefix++;
      let oldSuffix = previous.length;
      let newSuffix = editor.value.length;
      while (oldSuffix > prefix && newSuffix > prefix && previous[oldSuffix - 1] === editor.value[newSuffix - 1]) { oldSuffix--; newSuffix--; }
      if (oldSuffix === prefix) appendMacroOperation({ kind: "insert", text: editor.value.slice(prefix, newSuffix) });
      else if (newSuffix === prefix) appendMacroOperation({ kind: pendingInputType === "deleteContentForward" ? "delete" : "backspace", text: previous.slice(prefix, oldSuffix) });
      else {
        appendMacroOperation({ kind: "backspace", text: previous.slice(prefix, oldSuffix) });
        appendMacroOperation({ kind: "insert", text: editor.value.slice(prefix, newSuffix) });
      }
    }
    if (tab) tab.text = editor.value;
    lastMacroText = editor.value;
    pendingInputType = "";
    renderOverlay();
    renderHeadings(editor.value);
    updateStatus();
    renderTabs();
  }

  /// マクロ記録の開始と終了を切り替え、操作一覧と差分比較用の本文を初期化する
  /// マクロはアプリ実行中に保持し、終了時に消去する
  function toggleMacroRecording() {
    if (!macroRecording) {
      macroOperations = [];
      macroRecording = true;
      lastMacroText = editor.value;
      setTranslatedMessage("マクロを記録中です");
    } else {
      macroRecording = false;
      setTranslatedMessage("{count} 操作を記録しました", { count: macroOperations.length });
    }
    getElement("toggle-record").classList.toggle("recording", macroRecording);
  }

  /// 記録済みマクロを現在位置から再生し、編集内容を通常の入力として反映する
  /// 選択範囲への挿入・削除はtextareaの標準編集履歴にも登録し、Undoと連係させる
  function playMacro() {
    if (macroRecording) return setTranslatedMessage("記録を終了してから再生してください");
    if (!macroOperations.length || !activeTab()) return setTranslatedMessage("再生できるマクロがありません");
    editor.focus();
    for (const operation of macroOperations) {
      if (operation.kind === "insert") document.execCommand("insertText", false, operation.text ?? "");
      else if (operation.kind === "backspace") {
        document.execCommand("delete");
      } else if (operation.kind === "delete") {
        document.execCommand("forwardDelete");
      } else {
        applyMovement(operation.kind);
      }
    }
    const tab = activeTab();
    if (tab) tab.text = editor.value;
    lastMacroText = editor.value;
    renderOverlay();
    renderHeadings(editor.value);
    renderTabs();
    updateStatus();
  }

  /// 保存したカーソル移動操作を、本文内の上下左右・行頭・行末・ページ位置へ適用する
  /// 上下とページ移動は移動先行の長さに合わせ、元の列位置を可能な範囲で保つ
  function applyMovement(kind) {
    const value = editor.value;
    let start = editor.selectionStart;
    let end = editor.selectionEnd;
    if (kind === "left") start = end = start === end ? Math.max(0, start - 1) : start;
    else if (kind === "right") start = end = start === end ? Math.min(value.length, end + 1) : end;
    else if (kind === "home" || kind === "end" || ["up", "down", "pageup", "pagedown"].includes(kind)) {
      const lineStart = value.lastIndexOf("\n", Math.max(0, start - 1)) + 1;
      const lineEndIndex = value.indexOf("\n", start);
      const lineEnd = lineEndIndex < 0 ? value.length : lineEndIndex;
      const column = start - lineStart;
      if (kind === "home") start = end = lineStart;
      if (kind === "end") start = end = lineEnd;
      if (["up", "down", "pageup", "pagedown"].includes(kind)) {
        const lineStarts = [0];
        for (let index = 0; index < value.length; index += 1) if (value[index] === "\n") lineStarts.push(index + 1);
        const currentLineIndex = lineStarts.indexOf(lineStart);
        const pageDistance = Math.max(1, Math.floor(editor.clientHeight / lineHeight()));
        const direction = kind === "up" || kind === "pageup" ? -1 : 1;
        const distance = kind === "pageup" || kind === "pagedown" ? pageDistance : 1;
        const targetIndex = Math.max(0, Math.min(lineStarts.length - 1, currentLineIndex + direction * distance));
        const targetLineStart = lineStarts[targetIndex];
        const targetLineEndIndex = value.indexOf("\n", targetLineStart);
        const targetLineEnd = targetLineEndIndex < 0 ? value.length : targetLineEndIndex;
        start = end = Math.min(targetLineEnd, targetLineStart + column);
      }
    }
    editor.setSelectionRange(start, end);
  }

  /// 物理キーイベントと設定文字列を比較し、利用者が定義した編集操作を実行する
  /// CtrlとCommandを個別に正規化し、標準のコピー系はブラウザー既定の動作も活用する
  function handleShortcut(event) {
    if (isComposing) return;
    const action = shortcutAction(event);
    if (!action) return;
    if (action === "showSearch") { event.preventDefault(); getElement("search-bar").classList.remove("hidden"); searchInput.focus(); searchInput.select(); }
    if (action === "findNext") { event.preventDefault(); findText(1); }
    if (action === "findPrevious") { event.preventDefault(); findText(-1); }
    if (action === "captureSearch") { event.preventDefault(); captureSearch(); }
    if (action === "toggleMacroRecording") { event.preventDefault(); toggleMacroRecording(); }
    if (action === "playMacro") { event.preventDefault(); playMacro(); }
    if (action === "selectAll" && event.ctrlKey) {
      event.preventDefault();
      if (activeTab()?.preview) {
        const range = document.createRange();
        range.selectNodeContents(previewContent);
        window.getSelection()?.removeAllRanges();
        window.getSelection()?.addRange(range);
      } else editor.select();
    }
    if (action === "undo" && event.ctrlKey && !event.metaKey) { event.preventDefault(); document.execCommand("undo"); }
    if (action === "redo" && event.ctrlKey) { event.preventDefault(); document.execCommand("redo"); }
    if (action === "copy" && event.ctrlKey && !event.metaKey) { event.preventDefault(); document.execCommand("copy"); }
    if (action === "cut" && event.ctrlKey && !event.metaKey) { event.preventDefault(); document.execCommand("cut"); }
    if (action === "paste" && event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      const tab = activeTab();
      if (!tab || tab.preview) return;
      void navigator.clipboard.readText().then((value) => {
        if (activeTab() !== tab || tab.preview) return;
        insertTextAtEditorSelection(value);
      }).catch(() => setTranslatedMessage("貼り付け権限を利用できません"));
    }
  }

  /// ディスクの更新日時とサイズを現在開いている文書の読み込み時点と比較する
  /// 更新検出時は内容を確認して再読み込みでき、編集中の本文は明示操作まで保持する
  async function checkDisk() {
    const tab = activeTab();
    if (!tab?.path) return setTranslatedMessage("保存済みのファイルを開いてください");
    if (savingTabs.has(tab)) return setTranslatedMessage("保存が終わってから更新を確認してください");
    try {
      const current = await invoke("get_file_info", { path: tab.path });
      if (tab.info && current.size === tab.info.size && current.modifiedMs === tab.info.modifiedMs && current.sha256 === tab.info.sha256) return setTranslatedMessage("ディスク上の変更を確認できませんでした");
      const reload = await confirmAction(t("ディスク上のファイルが更新されています。再読み込みしますか？"));
      if (!reload) return setTranslatedMessage("編集内容を保持しました");
      const [diskText, info] = await invoke("read_text_file", { path: tab.path });
      const ending = detectLineEnding(diskText);
      tab.text = diskText.replace(/\r\n|\r/g, "\n");
      tab.savedText = tab.text;
      tab.lineEnding = ending.value;
      tab.lineEndingLabel = ending.label;
      tab.info = info;
      renderAll();
      setTranslatedMessage("ディスクから再読み込みしました");
    } catch (error) { setMessage(displayError(error)); }
  }

  /// 起動設定に応じたホーム・デスクトップ・書類・選択フォルダーをRustへ問い合わせる
  /// 対象フォルダーが見つからない環境ではRust側がホームへ戻して一覧を表示する
  async function initializeWorkspace() {
    try {
      const startupPath = await invoke("default_workspace_path", { location: preferences.startupLocation, customPath: preferences.customDirectory });
      await loadDirectory(startupPath);
    } catch (error) { setMessage(displayError(error)); }
  }

  /// ファイル一覧の表示切り替え・並び順・フォルダー移動とお気に入り登録を結び付ける
  /// ユーザーがファイルパネルを選んだ場合だけ、左側にフォルダー操作を表示する
  function bindSidebar() {
    getElement("show-headings").addEventListener("click", () => {
      headingPanel.classList.remove("hidden"); getElement("file-panel").classList.add("hidden");
      getElement("show-headings").classList.add("selected"); getElement("show-files").classList.remove("selected");
    });
    getElement("show-files").addEventListener("click", () => {
      headingPanel.classList.add("hidden"); getElement("file-panel").classList.remove("hidden");
      getElement("show-files").classList.add("selected"); getElement("show-headings").classList.remove("selected");
    });
    getElement("parent-directory").addEventListener("click", () => loadDirectory(parentPath(currentDirectory)));
    getElement("refresh-directory").addEventListener("click", () => loadDirectory(currentDirectory));
    getElement("bookmark-folder").addEventListener("click", addCurrentFolderFavorite);
    getElement("folder-jump").addEventListener("change", navigateFromFolderJump);
    getElement("sort-mode").addEventListener("change", (event) => {
      preferences.sortMode = (event.target).value;
      savePreferences().catch(error => setTranslatedMessage("設定を保存できません: {error}", { error })); renderFileList();
    });
  }

  /// ツールバー・検索欄・編集領域へ主要コマンドを登録する
  /// macOSのCommandと他OSのControlを残し、アプリ固有のControl割り当てを同じ処理へ接続する
  function bindCommands() {
    getElement("insert-menu-toggle").addEventListener("click", toggleInsertMenu);
    getElement("insert-current-date").addEventListener("click", insertCurrentDate);
    getElement("insert-current-time").addEventListener("click", insertCurrentTime);
    getElement("insert-current-datetime").addEventListener("click", insertCurrentDateTime);
    getElement("insert-two-line-block").addEventListener("click", openTwoLineBlockDialog);
    getElement("insert-block-confirm").addEventListener("click", confirmTwoLineBlockInsertion);
    getElement("insert-block-dialog").addEventListener("close", () => {
      if (activeTab() && !activeTab().preview) editor.focus();
    });
    document.addEventListener("pointerdown", (event) => {
      if (!(event.target instanceof Element) || !event.target.closest(".insert-menu")) closeInsertMenu();
    });
    document.addEventListener("keydown", (event) => { if (event.key === "Escape") closeInsertMenu(); });
    getElement("zoom-out").addEventListener("click", () => changeActiveZoom(-10));
    getElement("zoom-in").addEventListener("click", () => changeActiveZoom(10));
    getElement("zoom-reset").addEventListener("click", resetActiveZoom);
    getElement("toggle-record").addEventListener("click", toggleMacroRecording);
    getElement("play-macro").addEventListener("click", playMacro);
    getElement("check-disk").addEventListener("click", () => void checkDisk());
    getElement("choose-directory").addEventListener("click", () => void chooseCurrentDirectory());
    getElement("close-search").addEventListener("click", () => getElement("search-bar").classList.add("hidden"));
    getElement("search-next").addEventListener("click", () => findText(1));
    getElement("search-prev").addEventListener("click", () => findText(-1));
    getElement("toggle-replace").addEventListener("click", toggleReplaceRow);
    getElement("replace-one").addEventListener("click", replaceCurrentMatch);
    getElement("replace-all").addEventListener("click", replaceAllMatches);
    searchInput.addEventListener("input", () => { searchTerm = searchInput.value; searchIndex = -1; getElement("search-count").textContent = ""; findText(1, true); });
    searchInput.addEventListener("keydown", (event) => { if (event.key === "Enter") { event.preventDefault(); findText(event.shiftKey ? -1 : 1); } });
    replaceInput.addEventListener("keydown", (event) => {
      if (event.key !== "Enter") return;
      event.preventDefault();
      if (event.shiftKey) replaceAllMatches(); else replaceCurrentMatch();
    });
    editor.addEventListener("input", recordInput);
    editor.addEventListener("beforeinput", (event) => { pendingInputType = event.inputType; });
    editor.addEventListener("scroll", () => { highlight.style.transform = `translate(${-editor.scrollLeft}px, ${-editor.scrollTop}px)`; lineNumbers.scrollTop = editor.scrollTop; renderRuler(); });
    editor.addEventListener("click", updateStatus);
    editor.addEventListener("keyup", updateStatus);
    editor.addEventListener("keydown", recordKey);
    editor.addEventListener("compositionstart", () => { isComposing = true; editor.classList.add("ime-visible"); });
    editor.addEventListener("compositionend", () => { isComposing = false; editor.classList.remove("ime-visible"); });
    editor.addEventListener("keydown", handleShortcut);
    previewContent.addEventListener("keyup", updateStatus);
    previewContent.addEventListener("beforeinput", (event) => event.preventDefault());
    previewContent.addEventListener("click", (event) => {
      updateStatus();
      void handlePreviewLink(event);
    });
    previewContent.addEventListener("keydown", (event) => { handleShortcut(event); if (event.key === "ArrowUp" || event.key === "ArrowDown") updateStatus(); });
    document.addEventListener("keydown", (event) => {
      if (handleZoomShortcut(event)) return;
      if (app.classList.contains("showing-agent")) return;
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "w") { event.preventDefault(); if (activeTab()) void closeTab(activeTabId); }
      if (event.metaKey && event.key.toLowerCase() === "t") { event.preventDefault(); createTab(); }
      if (event.metaKey && event.key === "]") { event.preventDefault(); cycleTab(1); }
      if (event.metaKey && event.key === "[") { event.preventDefault(); cycleTab(-1); }
      if (event.metaKey && event.key.toLowerCase() === "q") { event.preventDefault(); void getCurrentWindow().close(); }
      if ((event.metaKey || event.ctrlKey) && event.shiftKey && event.key.toLowerCase() === "h") { event.preventDefault(); void exportHTML(); }
    });
  }

  /// Commandと角括弧の組み合わせで前後の文書タブへ循環移動する
  /// 開いているタブが複数のときだけ対象を変え、現在のカーソル位置は各タブへ保存する
  function cycleTab(direction) {
    if (tabs.length < 2) return;
    const index = tabs.findIndex((tab) => tab.id === activeTabId);
    const nextIndex = (index + direction + tabs.length) % tabs.length;
    activateTab(tabs[nextIndex].id);
  }

  /// プレビューと編集をタブごとに切り替え、Markdown描画と本文選択位置を復元する
  /// プレビューでは文字選択と検索を使い、レンダリングされたHTMLの構造は保持する
  function setPreview(enabled) {
    const tab = activeTab();
    if (!tab) return;
    tab.selectionStart = editor.selectionStart;
    tab.selectionEnd = editor.selectionEnd;
    tab.preview = enabled;
    renderAll();
    if (enabled) previewContent.focus(); else { editor.focus(); editor.setSelectionRange(tab.selectionStart, tab.selectionEnd); }
  }

  /// ファイル一覧の参照場所をネイティブ選択画面で指定し、現在のカレントへ設定する
  /// 画面で選ばれた一時的なアクセス権を利用して子ファイルの一覧を読み込む
  async function chooseCurrentDirectory() {
    const path = await open({ directory: true, multiple: false, title: t("ファイル一覧のフォルダーを選択") });
    if (typeof path === "string") await loadDirectory(path);
  }

  /// 設定をエディタに反映し、現在のタブの画面を更新する
  function applyPreferences() {
    editorSurface.classList.toggle("line-number-off", !preferences.lineNumbers);
    renderAll();
  }

  /// 初期フォルダーを読み、通常の編集操作を開始する
  async function start(registerFileDrop) {
    editorSurface.classList.toggle("line-number-off", !preferences.lineNumbers);
    bindSidebarResizer(workspace, sidebarResizer, "sidebarWidth", (error) =>
      setTranslatedMessage("左ペイン幅を保存できません: {error}", { error }));
    bindSidebar();
    bindCommands();
    await registerFileDrop();
    await initializeWorkspace();
    observeEditorResize();
    createTab();
    renderRuler();
  }

  /// 選択中のコードと行範囲をAI対話へ渡す
  function selectedCode() {
    const tab = activeTab();
    const { selectionStart: start, selectionEnd: end, value } = editor;
    if (!tab?.path || tab.preview || start === end) return null;
    const content = value.slice(start, end);
    const startLine = value.slice(0, start).split("\n").length;
    const endLine = startLine + content.split("\n").length - 1 - Number(content.endsWith("\n"));
    return { filePath: tab.path, startLine, endLine, content, editorModified: value !== tab.savedText };
  }

  // 同じパスの別表記も調べ、手編集のあるタブを別のタブで隠さない
  async function applyEditorChange(path, change) {
    const matches = [];
    for (const candidate of tabs) {
      if (candidate.path && (candidate.path === path ||
          await invoke("same_file_path", { sourcePath: candidate.path, destinationPath: path }))) {
        matches.push(candidate);
      }
    }
    const conflict = () => new Error(t("対象のタブと保存状態を確認してください"));
    if (matches.length > 1 || macroRecording || isComposing) throw conflict();
    if (!matches.length) await openPath(path);
    const tab = matches[0] ?? tabs.find(item => item.path === path);
    if (!tab?.info || savingTabs.has(tab)) throw conflict();
    const before = tab.text;
    const snapshot = { path: tab.path, expected: tab.info, content: before.replace(/\n/g, tab.lineEnding) };
    savingTabs.add(tab);
    try {
      const { content } = await change(snapshot, null);
      if (!tabs.includes(tab) || tab.text !== before || tab.info !== snapshot.expected || tab.path !== snapshot.path) throw conflict();
      const after = content.replace(/\r\n?/g, "\n");
      // 混在する改行がエディターで変わる場合、確認した版と異なる本文を適用済みにしない
      if (after.replace(/\n/g, tab.lineEnding) !== content) throw conflict();
      tab.text = after;
      try {
        const { turns } = await change(snapshot, content);
        tab.preview = false;
        activateTab(tab.id);
        return turns;
      } catch (error) {
        if (tab.text === after) tab.text = before;
        renderAll();
        throw error;
      }
    } finally {
      savingTabs.delete(tab);
    }
  }

  // エディターの選択を元文書の行番号と組にし、評価中はこの版を固定する
  function reviewSource() {
    const tab = activeTab();
    if (!tab) return null;
    const start = editor.selectionStart;
    const selected = !tab.preview && start !== editor.selectionEnd;
    return { filename: tab.path ? basename(tab.path) : tab.replyName || t("無題"),
      firstLine: selected ? editor.value.slice(0, start).split("\n").length : 1,
      source: selected ? editor.value.slice(start, editor.selectionEnd) : tab.text, selected };
  }

  // ダイアログで確認したタブ本体も保持し、閉じて開き直した別の版の保存を防ぐ
  function pendingDocuments() {
    return tabs.filter(tab => tab.path && tab.text !== tab.savedText && tab.info)
      .map(tab => ({ tab, path: tab.path, expected: tab.info, text: tab.text, content: tab.text.replace(/\n/g, tab.lineEnding) }));
  }

  function acceptSaved(doc, info) {
    if (tabs.includes(doc.tab) && doc.tab.path === doc.path && doc.tab.info === doc.expected) {
      doc.tab.info = info;
      doc.tab.savedText = doc.text;
    }
  }

  /// AI回答を未変更のMarkdownプレビューとして開く
  function openReply(answer, replyName = null) {
    const text = answer.replace(/\r\n?/g, "\n");
    const tab = {
      id: Date.now() + Math.random(), path: null, text, savedText: text,
      lineEnding: "\n", lineEndingLabel: "LF", info: null, preview: true,
      replyPreview: true, replyName, selectionStart: 0, selectionEnd: 0,
    };
    tabs.push(tab);
    activateTab(tab.id);
    previewContent.focus();
  }

  /// 保存前の文書のパスを返し、AIによる適用で上書きされないようにする
  function dirtyPaths() {
    return tabs.filter((tab) => tab.path && tab.text !== tab.savedText).map((tab) => tab.path);
  }

  /// モデルへ送る未保存本文を送信時点で取得し、元の改行形式を使う
  function snapshots() {
    return tabs.filter((tab) => tab.path && tab.text !== tab.savedText && tab.text.length <= 256 * 1024)
      .slice(0, 32)
      .map((tab) => ({ path: tab.path, expected: tab.info, content: tab.text.replace(/\n/g, tab.lineEnding) }));
  }

  /// AIがフォルダーを作った後、現在のファイル一覧を読み直す
  async function refreshDirectory() {
    if (currentDirectory) await loadDirectory(currentDirectory);
  }

  // 保存直後に開いているタブを更新し、次の候補も最新の保存状態から確認する
  async function refreshSavedTab(path) {
    for (const tab of tabs) {
      if (!tab.path || tab.text !== tab.savedText) continue;
      const same = await invoke("same_file_path", { sourcePath: tab.path, destinationPath: path });
      if (!same) continue;
      const [diskText, info] = await invoke("read_text_file", { path: tab.path });
      if (tab.text !== tab.savedText) continue;
      const ending = detectLineEnding(diskText);
      tab.text = diskText.replace(/\r\n|\r/g, "\n");
      tab.savedText = tab.text;
      tab.lineEnding = ending.value;
      tab.lineEndingLabel = ending.label;
      tab.info = info;
    }
  }

  return {
    applyEditorChange, reviewSource, pendingDocuments, acceptSaved, activeTab, applyPreferences, createTab, dirtyPaths, loadDirectory, openFiles, openGitIgnore, openReply,
    refreshDirectory, refreshSavedTab, renderAll, saveAs, saveTab, selectedCode, setPreview,
    snapshots, start, updateZoomControls,
  };
}
