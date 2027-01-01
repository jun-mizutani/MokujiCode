// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-11-28
// 実行中のOSに合ったTauriアプリをビルドし、macOSではアプリバンドルにアドホック署名する

import { spawn } from "node:child_process";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const projectDirectory = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/// macOSでは起動用app bundleを、Windows/Linuxでは標準配布形式をTauri CLIで作成する
/// macOSでは完成したbundleをアドホック署名し、リソースが封印されたローカル実行用アプリへ整える
function buildApplication() {
  const args = process.platform === "darwin" ? ["tauri", "build", "--bundles", "app"] : ["tauri", "build"];
  const child = spawn("cargo", args, { cwd: projectDirectory, stdio: "inherit" });
  child.once("error", (error) => {
    process.stderr.write(`Tauri CLIを起動できません: ${String(error)}\n`);
    process.exitCode = 1;
  });
  child.once("exit", (code) => {
    process.exitCode = code ?? 1;
    if (code === 0 && process.platform === "darwin") signMacOSApplication();
  });
}

/// Tauriが生成したmacOS bundleを署名し、アプリ本体と同梱リソースの検証を可能にする
/// Apple Developer証明書を使わないローカル向け署名として、macOS標準のcodesignを起動する
function signMacOSApplication() {
  const appBundle = resolve(projectDirectory, "src-tauri/target/release/bundle/macos/MokujiCode.app");
  const signer = spawn("/usr/bin/codesign", ["--force", "--deep", "--sign", "-", appBundle], {
    cwd: projectDirectory,
    stdio: "inherit",
  });
  signer.once("error", (error) => {
    process.stderr.write(`macOS app bundleへ署名できません: ${String(error)}\n`);
    process.exitCode = 1;
  });
  signer.once("exit", (code) => { process.exitCode = code ?? 1; });
}

/// OS別ビルドを開始し、CLIの終了コードを呼び出し元へ返す
/// 利用者は同一のnpm run buildでOS用のアプリを生成できる
buildApplication();
