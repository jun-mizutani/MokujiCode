// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-11-30
// OSのエントリーポイントからMokujiCodeのTauriランタイムを開始する

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// ライブラリ側に定義したコマンドとウィンドウを登録してアプリを起動する
/// 起動失敗はOSのアプリ起動時に原因を確認できるよう、明示的に終了させる
fn main() {
    mokuji_code_lib::run()
}
