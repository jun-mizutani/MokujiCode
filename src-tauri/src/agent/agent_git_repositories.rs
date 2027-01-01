// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-10
// プロジェクト内のGit操作先を登録し、対象を明示して切り替える

use super::{
    agent_git,
    agent_project::{active_project_location, project},
    AgentState, Running,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

pub(super) const SUFFIX: &str = "git-repositories.json";

#[derive(Serialize, Deserialize)]
pub(crate) struct GitRepository {
    alias: String,
    path: String,
}

/// 設定を履歴と同じ保管先から読み、古いプロジェクトでは空の登録として扱う
pub(super) fn load(storage: &Path) -> Result<Vec<GitRepository>, String> {
    match fs::File::open(storage.with_extension(SUFFIX)) {
        Ok(file) => {
            serde_json::from_reader(file.take(256 * 1024)).map_err(|error| error.to_string())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.to_string()),
    }
}

/// 登録ルートの検証は設定保存時と操作前の両方で行う
pub(super) fn directory(project: &Path, relative: &str) -> Result<PathBuf, String> {
    if relative.contains(['\\', ':'])
        || relative.chars().any(char::is_control)
        || relative
            .split('/')
            .any(|part| matches!(part, "" | "." | "..") || part.eq_ignore_ascii_case(".git"))
    {
        return Err("Gitリポジトリはプロジェクト内の相対フォルダーで指定してください".into());
    }
    let target = super::tool_path(project, relative)?;
    target
        .is_dir()
        .then_some(target)
        .ok_or("Gitリポジトリには実フォルダーを指定してください".into())
}

/// プロジェクト直下は予約名projectとし、操作先を引数から取り除いて専用Gitツールへ渡す
pub(super) fn selection(
    project: &Path,
    repositories: &[GitRepository],
    arguments: &str,
) -> Result<(String, PathBuf, String), String> {
    let mut fields: Value = serde_json::from_str(arguments).map_err(|error| error.to_string())?;
    let object = fields
        .as_object_mut()
        .ok_or("Gitの引数はJSONオブジェクトで指定してください")?;
    let mut available = Vec::new();
    if agent_git::has_repository(project).unwrap_or(false) {
        available.push("project");
    }
    available.extend(repositories.iter().map(|repo| repo.alias.as_str()));
    let alias = if let Some(named) = object.remove("repository") {
        named
            .as_str()
            .ok_or("repositoryはGitリポジトリ名で指定してください")?
            .to_owned()
    } else {
        if available.len() > 1 {
            return Err(format!(
                "repositoryで対象を選んでください: {}",
                available.join(", ")
            ));
        }
        available.first().copied().unwrap_or("project").to_owned()
    };
    let target = if alias == "project" {
        project.to_path_buf()
    } else {
        let registered = repositories
            .iter()
            .find(|repo| repo.alias == alias)
            .ok_or_else(|| {
                format!(
                    "登録済みのGitリポジトリ名を指定してください: {}",
                    available.join(", ")
                )
            })?;
        directory(project, &registered.path)?
    };
    Ok((alias, target, fields.to_string()))
}

/// 通常会話に送り、Gitとファイル編集の相対パスを区別するための説明を作る
pub(super) fn instruction(repositories: &[GitRepository]) -> String {
    if repositories.is_empty() {
        return String::new();
    }
    let rows = repositories
        .iter()
        .map(|repo| format!("{} | {}", repo.alias, repo.path))
        .collect::<Vec<_>>()
        .join("\n");
    format!("\n\nGit repository aliases (name | project-relative directory):\nproject | .\n{rows}\nSelect repository by name for Git tools. Git path arguments start at that repository; read_file and change proposals use project-relative paths. The chat is shared.")
}

/// プロジェクト設定画面へ保存済みのGit操作先を返す
#[tauri::command]
pub(crate) fn agent_git_repositories(
    app: tauri::AppHandle,
    project_path: String,
) -> Result<Vec<GitRepository>, String> {
    let (_, storage) = active_project_location(&app, &project_path, true)?;
    load(&storage)
}

/// フォルダー選択の結果を、現在のプロジェクトに対する相対パスにする
#[tauri::command]
pub(crate) fn agent_git_repository_relative(
    project_path: String,
    path: String,
    existing: Option<bool>,
) -> Result<String, String> {
    let root = Path::new(&project_path)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let selected = Path::new(&path)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let relative = selected
        .strip_prefix(&root)
        .map_err(|_| "Gitリポジトリはプロジェクト配下のフォルダーを選んでください")?;
    let parts = relative
        .iter()
        .map(|part| part.to_str().ok_or("フォルダー名がUTF-8ではありません"))
        .collect::<Result<Vec<_>, _>>()?;
    let stored = parts.join("/");
    let directory = directory(&root, &stored)?;
    if existing == Some(true) && !agent_git::has_repository(&directory)? {
        return Err("既存のGitリポジトリを選んでください".into());
    }
    Ok(stored)
}

/// 登録先の設定を検査した後に一括保存する
#[tauri::command]
pub(crate) fn agent_save_git_repositories(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    repositories: Vec<GitRepository>,
) -> Result<(), String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let _running = Running(state.inner());
    let (root, storage) = project(&app, &project_path)?;
    validate(&root, &repositories)?;
    let bytes = serde_json::to_vec(&repositories).map_err(|error| error.to_string())?;
    let file = storage.with_extension(SUFFIX);
    fs::create_dir_all(
        file.parent()
            .ok_or("Gitリポジトリ設定の保存先を確認してください")?,
    )
    .map_err(|error| error.to_string())?;
    crate::agent_changes::write_atomic(&file, &bytes, true, None, || Ok(()))
}

/// 名前・実フォルダーの重複と登録数を検査する
fn validate(root: &Path, repositories: &[GitRepository]) -> Result<(), String> {
    if repositories.len() > 32 {
        return Err("Gitリポジトリは最大32件です".into());
    }
    let mut aliases = HashSet::new();
    let mut paths = HashSet::new();
    for repo in repositories {
        if !(1..=64).contains(&repo.alias.len())
            || repo.alias == "project"
            || !repo
                .alias
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
            || !aliases.insert(&repo.alias)
        {
            return Err("Gitリポジトリ名には重複しない英小文字・数字・ハイフン・下線を使ってください。projectは予約名です".into());
        }
        if !paths.insert(directory(root, &repo.path)?) {
            return Err("同じGitリポジトリを重複して登録できません".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 二つのリポジトリで同名のファイルを使い、承認で選んだ側だけがステージされることを確認する
    #[test]
    fn approval_and_staging_stay_in_one_selected_repository() {
        tauri::async_runtime::block_on(async {
            let scratch = tempfile::tempdir().unwrap();
            let root = scratch.path().canonicalize().unwrap();
            let app = root.join("app");
            let library = root.join("library");
            for dir in [&app, &library] {
                fs::create_dir(dir).unwrap();
                agent_git::prepare(dir, "git_init", "{}")
                    .await
                    .unwrap()
                    .finish(dir)
                    .await
                    .unwrap();
                fs::write(
                    dir.join("main.txt"),
                    format!("from {}\n", dir.file_name().unwrap().to_string_lossy()),
                )
                .unwrap();
            }
            let entries = vec![
                GitRepository {
                    alias: "app".into(),
                    path: "app".into(),
                },
                GitRepository {
                    alias: "library".into(),
                    path: "library".into(),
                },
            ];
            validate(&root, &entries).unwrap();
            let error = selection(&root, &entries, "{}").unwrap_err();
            assert!(error.contains("app, library"));
            assert!(selection(&root, &entries, r#"{"repository":"../library"}"#).is_err());
            assert!(directory(&root, "../library").is_err());
            let (name, target, args) = selection(
                &root,
                &entries,
                r#"{"repository":"app","paths":["main.txt"]}"#,
            )
            .unwrap();
            assert_eq!(name, "app");
            assert_eq!(target, app);
            let stage = agent_git::prepare(&target, "git_stage", &args)
                .await
                .unwrap();
            assert!(stage.preview(&target).unwrap().contains("main.txt"));
            fs::write(target.join("main.txt"), "updated during approval\n").unwrap();
            assert!(stage.finish(&target).await.is_err());
            agent_git::prepare(&target, "git_stage", &args)
                .await
                .unwrap()
                .finish(&target)
                .await
                .unwrap();
            let staged = r#"{"staged":true}"#;
            let first = agent_git::prepare(&app, "git_diff", staged)
                .await
                .unwrap()
                .finish(&app)
                .await
                .unwrap();
            let second = agent_git::prepare(&library, "git_diff", staged)
                .await
                .unwrap()
                .finish(&library)
                .await
                .unwrap();
            assert!(first["output"]
                .as_str()
                .unwrap()
                .contains("+updated during approval"));
            assert_eq!(second["output"], "");
            assert!(!root.join(".git").exists());
        });
    }
}
