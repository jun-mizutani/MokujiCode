// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-11-28
// フロントエンドを生成してから、Tauri開発用のHTTPサーバーを前景で維持する

import { spawn } from "node:child_process";
import { once } from "node:events";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const projectDirectory = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/// 静的画面を更新し、HTTPサーバー終了までTauri CLIの事前コマンドとして待機する
/// サーバーのログと終了結果を親プロセスへ転送し、開発終了時に子プロセスも閉じる
async function runDevelopmentServer() {
  const build = spawn(process.execPath, ["scripts/build-frontend.mjs"], { cwd: projectDirectory, stdio: "inherit" });
  const [buildCode] = await once(build, "exit");
  if (buildCode !== 0) process.exit(buildCode ?? 1);
  const server = spawn(process.execPath, ["scripts/serve.mjs"], { cwd: projectDirectory, stdio: "inherit" });
  const stopServer = () => server.kill("SIGTERM");
  process.once("SIGINT", stopServer);
  process.once("SIGTERM", stopServer);
  const [serverCode] = await once(server, "exit");
  process.exitCode = serverCode ?? 0;
}

/// 開発準備中の失敗を端末へ伝え、Tauri CLIへ異常終了を返す
/// 子プロセスの起動失敗や生成エラーを成功扱いにしない
runDevelopmentServer().catch((error) => {
  process.stderr.write(`${String(error)}\n`);
  process.exitCode = 1;
});
