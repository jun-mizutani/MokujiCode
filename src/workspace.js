// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-11-29
// WebView・Tauri API・各画面のステータス表示を共通化する

import { t } from "./i18n.js";

export const tauri = window.__TAURI__;
export const { invoke } = tauri.core;
export const { open, save } = tauri.dialog;

/// 確認メッセージと選択ボタンを現在の画面言語で表示する
export function confirmAction(message, ok = "続行", cancel = "キャンセル") {
  return tauri.dialog.confirm(message, {
    title: t("確認"), okLabel: t(ok), cancelLabel: t(cancel),
  });
}
export const { getCurrentWindow } = tauri.window;

export const app = document.querySelector("#app");

/// IDから画面要素を取得し、HTML構造と画面操作を起動時に結び付ける
/// 必須要素が欠けている場合は初期化を止め、イベント処理中の曖昧なnull参照を防ぐ
export function getElement(id) {
  const element = document.getElementById(id);
  if (!element) throw new Error(`画面要素 #${id} が見つかりません`);
  return element;
}

/// 画面上のメッセージを表示し、短時間後に通常状態へ戻す
/// 保存やエラー結果を通知し、処理中に発生した非同期イベントも画面で確認できるようにする
/// 進行中のステータスを言語切り替え時にも再表示する
const localizedStatuses = new Map();
export function setLocalizedStatus(element, key, values) {
  const text = t(key, values);
  localizedStatuses.set(element, { key, values, text });
  element.textContent = text;
}
export function refreshLocalizedStatuses() {
  for (const [element, { key, values, text }] of localizedStatuses) {
    if (element.textContent === text) setLocalizedStatus(element, key, values);
    else localizedStatuses.delete(element);
  }
}

/// 辞書に登録したアプリのエラーを翻訳し、それ以外は受け取った文面を表示する
export function displayError(error) {
  return t(error instanceof Error ? error.message : String(error));
}

let statusMessageTimer;
export function setMessage(message) {
  const status = getElement("status-message");
  localizedStatuses.delete(status);
  status.textContent = message;
  clearTimeout(statusMessageTimer);
  statusMessageTimer = window.setTimeout(() => {
    localizedStatuses.delete(status);
    status.textContent = "";
  }, 5000);
}
export function setTranslatedMessage(key, values) {
  setMessage(t(key, values));
  setLocalizedStatus(getElement("status-message"), key, values);
}

/// Unix系とWindows系の両方のパス区切りから末尾のファイル名を取り出す
/// MokujiCodeを利用するOSが異なってもファイルタブ名を共通処理で表示する
export function basename(path) {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}
