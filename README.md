# MokujiCode

[English](README.en.md) · [日本語マニュアル](MANUAL.md)

![MokujiCode](src-tauri/icons/128x128.png)

Tauri と Rust で作ったクロスプラットフォームのコードエディタ兼コーディングエージェントです。 **macOS・Windows・Linux**

## 主な機能

- AI対話、ソース編集、Markdown プレビュー
- ローカル・リモートの llama-server 設定を最大8枠保存
- プロジェクト検索、ファイル読取、修正案の差分確認
- 承認付きのビルド・テストと対応環境での Python 隔離実行
- Git 連携、対話の圧縮、日英 UI

## 必要な環境

Node.js 22 以降、npm、Rust stable と対象 OS の [Tauri 2 前提条件](https://v2.tauri.app/start/prerequisites/)を用意します。

AI対話には対応する llama-server と GGUF モデルが必要です。隔離実行の条件はマニュアルに記載しています。

## ソースからビルド

リポジトリのルートで実行します。

```sh
cargo install tauri-cli --version 2.11.2 --locked
npm run dev:app
```

Release バンドル

```sh
npm run build
```

## 使い始める

1. ローカルまたは別 PC の llama-server とツール呼び出し対応モデルを設定します。
2. プロジェクトを選び、AI対話で依頼します。
3. Changes で差分を確認して適用・保存し、ビルドやテストで確かめます。

## ドキュメント

[English manual](MANUAL.en.md) · [日本語マニュアル](MANUAL.md)
