// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-11-29
// 表示言語を選び、日英の辞書でアプリの文言を表示する

import { catalogs } from "./catalogs.js";

let locale = "ja";
const labels = [];

/// 明示設定を優先し、システム言語に合わせる場合はWebViewの優先言語を使う
export function resolveUiLocale(choice, languages = navigator.languages) {
  if (choice === "ja" || choice === "en") return choice;
  for (const tag of languages ?? []) {
    const primary = tag.toLowerCase().split("-")[0];
    if (primary === "ja" || primary === "en") return primary;
  }
  return "ja";
}

/// 表示専用の文言を翻訳し、名前付きの値を文に埋め込む
export function t(key, values = {}) {
  const catalog = catalogs[locale];
  const pattern = Object.hasOwn(catalog, key) ? catalog[key] : key;
  return pattern.replace(/\{(\w+)\}/g, (match, name) =>
    Object.hasOwn(values, name) ? String(values[name]) : match);
}

export function uiLocale() {
  return locale;
}

/// 起動時の固定ラベルだけを記録し、文書やモデルの出力は翻訳対象にしない
export function registerStaticLabels(root) {
  const register = (get, set) => {
    const original = get();
    const key = original.trim();
    if (!Object.hasOwn(catalogs.en, key)) return;
    labels.push({ get, set, original, key, last: original });
  };
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) {
    const node = walker.currentNode;
    register(() => node.data, (value) => { node.data = value; });
  }
  for (const el of root.querySelectorAll("[aria-label], [title], [placeholder]")) {
    for (const name of ["aria-label", "title", "placeholder"]) {
      if (el.hasAttribute(name)) register(() => el.getAttribute(name), (value) => el.setAttribute(name, value));
    }
  }
}

/// 画面を作り直さず固定文言を更新し、その後に変更された動的な文言は呼び出し側に任せる
export function setUiLocale(next) {
  locale = next;
  document.documentElement.lang = next;
  for (const label of labels) {
    if (label.last !== label.get()) continue;
    const value = label.original.replace(label.key, () => t(label.key));
    if (value !== label.last) label.set(value);
    label.last = value;
  }
}
