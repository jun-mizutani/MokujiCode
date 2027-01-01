// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-11-28
// Node標準のHTTPサーバーで生成済みの画面をTauriの開発用WebViewへ配信する

import { createServer } from "node:http";
import { readFile, stat } from "node:fs/promises";
import { extname, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const projectDirectory = resolve(fileURLToPath(new URL("..", import.meta.url)));
const rootDirectory = resolve(projectDirectory, "dist");
const contentTypes = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8", ".png": "image/png", ".svg": "image/svg+xml" };

/// Tauri開発中に画面資源のGET要求を受け、dist内のファイルだけを返す
/// パスを正規化してルート外アクセスを除外し、未知のファイルは404で応答する
async function serveRequest(request, response) {
  try {
    if (request.method !== "GET" && request.method !== "HEAD") {
      response.writeHead(405).end();
      return;
    }
    const requestPath = decodeURIComponent(new URL(request.url ?? "/", "http://127.0.0.1").pathname);
    const filePath = resolve(rootDirectory, `.${requestPath === "/" ? "/index.html" : requestPath}`);
    if (filePath !== rootDirectory && !filePath.startsWith(`${rootDirectory}${sep}`)) {
      response.writeHead(403).end();
      return;
    }
    if (!(await stat(filePath)).isFile()) {
      response.writeHead(404).end();
      return;
    }
    const body = await readFile(filePath);
    response.writeHead(200, { "Content-Type": contentTypes[extname(filePath)] ?? "application/octet-stream", "Content-Length": body.length, "Cache-Control": "no-store" });
    response.end(request.method === "HEAD" ? undefined : body);
  } catch {
    response.writeHead(404).end();
  }
}

/// Tauri設定のdevUrlと一致するローカル専用ポートでサーバーを開始する
/// 外部ネットワークへ公開せず、PC内のWebViewだけから開発画面へ接続させる
const server = createServer((request, response) => {
  void serveRequest(request, response);
});
server.listen(1420, "127.0.0.1", () => process.stdout.write("MokujiCode development server: http://127.0.0.1:1420\n"));
