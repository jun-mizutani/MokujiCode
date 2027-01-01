// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-10
// ネイティブGitメニューから利用者が開始した操作を、対話と共通の承認処理へ渡す

use super::{
    agent_git, agent_git_repositories as repositories,
    agent_project::project,
    agent_run::{check_git_editor_state, request_tool_approval},
    ActiveRequest, AgentState, Running,
};
use crate::agent_stream::Progress;
use serde_json::{json, Value};
use std::{fs, path::Path, sync::atomic::Ordering};
use tauri::ipc::Channel;
use tokio::sync::oneshot;

/// プロジェクト直下と登録された操作先を取得する
#[tauri::command]
pub(crate) fn agent_git_menu_roots(
    app: tauri::AppHandle,
    project_path: String,
) -> Result<Value, String> {
    let (root, storage) = project(&app, &project_path)?;
    Ok(
        json!({"root_exists":agent_git::has_repository(&root).unwrap_or(false),
        "repositories":repositories::load(&storage)?}),
    )
}

/// 対象リポジトリのパスと、編集できる.gitignoreの安全なパスを返す
#[tauri::command]
pub(crate) fn agent_git_menu_scope(
    app: tauri::AppHandle,
    project_path: String,
    repository: String,
) -> Result<Value, String> {
    let (root, storage) = project(&app, &project_path)?;
    let (_, scope, _) = repositories::selection(
        &root,
        &repositories::load(&storage)?,
        &json!({"repository":repository}).to_string(),
    )?;
    let ignore = scope.join(".gitignore");
    let exists = match fs::symlink_metadata(&ignore) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => Some(true),
        Ok(_) => None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(error) => return Err(error.to_string()),
    };
    Ok(json!({"path":scope,"ignore_path":ignore,"ignore_exists":exists}))
}

/// ネイティブのファイル選択をGit用のパスへ変換する
#[tauri::command]
pub(crate) fn agent_git_menu_paths(
    app: tauri::AppHandle,
    project_path: String,
    repository: String,
    paths: Vec<String>,
) -> Result<Vec<String>, String> {
    let (root, storage) = project(&app, &project_path)?;
    let (_, scope, _) = repositories::selection(
        &root,
        &repositories::load(&storage)?,
        &json!({"repository":repository}).to_string(),
    )?;
    paths
        .iter()
        .map(|path| {
            let original = Path::new(path);
            if !fs::symlink_metadata(original)
                .is_ok_and(|entry| entry.is_file() && !entry.file_type().is_symlink())
            {
                return Err("Gitリポジトリ内の通常ファイルを選んでください".into());
            }
            let canonical = original.canonicalize().map_err(|error| error.to_string())?;
            let relative = canonical
                .strip_prefix(&scope)
                .map_err(|_| "Gitリポジトリ内のファイルを選んでください")?;
            let pieces = relative
                .iter()
                .map(|part| part.to_str().ok_or("ファイル名がUTF-8ではありません"))
                .collect::<Result<Vec<_>, _>>()?;
            let text = pieces.join("/");
            if !super::tool_path(&scope, &text)?.is_file() {
                return Err("Gitリポジトリ内のファイルを選んでください".into());
            }
            Ok(text)
        })
        .collect()
}

/// 利用者が起動したGit操作を検査し、実行中のAI対話と競合させず承認を待つ
#[tauri::command]
pub(crate) async fn agent_git_menu_run(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    repository: String,
    action: String,
    mut arguments: Value,
    create_path: Option<String>,
    request_id: String,
    progress: Channel<Progress>,
) -> Result<Value, String> {
    let (action, resolution) = if action == "git_resolve_merge" {
        let resolution = arguments
            .as_object_mut()
            .and_then(|args| args.remove("resolution"))
            .ok_or("競合の解決内容を確認してください")?;
        (
            "git_merge".to_owned(),
            Some(
                serde_json::from_value::<agent_git::Resolution>(resolution)
                    .map_err(|error| error.to_string())?,
            ),
        )
    } else {
        (action, None)
    };
    let allowed = matches!(
        action.as_str(),
        "git_status" | "git_stage" | "git_commit" | "git_init"
    ) || agent_git::BRANCH_TOOLS.contains(&action.as_str());
    if !allowed || (create_path.is_some() && action != "git_init") {
        return Err("Gitメニュー操作を確認してください".into());
    }
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let _running = Running(state.inner());
    let (cancel, cancellation) = oneshot::channel();
    *state
        .active
        .lock()
        .map_err(|_| "実行状態を取得できません")? = Some(ActiveRequest {
        id: request_id.clone(),
        cancel: Some(cancel),
        tool_approval: None,
        auto_apply: None,
        auto_python: false,
    });
    let (root, storage) = project(&app, &project_path)?;
    arguments
        .as_object_mut()
        .ok_or("Gitの引数はJSONオブジェクトで指定してください")?
        .insert("repository".into(), json!(repository));
    let encoded = arguments.to_string();
    let resolve = || {
        if let Some(relative) = &create_path {
            Ok((
                repository.clone(),
                repositories::directory(&root, relative)?,
                "{}".to_string(),
            ))
        } else {
            repositories::selection(&root, &repositories::load(&storage)?, &encoded)
        }
    };
    let operation = async {
        let (alias, target, args) = resolve()?;
        let plan = agent_git::prepare(&target, &action, &args).await?;
        let changes_worktree = plan.changes_worktree();
        if changes_worktree {
            check_git_editor_state(state.inner(), &request_id, &progress, &target).await?;
        }
        if let Some(preview) = plan.menu_preview(&target, resolution.as_ref())? {
            let approved =
                request_tool_approval(state.inner(), &request_id, &progress, |approval_id| {
                    Progress::GitApproval {
                        approval_id,
                        repository: alias.clone(),
                        preview,
                    }
                })
                .await?;
            if !approved {
                return Ok(json!({"status":"approval_declined"}));
            }
        }
        if resolve()?.1 != target {
            return Err("Git操作の確認後に対象が変わりました".into());
        }
        if changes_worktree {
            check_git_editor_state(state.inner(), &request_id, &progress, &target).await?;
        }
        let mut result = plan.finish_menu(&target, resolution).await?;
        result["repository"] = json!(alias);
        result["path"] = json!(target);
        Ok(result)
    };
    futures_util::pin_mut!(operation);
    match futures_util::future::select(cancellation, operation).await {
        futures_util::future::Either::Left(_) => Ok(json!({"status":"approval_declined"})),
        futures_util::future::Either::Right((result, _)) => result,
    }
}
