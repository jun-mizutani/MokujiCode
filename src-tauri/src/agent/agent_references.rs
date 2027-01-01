// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-11-29
// プロジェクトごとの読み取り専用参照フォルダーを管理する

use super::{
    agent_project::{active_project_location, project},
    AgentState, Running,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

#[derive(Serialize, Deserialize)]
pub(crate) struct ReferenceFolder {
    alias: String,
    path: PathBuf,
}

pub(super) const SUFFIX: &str = "references.json";

/// 登録済みの参照フォルダーを読む
pub(super) fn references(project_file: &Path) -> Result<Vec<ReferenceFolder>, String> {
    match fs::File::open(project_file.with_extension(SUFFIX)) {
        Ok(file) => {
            serde_json::from_reader(file.take(256 * 1024)).map_err(|error| error.to_string())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.to_string()),
    }
}

/// モデルの相対パス検索を登録済みの読み取りルートに振り分ける
pub(super) fn read_root<'a>(
    root: &'a Path,
    references: &'a [ReferenceFolder],
    arguments: &str,
) -> Result<(&'a Path, Option<&'a str>), String> {
    let args: Value = serde_json::from_str(arguments).map_err(|error| error.to_string())?;
    let Some(name) = args.get("root") else {
        return Ok((root, None));
    };
    let name = name.as_str().ok_or("rootは参照名で指定してください")?;
    if name == "project" {
        return Ok((root, None));
    }
    let folder = references
        .iter()
        .find(|folder| folder.alias == name)
        .ok_or("登録済みの参照名を指定してください")?;
    let canonical = folder
        .path
        .canonicalize()
        .map_err(|_| "参照フォルダーが見つかりません")?;
    if canonical != folder.path || !canonical.is_dir() {
        return Err("参照フォルダーの場所が変わりました。設定から登録し直してください".into());
    }
    Ok((&folder.path, Some(&folder.alias)))
}

/// パスを送信せず、指定できる読み取り専用の参照名を伝える
pub(super) fn aliases(folders: &[ReferenceFolder]) -> Vec<&str> {
    folders.iter().map(|folder| folder.alias.as_str()).collect()
}

#[tauri::command]
pub(crate) fn agent_references(
    app: tauri::AppHandle,
    project_path: String,
) -> Result<Vec<ReferenceFolder>, String> {
    let (_, storage) = active_project_location(&app, &project_path, true)?;
    references(&storage)
}

/// 利用者が選んだ実フォルダーと参照名を検査し、一つの設定として保存する
#[tauri::command]
pub(crate) fn agent_save_references(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    mut folders: Vec<ReferenceFolder>,
) -> Result<(), String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let _running = Running(state.inner());
    let (root, storage) = project(&app, &project_path)?;
    let mut aliases = std::collections::HashSet::new();
    let mut paths = std::collections::HashSet::new();
    for folder in &mut folders {
        if folder.alias.is_empty()
            || !folder
                .alias
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
            || folder.alias == "project"
            || !aliases.insert(folder.alias.clone())
        {
            return Err("参照名は重複しない英小文字・数字・ハイフン・下線で指定してください。projectは予約名です".into());
        }
        folder.path = folder
            .path
            .canonicalize()
            .map_err(|_| "参照フォルダーが見つかりません")?;
        if !folder.path.is_dir() || folder.path == root || !paths.insert(folder.path.clone()) {
            return Err("作業フォルダーと異なる参照フォルダーを重複なしで選択してください".into());
        }
    }
    let bytes = serde_json::to_vec(&folders).map_err(|error| error.to_string())?;
    if bytes.len() > 256 * 1024 {
        return Err("参照フォルダー設定が大きすぎます".into());
    }
    let file = storage.with_extension(SUFFIX);
    fs::create_dir_all(file.parent().ok_or("設定の保存先を確認してください")?)
        .map_err(|error| error.to_string())?;
    crate::agent_changes::write_atomic(&file, &bytes, true, None, || Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tool_path;

    // 参照名の指定は既定のルートを変えず、参照先からさらに親へ移動できないことを確認する
    #[test]
    fn reads_only_registered_reference_roots() {
        let folder = tempfile::tempdir().unwrap();
        let project = folder.path().join("project");
        let library = folder.path().join("library");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&library).unwrap();
        fs::write(library.join("lib.rs"), b"library").unwrap();
        let project = project.canonicalize().unwrap();
        let library = library.canonicalize().unwrap();
        let references = [ReferenceFolder {
            alias: "lib".into(),
            path: library.clone(),
        }];
        assert_eq!(
            read_root(&project, &references, "{}").unwrap(),
            (project.as_path(), None)
        );
        let (scope, name) = read_root(&project, &references, r#"{"root":"lib"}"#).unwrap();
        assert_eq!(name, Some("lib"));
        assert_eq!(tool_path(scope, "lib.rs").unwrap(), library.join("lib.rs"));
        assert!(tool_path(scope, "../project").is_err());
        assert!(read_root(&project, &references, r#"{"root":"missing"}"#).is_err());
    }
}
