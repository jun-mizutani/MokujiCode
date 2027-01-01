// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-11-28
// Tauri設定からアプリ資源を生成し、Rustビルドへ組み込む

/// tauri.conf.jsonを読み込み、OS別アプリのビルド情報を生成する
/// Cargoのビルドスクリプトとして実行され、生成結果をOUT_DIRへ保存する
fn main() {
    tauri_build::build()
}
