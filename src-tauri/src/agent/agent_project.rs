// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-27
// 作業フォルダーと保存先の対応、開発手順、実行上限を管理する

use super::{tool_path, ActiveRequest, AgentState, Running};
use crate::agent_changes;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};
use tauri::Manager;
use tokio::sync::oneshot;

/// プロジェクトの物理パスと、履歴を保存する識別子を結び付ける
pub(super) fn project(app: &tauri::AppHandle, path: &str) -> Result<(PathBuf, PathBuf), String> {
    active_project_location(app, path, false)
}

/// 作業フォルダー移転前でも、アーカイブされていない保存先の一覧や設定は参照できる
pub(super) fn active_project_location(
    app: &tauri::AppHandle,
    path: &str,
    allow_missing: bool,
) -> Result<(PathBuf, PathBuf), String> {
    let (root, storage) = project_location(app, path, allow_missing)?;
    if super::agent_storage::archive_path(&storage)
        .try_exists()
        .map_err(|error| error.to_string())?
    {
        return Err("アーカイブを復元してからプロジェクトを開いてください".into());
    }
    Ok((root, storage))
}

/// アーカイブ管理では元のフォルダーがなくても、登録時のパスから保存先を引ける
pub(super) fn project_location(
    app: &tauri::AppHandle,
    path: &str,
    allow_missing: bool,
) -> Result<(PathBuf, PathBuf), String> {
    let (prefix, folder) = split_project(path)?;
    let raw = Path::new(folder);
    let root = match raw.canonicalize() {
        Ok(root) if root.is_dir() => root,
        Err(error)
            if allow_missing
                && raw.is_absolute()
                && error.kind() == std::io::ErrorKind::NotFound =>
        {
            raw.to_path_buf()
        }
        _ => return Err("作業フォルダーを選択してください".into()),
    };
    let aliases = project_aliases(app)?;
    let key = project_key(prefix, &root);
    let storage = project_storage(app, aliases.get(&key).unwrap_or(&key))?;
    Ok((root, storage))
}

/// 一覧のフォルダー表記を、移動後も比較できる正規化済みパスにする
#[tauri::command]
pub fn agent_project_folder(app: tauri::AppHandle, project_path: String) -> Result<String, String> {
    let (root, _) = project(&app, &project_path)?;
    let (prefix, _) = split_project(&project_path)?;
    Ok(format!("{prefix}{}", root.to_string_lossy()))
}

/// 同じフォルダーの追加登録だけ識別子を付け、ファイル操作には実パスを渡す
fn split_project(value: &str) -> Result<(&str, &str), String> {
    let Some(rest) = value.strip_prefix("mokuji:") else {
        return Ok(("", value));
    };
    let (id, folder) = rest.split_once(':').ok_or("Invalid project identifier")?;
    if uuid::Uuid::parse_str(id).is_err() || !Path::new(folder).is_absolute() {
        return Err("Invalid project identifier".into());
    }
    Ok((&value[..value.len() - folder.len()], folder))
}

fn project_key(prefix: &str, path: &Path) -> String {
    if !prefix.is_empty() {
        return format!("{:x}", Sha256::digest(format!("{prefix}{}", path.to_string_lossy())));
    }
    format!("{:x}", Sha256::digest(path.to_string_lossy().as_bytes()))
}

fn project_storage(app: &tauri::AppHandle, key: &str) -> Result<PathBuf, String> {
    if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("プロジェクトの保存識別子を確認してください".into());
    }
    Ok(project_bindings_path(app)?.with_file_name(format!("{key}.json")))
}

fn project_bindings_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?
        .join("agent")
        .join("project-folders.json"))
}

fn project_aliases(app: &tauri::AppHandle) -> Result<HashMap<String, String>, String> {
    match fs::File::open(project_bindings_path(app)?) {
        Ok(file) => {
            serde_json::from_reader(file.take(1024 * 1024)).map_err(|error| error.to_string())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
        Err(error) => Err(error.to_string()),
    }
}

/// 既存の対話や設定ファイルを動かさず、別の作業フォルダーに結び直す
#[tauri::command]
pub fn agent_change_project_folder(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    destination: String,
) -> Result<String, String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let _running = Running(state.inner());
    let (prefix, folder) = split_project(&project_path)?;
    let old = PathBuf::from(folder);
    if !old.is_absolute() {
        return Err("元の作業フォルダーを確認してください".into());
    }
    let old = old.canonicalize().unwrap_or(old);
    let new = Path::new(&destination)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !new.is_dir() {
        return Err("作業フォルダーを選択してください".into());
    }
    let old_key = project_key(prefix, &old);
    let new_key = project_key(prefix, &new);
    if old_key != new_key {
        let mut aliases = project_aliases(&app)?;
        let destination_id = aliases.get(&new_key).unwrap_or(&new_key);
        let target = project_storage(&app, destination_id)?;
        for suffix in super::agent_storage::PROJECT_SUFFIXES
            .iter()
            .copied()
            .chain(["tar.gz"])
        {
            if target
                .with_extension(suffix)
                .try_exists()
                .map_err(|error| error.to_string())?
            {
                return Err("移動先には別のプロジェクトの対話または設定があります。そのプロジェクトを一覧から選んでください".into());
            }
        }
        let existing_id = aliases.get(&old_key).unwrap_or(&old_key).clone();
        if super::agent_storage::archive_path(&project_storage(&app, &existing_id)?)
            .try_exists()
            .map_err(|error| error.to_string())?
        {
            return Err("アーカイブを復元してからプロジェクトを開いてください".into());
        }
        let replacement_id = format!("{:x}", Sha256::digest(uuid::Uuid::new_v4().as_bytes()));
        aliases.insert(new_key, existing_id);
        aliases.insert(old_key, replacement_id);
        let path = project_bindings_path(&app)?;
        fs::create_dir_all(path.parent().ok_or("保存先がありません")?)
            .map_err(|error| error.to_string())?;
        let bytes = serde_json::to_vec(&aliases).map_err(|error| error.to_string())?;
        if bytes.len() > 1024 * 1024 {
            return Err("フォルダー設定の容量上限に達しました".into());
        }
        agent_changes::write_atomic(&path, &bytes, true, None, || Ok(()))?;
    }
    Ok(format!("{prefix}{}", new.to_string_lossy()))
}

/// 開発手順を用途別に保存し、選択中のプロジェクトの依頼に添える
#[derive(Default, Serialize, Deserialize)]
pub struct DevelopmentSteps {
    pub(super) build: Option<DevelopmentStep>,
    pub(super) run: Option<DevelopmentStep>,
    pub(super) test: Option<DevelopmentStep>,
}

#[derive(Serialize, Deserialize, PartialEq)]
pub struct DevelopmentStep {
    pub(super) argv: Vec<String>,
    pub(super) cwd: String,
    pub(super) timeout_seconds: u16,
}

impl DevelopmentSteps {
    /// 通常生成と要約で同じツール一覧を使う
    pub(super) fn commands_available(&self) -> bool {
        cfg!(target_os = "macos") && std::path::Path::new("/usr/bin/sandbox-exec").is_file()
            && (self.build.is_some() || self.run.is_some() || self.test.is_some())
    }

    /// 登録のある手順だけを並べ、引数の境界と実行条件をモデルへ伝える
    pub(super) fn context_text(&self) -> String {
        [
            ("build", &self.build),
            ("run", &self.run),
            ("test", &self.test),
        ]
        .into_iter()
        .filter_map(|(name, step)| {
            step.as_ref().map(|step| {
                format!(
                    "{name} | {} | {} | {}",
                    serde_json::json!(step.argv),
                    step.cwd,
                    step.timeout_seconds
                )
            })
        })
        .collect::<Vec<_>>()
        .join("\n")
    }
}

/// 未登録のプロジェクトは三用途とも空欄にする
pub(super) fn load_development(path: &Path) -> Result<DevelopmentSteps, String> {
    match fs::File::open(path) {
        Ok(file) => {
            serde_json::from_reader(file.take(64 * 1024)).map_err(|error| error.to_string())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(DevelopmentSteps::default())
        }
        Err(error) => Err(error.to_string()),
    }
}

/// プロジェクトの保存場所から開発手順を取得する
#[tauri::command]
pub fn agent_development(
    app: tauri::AppHandle,
    project_path: String,
) -> Result<DevelopmentSteps, String> {
    let (_, project_file) = project(&app, &project_path)?;
    load_development(&project_file.with_extension("development.json"))
}

/// 作業フォルダーと各項目を確認してから開発手順を保存する
#[tauri::command]
pub fn agent_save_development(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    steps: DevelopmentSteps,
) -> Result<(), String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("応答が終わってから開発手順を保存してください".into());
    }
    let _running = Running(state.inner());
    let (root, project_file) = project(&app, &project_path)?;
    for step in [&steps.build, &steps.run, &steps.test]
        .into_iter()
        .flatten()
    {
        if step.argv.first().is_none_or(|name| name.trim().is_empty())
            || step.argv.len() > 65
            || step
                .argv
                .iter()
                .any(|arg| arg.contains('\0') || arg.len() > 2048)
            || !(1..=600).contains(&step.timeout_seconds)
        {
            return Err("実行ファイル、引数、時間上限（1〜600秒）を確認してください".into());
        }
        if !tool_path(&root, &step.cwd)?.is_dir() {
            return Err("作業場所にはプロジェクト内のフォルダーを指定してください".into());
        }
    }
    let data = serde_json::to_vec(&steps).map_err(|error| error.to_string())?;
    if data.len() > 16 * 1024 {
        return Err("開発手順の合計は16 KiB以内にしてください".into());
    }
    let path = project_file.with_extension("development.json");
    fs::create_dir_all(path.parent().ok_or("開発手順の保存先がありません")?)
        .map_err(|error| error.to_string())?;
    agent_changes::write_atomic(&path, &data, true, None, || Ok(()))
}

/// プロジェクトごとに通常依頼の停止条件を保持する
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLimits {
    pub(super) tool_rounds: u32,
    pub(super) elapsed_seconds: u64,
    pub(super) input_tokens: u32,
    pub(super) repeated_failures: u32,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self {
            tool_rounds: 128,
            elapsed_seconds: 3600,
            input_tokens: 0,
            repeated_failures: 3,
        }
    }
}

impl RunLimits {
    /// 0は累計入力の停止条件を無効にする。実際に送ったトークン数は引き続き記録する
    pub(super) fn remaining_input_tokens(self, used: u32) -> u32 {
        if self.input_tokens == 0 {
            u32::MAX
        } else {
            self.input_tokens.saturating_sub(used)
        }
    }

    /// Swift版と同じ設定範囲を適用する
    fn validate(self) -> Result<Self, String> {
        if !(1..=200).contains(&self.tool_rounds)
            || !(1..=14_400).contains(&self.elapsed_seconds)
            || self.input_tokens > 20_000_000
            || !(2..=20).contains(&self.repeated_failures)
        {
            return Err("実行上限の設定範囲を確認してください".into());
        }
        Ok(self)
    }
}

/// 上限ファイルに保存時の既定値の世代を記録し、移行後に利用者が選んだ50回を識別する
#[derive(Serialize, Deserialize)]
struct StoredRunLimits {
    #[serde(default)]
    execution_defaults_version: u32,
    #[serde(flatten)]
    limits: RunLimits,
}

/// 未設定のプロジェクトと、旧既定値の組がそのまま保存されたプロジェクトには新しい既定値を使う
pub(super) fn load_run_limits(path: &Path) -> Result<RunLimits, String> {
    match fs::File::open(path) {
        Ok(file) => {
            let stored: StoredRunLimits =
                serde_json::from_reader(file.take(4096)).map_err(|error| error.to_string())?;
            let previous_defaults = RunLimits {
                tool_rounds: 50,
                elapsed_seconds: 3600,
                input_tokens: 0,
                repeated_failures: 3,
            };
            if stored.execution_defaults_version == 0 && stored.limits == previous_defaults {
                return Ok(RunLimits::default());
            }
            stored.limits.validate()
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(RunLimits::default()),
        Err(error) => Err(error.to_string()),
    }
}

/// プロジェクトの実行上限を設定画面へ返す
#[tauri::command]
pub fn agent_run_limits(app: tauri::AppHandle, project_path: String) -> Result<RunLimits, String> {
    let (_, project_file) = project(&app, &project_path)?;
    load_run_limits(&project_file.with_extension("limits.json"))
}

/// 利用者が確認した開発手順を登録内容と照合してから実行する
#[tauri::command]
pub async fn agent_verify_development(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    purpose: String,
    approved: DevelopmentStep,
    request_id: String,
) -> Result<crate::agent_verify::VerificationResult, String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let _running = Running(state.inner());
    let (cancel, cancellation) = oneshot::channel();
    *state
        .active
        .lock()
        .map_err(|_| "実行状態を取得できません")? = Some(ActiveRequest {
        id: request_id,
        cancel: Some(cancel),
        tool_approval: None,
        auto_apply: None,
        auto_python: false,
    });
    let (root, project_file) = project(&app, &project_path)?;
    let steps = load_development(&project_file.with_extension("development.json"))?;
    let step = match purpose.as_str() {
        "build" => steps.build,
        "run" => steps.run,
        "test" => steps.test,
        _ => return Err("開発手順の用途を選択してください".into()),
    }
    .filter(|step| step == &approved)
    .ok_or("登録手順が変わりました。内容を確認し直してください")?;
    let cwd = tool_path(&root, &step.cwd)?;
    if !cwd.is_dir() || step.argv.is_empty() || !(1..=600).contains(&step.timeout_seconds) {
        return Err("実行ファイル、作業場所、時間上限を確認してください".into());
    }
    crate::agent_verify::run(&root, &cwd, &step.argv, step.timeout_seconds, cancellation).await
}

/// 入力された停止条件を確認し、次の依頼から使う値として保存する
#[tauri::command]
pub fn agent_save_run_limits(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    limits: RunLimits,
) -> Result<(), String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("応答が終わってから実行上限を保存してください".into());
    }
    let _running = Running(state.inner());
    let (_, project_file) = project(&app, &project_path)?;
    let path = project_file.with_extension("limits.json");
    let stored = StoredRunLimits {
        execution_defaults_version: 1,
        limits: limits.validate()?,
    };
    let data = serde_json::to_vec(&stored).map_err(|error| error.to_string())?;
    fs::create_dir_all(path.parent().ok_or("実行上限の保存先がありません")?)
        .map_err(|error| error.to_string())?;
    agent_changes::write_atomic(&path, &data, true, None, || Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 旧既定値だけを更新し、個別設定と更新後に保存した50回を維持する
    #[test]
    fn loads_current_defaults_and_preserves_explicit_limits() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project.limits.json");
        assert!(load_run_limits(&path).unwrap() == RunLimits::default());

        let mut legacy = RunLimits {
            tool_rounds: 50,
            ..RunLimits::default()
        };
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(load_run_limits(&path).unwrap() == RunLimits::default());

        legacy.elapsed_seconds = 1800;
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(load_run_limits(&path).unwrap() == legacy);

        legacy.elapsed_seconds = 3600;
        let stored = StoredRunLimits {
            execution_defaults_version: 1,
            limits: legacy,
        };
        fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();
        assert!(load_run_limits(&path).unwrap() == legacy);
    }
}

#[test]
fn project_namespaces_keep_the_same_folder_and_distinct_history() {
    let root = std::env::current_dir().unwrap();
    let plain = root.to_str().unwrap();
    let tagged = format!("mokuji:{}:{plain}", uuid::Uuid::new_v4());
    let (prefix, path) = split_project(&tagged).unwrap();
    assert_eq!(path, plain);
    assert_eq!(split_project(plain).unwrap(), ("", plain));
    assert_eq!(project_key("", &root), format!("{:x}", Sha256::digest(plain.as_bytes())));
    assert_ne!(project_key(prefix, &root), project_key("", &root));
    assert!(split_project("mokuji:invalid:relative").is_err());
}
