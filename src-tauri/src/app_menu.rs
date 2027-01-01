// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-01
// アプリのネイティブメニュー、言語設定、WebViewへのイベント通知を管理する

use crate::{agent_changes, agent_profiles};
use std::{collections::HashMap, fs, path::PathBuf};
use tauri::{Emitter, Manager};

#[derive(Default)]
pub struct GitMenuSelection(std::sync::Mutex<(Vec<(String, String)>, String)>);

/// 選択中のプロジェクトで使えるGit操作先とメニューのチェックを更新する
#[tauri::command]
pub fn set_git_menu_selection(
    app: tauri::AppHandle,
    state: tauri::State<'_, GitMenuSelection>,
    entries: Vec<(String, String)>,
    selected: String,
) -> Result<(), String> {
    let mut current = state
        .0
        .lock()
        .map_err(|_| "Gitメニューの状態を更新できません")?;
    if *current == (entries.clone(), selected.clone()) {
        return Ok(());
    }
    *current = (entries, selected);
    drop(current);
    refresh_menu(&app).map_err(|error| error.to_string())
}

/// アプリデータ内に表示言語を保存するためのパスを取得する
fn locale_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?
        .join("ui-language"))
}

/// メニューと画面で同じ翻訳辞書を使用し、選択した言語を次回の起動にも使う
#[tauri::command]
pub fn set_ui_locale(app: tauri::AppHandle, locale: String) -> Result<(), String> {
    if !matches!(locale.as_str(), "ja" | "en") {
        return Err("Unsupported UI language".into());
    }
    let path = locale_path(&app)?;
    if fs::read_to_string(&path).ok().as_deref() == Some(locale.as_str()) {
        return Ok(());
    }
    let menu = translated_menu(&app, &locale).map_err(|error| error.to_string())?;
    app.set_menu(menu).map_err(|error| error.to_string())?;
    fs::create_dir_all(path.parent().ok_or("Settings directory unavailable")?)
        .map_err(|error| error.to_string())?;
    agent_changes::write_atomic(&path, locale.as_bytes(), true, None, || Ok(()))
}

/// Tauriのパス管理が初期化された後に、保存済みの表示言語でメニューを組み立てる
pub fn native_menu(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    let locale = locale_path(app)
        .ok()
        .and_then(|path| fs::read_to_string(path).ok());
    translated_menu(app, locale.as_deref().unwrap_or("ja"))
}

/// 表示言語と登録済みモデルを読み直し、ネイティブメニューを最新状態にする
pub fn refresh_menu(app: &tauri::AppHandle) -> tauri::Result<()> {
    app.set_menu(native_menu(app)?)?;
    Ok(())
}

fn translated_menu(
    app: &tauri::AppHandle,
    locale: &str,
) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    let catalog: HashMap<String, String> = serde_json::from_str(if locale == "en" {
        include_str!("../../src/i18n/en.json")
    } else {
        include_str!("../../src/i18n/ja.json")
    })
    .unwrap_or_default();
    let label = |key: &str| catalog.get(key).cloned().unwrap_or_else(|| key.into());
    let menu = tauri::menu::Menu::default(app)?;
    use tauri::menu::{CheckMenuItem, MenuItem, MenuItemKind, Submenu};
    // Tauriの標準メニュー項目はOSのアクションとショートカットを保ったまま、表示名を切り替える
    for item in menu.items()? {
        let MenuItemKind::Submenu(submenu) = item else {
            continue;
        };
        let title = submenu.text()?;
        let (heading, items): (&str, &[&str]) = match title.as_str() {
            "File" if cfg!(target_os = "macos") => ("ファイル", &["閉じる"]),
            "File" => ("ファイル", &["閉じる", "MokujiCodeを終了"]),
            "Edit" => (
                "編集",
                &[
                    "元に戻す",
                    "やり直す",
                    "",
                    "カット",
                    "コピー",
                    "ペースト",
                    "すべて選択",
                ],
            ),
            "View" => ("表示", &["フルスクリーン"]),
            "Window" if cfg!(target_os = "macos") => {
                ("ウインドウ", &["最小化", "拡大／縮小", "", "閉じる"])
            }
            "Window" => ("ウインドウ", &["最小化", "拡大／縮小", "閉じる"]),
            "Help" => ("ヘルプ", &["このアプリについて"]),
            name if cfg!(target_os = "macos") && name == app.package_info().name => (
                "",
                &[
                    "このアプリについて",
                    "",
                    "サービス",
                    "",
                    "MokujiCodeを隠す",
                    "ほかを隠す",
                    "",
                    "MokujiCodeを終了",
                ],
            ),
            _ => continue,
        };
        // FileとViewはアプリ独自の項目を加える際に見出しを翻訳する
        if !heading.is_empty() && !matches!(title.as_str(), "File" | "View") {
            submenu.set_text(label(heading))?;
        }
        for (item, key) in submenu.items()?.into_iter().zip(items) {
            if let MenuItemKind::Predefined(item) = item {
                if !key.is_empty() {
                    item.set_text(label(key))?;
                }
            }
        }
    }
    let file = match menu.items()?.into_iter().find_map(|item| match item {
        MenuItemKind::Submenu(submenu) if submenu.text().is_ok_and(|title| title == "File") => {
            Some(submenu)
        }
        _ => None,
    }) {
        Some(file) => file,
        None => {
            let file = Submenu::new(app, label("ファイル"), true)?;
            menu.prepend(&file)?;
            file
        }
    };
    file.set_text(label("ファイル"))?;
    // Ctrl+Sは既存の検索操作に使うため、保存のアクセラレータはmacOSで設定する
    let save = cfg!(target_os = "macos").then_some("CmdOrCtrl+S");
    let save_as = cfg!(target_os = "macos").then_some("CmdOrCtrl+Shift+S");
    for (index, (id, title, key)) in [
        ("file-new", "新規", Some("CmdOrCtrl+N")),
        ("file-open", "開く…", Some("CmdOrCtrl+O")),
        ("file-save", "保存", save),
        ("file-save-as", "別名保存…", save_as),
    ]
    .into_iter()
    .enumerate()
    {
        file.insert(&MenuItem::with_id(app, id, label(title), true, key)?, index)?;
    }
    file.insert(&tauri::menu::PredefinedMenuItem::separator(app)?, 4)?;
    let existing_view = menu.items()?.into_iter().find_map(|item| match item {
        MenuItemKind::Submenu(submenu) if submenu.text().is_ok_and(|title| title == "View") => {
            Some(submenu)
        }
        _ => None,
    });
    let view = if let Some(view) = existing_view {
        view.set_text(label("表示"))?;
        view
    } else {
        let view = Submenu::new(app, label("表示"), true)?;
        menu.append(&view)?;
        view
    };
    for (index, (id, title, key)) in [
        ("page-chat", "AI対話", "CmdOrCtrl+1"),
        ("page-edit", "編集", "CmdOrCtrl+2"),
        ("page-markdown", "Markdownプレビュー", "CmdOrCtrl+3"),
    ]
    .into_iter()
    .enumerate()
    {
        let item = MenuItem::with_id(app, id, label(title), true, Some(key))?;
        view.insert(&item, index)?;
    }
    let language = tauri::menu::SubmenuBuilder::new(app, label("表示言語"))
        .text("ui-language-system", label("システムに合わせる"))
        .text("ui-language-ja", "日本語")
        .text("ui-language-en", "English")
        .build()?;
    view.insert(&tauri::menu::PredefinedMenuItem::separator(app)?, 3)?;
    view.insert(&language, 4)?;
    let mut model_menu =
        tauri::menu::SubmenuBuilder::with_id(app, "agent-models", label("モデルを選択"));
    match agent_profiles::menu_entries(app) {
        Ok(entries) if !entries.is_empty() => {
            for (slot, name, selected) in entries {
                let item = CheckMenuItem::with_id(
                    app,
                    format!("agent-model-{slot}"),
                    name,
                    true,
                    selected,
                    None::<&str>,
                )?;
                model_menu = model_menu.item(&item);
            }
        }
        _ => {
            let item = MenuItem::with_id(
                app,
                "agent-model-unavailable",
                label("登録済みモデルがありません"),
                false,
                None::<&str>,
            )?;
            model_menu = model_menu.item(&item);
        }
    }
    let model_menu = model_menu.build()?;
    let ai = tauri::menu::SubmenuBuilder::new(app, "AI")
        .text("agent-chat", label("AI対話"))
        .item(&model_menu)
        .text("agent-new-session", label("新しい対話"))
        .text("agent-server-settings", label("サーバー設定…"))
        .text("agent-system-prompts", label("システムプロンプト…"))
        .text("agent-review", label("文書・コードを独立レビュー…"))
        .text("agent-select-code", label("選択コードを依頼に添える"))
        .build()?;
    menu.append(&ai)?;
    let mut targets = tauri::menu::SubmenuBuilder::new(app, label("リポジトリの指定"));
    let git_state = app.state::<GitMenuSelection>();
    let scope = git_state.0.lock().ok();
    if let Some(scope) = scope.as_ref().filter(|current| !current.0.is_empty()) {
        for (alias, path) in &scope.0 {
            let item = CheckMenuItem::with_id(
                app,
                format!("git-repo:{alias}"),
                format!("{alias}  ·  {path}"),
                true,
                alias == &scope.1,
                None::<&str>,
            )?;
            targets = targets.item(&item);
        }
    } else {
        targets = targets.item(&MenuItem::with_id(
            app,
            "git-no-project",
            label("プロジェクトを選択してください"),
            false,
            None::<&str>,
        )?);
    }
    let targets = targets.build()?;
    let git = tauri::menu::SubmenuBuilder::new(app, "Git")
        .item(&targets)
        .text("git-menu-status", label("状況表示…"))
        .text("git-menu-stage", label("ステージ…"))
        .text("git-menu-commit", label("コミット…"))
        .text("git-menu-ignore", label(".gitignore を編集"))
        .separator()
        .text("git-menu-create-branch", label("ブランチの作成…"))
        .text("git-menu-switch-branch", label("ブランチの切り替え…"))
        .text("git-menu-merge-branch", label("ブランチのマージ…"))
        .separator()
        .text("git-menu-init", label("リポジトリの作成…"))
        .text("git-menu-add", label("リポジトリの追加…"))
        .build()?;
    menu.append(&git)?;

    Ok(menu)
}

/// 選択したメニューをWebViewのページ切り替えに結び付ける
pub fn handle_menu(app: &tauri::AppHandle, event: tauri::menu::MenuEvent) {
    let id = event.id().as_ref();
    if let Some(slot) = id
        .strip_prefix("agent-model-")
        .and_then(|slot| slot.parse::<usize>().ok())
    {
        // チェック項目はクリック時に自動反転するため、保存済みの選択へ戻す
        // 選択が成功したときに設定保存側が新しい選択でメニューを更新する
        let _ = refresh_menu(app);
        let _ = app.emit("agent-select-model", slot);
        return;
    }
    if id.starts_with("git-menu-") || id.starts_with("git-repo:") {
        let _ = app.emit("agent-git-menu", id);
        return;
    }
    match id {
        id @ ("file-new" | "file-open" | "file-save" | "file-save-as") => {
            let _ = app.emit("workspace-file", id);
        }

        "page-chat" => {
            let _ = app.emit("workspace-page", "chat");
        }
        "page-edit" => {
            let _ = app.emit("workspace-page", "edit");
        }
        "page-markdown" => {
            let _ = app.emit("workspace-page", "markdown");
        }
        "ui-language-system" => {
            let _ = app.emit("workspace-language", "system");
        }
        "ui-language-ja" => {
            let _ = app.emit("workspace-language", "ja");
        }
        "ui-language-en" => {
            let _ = app.emit("workspace-language", "en");
        }
        "agent-chat" => {
            let _ = app.emit("agent-open-chat", ());
        }
        "agent-system-prompts" => {
            let _ = app.emit("agent-system-prompts", ());
        }
        "agent-server-settings" => {
            let _ = app.emit("agent-server-settings", ());
        }
        "agent-new-session" => {
            let _ = app.emit("agent-new-session", ());
        }
        "agent-review" => { let _ = app.emit("agent-review", ()); }
        "agent-select-code" => {
            let _ = app.emit("agent-select-code", ());
        }
        _ => {}
    }
}
