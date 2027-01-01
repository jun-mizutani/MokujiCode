// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-11-29
// JavaScript・HTML・CSSをTauriの静的フロントエンド資源へまとめる

import { mkdir, readFile, copyFile, writeFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const projectDirectory = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const outputDirectory = resolve(projectDirectory, "dist");

/// 画面のJavaScriptと表示資源をdistへ集め、TauriのWebViewが読み込める形にする
/// npmの追加パッケージや型変換工程を置かず、配布ファイルの構成を単純に保つ
async function buildFrontend() {
  await mkdir(outputDirectory, { recursive: true });
  const assets = ["main.js", "editor.js", "markdown.js", "agent.js", "settings.js", "workspace.js", "i18n.js", "styles.css"];
  await Promise.all([
    copyFile(resolve(projectDirectory, "index.html"), resolve(outputDirectory, "index.html")),
    ...assets.map((name) => copyFile(resolve(projectDirectory, "src", name), resolve(outputDirectory, name))),
  ]);
  const catalogs = Object.fromEntries(await Promise.all(["ja", "en"].map(async (locale) => [
    locale, JSON.parse(await readFile(resolve(projectDirectory, "src/i18n", locale + ".json"), "utf8")),
  ])));
  if (JSON.stringify(Object.keys(catalogs.ja).sort()) !== JSON.stringify(Object.keys(catalogs.en).sort())) {
    throw new Error("The Japanese and English translation keys must match");
  }
  await writeFile(resolve(outputDirectory, "catalogs.js"), "export const catalogs = " + JSON.stringify(catalogs) + ";\n");
  process.stdout.write(`Frontend assets generated at ${outputDirectory}\n`);
}

/// 変換処理を実行し、ファイル操作や型構文エラーをプロセス終了コードへ反映する
/// Tauri CLIはこのコマンドの終了後にWebViewを起動するため、成果物を先に揃える
buildFrontend().catch((error) => {
  process.stderr.write(`${String(error)}\n`);
  process.exitCode = 1;
});
