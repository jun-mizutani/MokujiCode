# MokujiCode

[日本語](README.md) · [English manual](MANUAL.en.md)

![MokujiCode](src-tauri/icons/128x128.png)

A cross-platform code editor and coding agent built with Tauri and Rust. **macOS, Windows, Linux**

## Features

- AI Chat, source editing and Markdown preview
- Up to eight local or remote llama-server profiles
- Project search, file reading and reviewable edit proposals
- Approved build and test commands, sandboxed Python where supported
- Git integration, conversation compaction and Japanese/English UI

## Requirements

Node.js 22+, npm, stable Rust and the [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS.

AI Chat requires a compatible llama-server and a GGUF model. See the manual for sandbox requirements.

## Build from source

Run from the repository root.

```sh
cargo install tauri-cli --version 2.11.2 --locked
npm run dev:app
```

Release bundle

```sh
npm run build
```

## Quick start

1. Configure a local or remote llama-server and a tool-calling capable model.
2. Select a project and send a request in AI Chat.
3. Review changes in Changes, apply and save them, then verify the result.

## Documentation

[English manual](MANUAL.en.md) · [日本語マニュアル](MANUAL.md)
