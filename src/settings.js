// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-11-29
// 表示設定・起動時のフォルダー・キーバインドを管理する

import { resolveUiLocale, setUiLocale, uiLocale, t } from "./i18n.js";
import { displayError, getElement, invoke, open, refreshLocalizedStatuses, setMessage, setTranslatedMessage, tauri } from "./workspace.js";

const defaultBindings = {
  undo: "ctrl+z, cmd+z", redo: "ctrl+shift+z", copy: "ctrl+c, cmd+c", cut: "ctrl+x, cmd+x",
  paste: "ctrl+v, cmd+v", selectAll: "ctrl+a, cmd+a", showSearch: "ctrl+f", findNext: "ctrl+s",
  findPrevious: "ctrl+r", toggleMacroRecording: "ctrl+shift+m", playMacro: "ctrl+p", captureSearch: "ctrl+l",
};
export const defaultPreferences = {
  uiLanguage: "system", replyLanguage: "auto",
  lineNumbers: true, ruler: true, headingFamily: "hash", functionHeadings: false,
  htmlHeadings: true, highlightComments: true, customHeadingRules: "", editorZoom: 100, previewZoom: 100, agentZoom: 100,
  startupLocation: "home", customDirectory: null, sortMode: "name", sidebarWidth: 226,
  agentProjects: [], agentGitSelections: {}, lastAgentProject: "", lastAgentSession: 1, agentSidebarWidth: 226,
  favoriteDirectories: [], previousDirectory: null, lastInsertBlockLines: ["", ""], keybindings: defaultBindings,
};

const preferencesStorageKey = "mokuji-code-preferences";
const legacyPreferencesStorageKey = "mokuji-tauri-preferences";

export let preferences = readPreferences();

/// localStorageに保存した設定を読み、欠けた項目とフォルダー履歴を検証する
/// JSON破損やWebViewの保存制限がある場合も、初期設定で編集画面を利用できる
function readPreferences() {
  try {
    const stored = localStorage.getItem(preferencesStorageKey)
      ?? localStorage.getItem(legacyPreferencesStorageKey);
    if (!stored) return structuredClone(defaultPreferences);
    if (!localStorage.getItem(preferencesStorageKey)) {
      localStorage.setItem(preferencesStorageKey, stored);
    }
    const parsed = JSON.parse(stored);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return structuredClone(defaultPreferences);
    const loaded = {...structuredClone(defaultPreferences),...parsed, keybindings: {...defaultBindings,...parsed.keybindings } };
    if (!["system", "ja", "en"].includes(loaded.uiLanguage)) loaded.uiLanguage = "system";
    if (!["auto", "ja", "en"].includes(loaded.replyLanguage)) loaded.replyLanguage = "auto";
    const favoritePaths = Array.isArray(parsed.favoriteDirectories)
      ? parsed.favoriteDirectories.filter((path) => typeof path === "string" && path.length > 0) : [];
    loaded.favoriteDirectories = [...new Set(favoritePaths)].slice(-5);
    loaded.previousDirectory = typeof parsed.previousDirectory === "string" ? parsed.previousDirectory : null;
    loaded.agentProjects = Array.isArray(parsed.agentProjects)
      ? [...new Set(parsed.agentProjects.filter((path) => typeof path === "string" && path.length > 0))] : [];
    loaded.lastAgentProject = loaded.agentProjects.includes(parsed.lastAgentProject) ? parsed.lastAgentProject : "";
    loaded.lastAgentSession = Number.isInteger(parsed.lastAgentSession) ? parsed.lastAgentSession : 1;
    const blockLines = Array.isArray(parsed.lastInsertBlockLines) ? parsed.lastInsertBlockLines : [];
    loaded.lastInsertBlockLines = [0, 1].map((index) => String(blockLines[index] ?? "").replace(/[\r\n]+/g, " "));
    return loaded;
  } catch {
    return structuredClone(defaultPreferences);
  }
}

/// 変更済み設定をアプリ専用のlocalStorageキーへ保存する
/// 保存失敗は画面操作を止めず、呼び出し元がステータス欄へ説明を出せるよう例外を返す
export function savePreferences() {
  localStorage.setItem(preferencesStorageKey, JSON.stringify(preferences));
}

/// キー割り当て文字列の表記を検査し、修飾キー順を一定に揃えて返す
/// Ctrl・Command・Shift・Optionと一文字または主要な移動キーを受け付ける
function normalizeShortcut(source) {
  const parts = source.trim().toLowerCase().split("+");
  const key = parts.pop();
  const modifiers = parts;
  const allowedModifiers = new Set(["ctrl", "cmd", "shift", "alt"]);
  const allowedNamedKeys = new Set(["arrowleft", "arrowright", "arrowup", "arrowdown", "home", "end", "pageup", "pagedown", "enter", "tab", "escape", "backspace", "delete", "space"]);
  if (!key || modifiers.some((modifier) => !allowedModifiers.has(modifier)) || new Set(modifiers).size !== modifiers.length) return null;
  if (!/^[a-z0-9]$/.test(key) && !/^f([1-9]|1[0-2])$/.test(key) && !allowedNamedKeys.has(key)) return null;
  return [...["ctrl", "cmd", "shift", "alt"].filter((modifier) => modifiers.includes(modifier)), key].join("+");
}

/// 現在のキー操作から設定済みの編集コマンドを特定する
export function shortcutAction(event) {
  const key = event.key === " " ? "space" : event.key.toLowerCase();
  const modifiers = [event.ctrlKey ? "ctrl" : "", event.metaKey ? "cmd" : "", event.shiftKey ? "shift" : "", event.altKey ? "alt" : ""].filter(Boolean).join("+");
  const pressed = normalizeShortcut(`${modifiers}${modifiers ? "+" : ""}${key}`);
  if (!pressed) return;
  return Object.entries(preferences.keybindings).find(([, binding]) => binding.split(",").map(normalizeShortcut).includes(pressed))?.[0];
}

/// 設定画面の保存・言語切り替えを各画面へつなぐ
export function bindSettings({ applyEditorPreferences, loadDirectory, refreshAgentLanguage }) {
  /// 設定ダイアログへ現在値を転記し、編集前の値を利用者が確認できるようにする
  /// キーバインドは操作名=割り当ての行形式で編集し、保存時に各行を検査する
  function showPreferences() {
    getElement("pref-ui-language").value = preferences.uiLanguage;
    getElement("pref-reply-language").value = preferences.replyLanguage;
    getElement("pref-lines").checked = preferences.lineNumbers;
    getElement("pref-ruler").checked = preferences.ruler;
    getElement("pref-family").value = preferences.headingFamily;
    getElement("pref-functions").checked = preferences.functionHeadings;
    getElement("pref-html-headings").checked = preferences.htmlHeadings;
    getElement("pref-comments").checked = preferences.highlightComments;
    getElement("pref-rules").value = preferences.customHeadingRules;
    getElement("pref-startup").value = preferences.startupLocation;
    getElement("pref-bindings").value = Object.entries(preferences.keybindings).map(([action, keys]) => `${action}=${keys}`).join("\n");
    getElement("preferences-dialog").showModal();
  }

  /// 設定欄の内容を検査して保存し、表示とキー操作へ反映する
  /// 未知の操作名・無効なキー表記・別操作との重複を検出して問題箇所を通知する
  async function applyPreferences(event) {
    event.preventDefault();
    const bindings = {};
    const customHeadingRules = getElement("pref-rules").value.trim();
    const seenMarkers = new Set();
    for (const [index, raw] of customHeadingRules.split("\n").entries()) {
      const line = raw.trim();
      if (!line) continue;
      const rule = line.match(/^([^=\s]+)\s*=\s*([1-6])$/);
      if (!rule || seenMarkers.has(rule[1])) return setTranslatedMessage("追加目次ルールの{line}行目は「記号=1〜6」の形式で入力してください", { line: index + 1 });
      seenMarkers.add(rule[1]);
      if (seenMarkers.size > 32) return setTranslatedMessage("追加目次ルールは32種類までです");
    }
    const shortcutOwners = new Map();
    const configuredActions = new Set();
    for (const [index, raw] of getElement("pref-bindings").value.split("\n").entries()) {
      const line = raw.trim();
      if (!line) continue;
      const separator = line.indexOf("=");
      const action = line.slice(0, separator).trim();
      const rawKeys = line.slice(separator + 1).split(",").map((value) => value.trim()).filter(Boolean);
      if (separator < 0 || !(action in defaultBindings) || !rawKeys.length || configuredActions.has(action)) return setTranslatedMessage("キーバインド設定の{line}行目を確認してください", { line: index + 1 });
      configuredActions.add(action);
      const normalizedKeys = new Set();
      for (const rawKey of rawKeys) {
        const key = normalizeShortcut(rawKey);
        if (!key) return setTranslatedMessage("キーバインド設定の{line}行目に読み取れないキー表記があります", { line: index + 1 });
        const owner = shortcutOwners.get(key);
        if (owner && owner !== action) return setTranslatedMessage("{key} は {owner} と {action} で重複しています", { key, owner, action });
        shortcutOwners.set(key, action);
        normalizedKeys.add(key);
      }
      bindings[action] = [...normalizedKeys].join(", ");
    }
    preferences = {
      ...preferences,
      uiLanguage: getElement("pref-ui-language").value,
      replyLanguage: getElement("pref-reply-language").value,
      lineNumbers: getElement("pref-lines").checked,
      ruler: getElement("pref-ruler").checked,
      headingFamily: getElement("pref-family").value,
      functionHeadings: getElement("pref-functions").checked,
      htmlHeadings: getElement("pref-html-headings").checked,
      highlightComments: getElement("pref-comments").checked,
      customHeadingRules,
      startupLocation: getElement("pref-startup").value,
      keybindings: {...defaultBindings,...bindings },
    };
    try { savePreferences(); } catch (error) { return setTranslatedMessage("設定を保存できません: {error}", { error }); }
    getElement("preferences-dialog").close();
    try { await refreshUiLanguage(); }
    catch (error) { return setMessage(displayError(error)); }
    applyEditorPreferences();
    setTranslatedMessage("設定を保存しました");
  }

  /// 設定ダイアログとOSメニューの両方から、現在の表示言語を画面とOSメニューに反映する
  async function refreshUiLanguage() {
    const locale = resolveUiLocale(preferences.uiLanguage);
    if (locale !== uiLocale()) {
      setUiLocale(locale);
      refreshLocalizedStatuses();
      refreshAgentLanguage();
    }
    await invoke("set_ui_locale", { locale });
  }

  /// 次回起動時の起点フォルダーを選び、起動設定と現在表示を同期する
  /// 選択した場所を設定へ保存し、startupLocationをcustomへ切り替える
  async function chooseStartupDirectory() {
    const path = await open({ directory: true, multiple: false, title: t("起動時のフォルダーを選択") });
    if (!path || typeof path !== "string") return;
    preferences.startupLocation = "custom";
    preferences.customDirectory = path;
    getElement("pref-startup").value = "custom";
    savePreferences();
    await loadDirectory(path);
  }

  void tauri.event.listen("workspace-language", async ({ payload }) => {
    if (!["system", "ja", "en"].includes(payload)) return;
    const previous = preferences.uiLanguage;
    preferences.uiLanguage = payload;
    try { savePreferences(); }
    catch (error) {
      preferences.uiLanguage = previous;
      return setTranslatedMessage("設定を保存できません: {error}", { error });
    }
    getElement("pref-ui-language").value = payload;
    try { await refreshUiLanguage(); }
    catch (error) { return setMessage(displayError(error)); }
    applyEditorPreferences();
  });

  getElement("settings").addEventListener("click", showPreferences);
  getElement("pref-choose-dir").addEventListener("click", () => void chooseStartupDirectory());
  getElement("preferences-form").addEventListener("submit", applyPreferences);
  getElement("save-preferences").addEventListener("click", (event) => {
    event.preventDefault();
    void applyPreferences(new SubmitEvent("submit"));
  });
}
