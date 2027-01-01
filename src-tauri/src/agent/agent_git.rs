// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-10
// プロジェクト直下のGitを読み取り、承認済みのステージ差分を履歴に記録する

use serde_json::{json, Value};
use std::{
    io::Read,
    path::Path,
    process::{Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

#[path = "agent_git_branches.rs"]
mod branches;
pub(super) use branches::{Resolution, BRANCH_TOOLS};

const LIMIT: usize = 128 * 1024;

/// Gitの出力を制限し、上限を超えた操作を完了扱いにしない
fn collect(stream: impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    stream
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > LIMIT {
        return Err("Git出力が128 KiBを超えました。対象を絞ってください".into());
    }
    Ok(bytes)
}

/// 依頼が取り消されたとき、実行中のGitプロセスへ停止を伝える
struct CancelOnDrop(Arc<AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct GitProcessResult {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl GitProcessResult {
    /// 終了コードが成功の場合だけ本文を返し、それ以外はGitの診断を使う
    fn checked_output(self) -> Result<String, String> {
        if !self.status.success() {
            let detail = String::from_utf8_lossy(&self.stderr);
            return Err(if detail.trim().is_empty() {
                format!("Git exited with {}", self.status)
            } else {
                detail.trim().to_owned()
            });
        }
        String::from_utf8(self.stdout).map_err(|_| "Git出力をUTF-8として表示できません".into())
    }
}

/// 通常のGit操作では成功した標準出力を返す
async fn launch(root: &Path, args: &[&str], init: bool) -> Result<String, String> {
    launch_result(root, args, init).await?.checked_output()
}

/// 子プロセスを非同期で待ち、終了コードと標準出力を併用する処理へ両方を返す
async fn launch_result(root: &Path, args: &[&str], init: bool) -> Result<GitProcessResult, String> {
    launch_with_index(root, args, init, None).await
}

/// リポジトリ外のインデックスを使う場合は、呼び出し元が作ったパスだけをGitへ設定する
async fn launch_with_index(
    root: &Path,
    args: &[&str],
    init: bool,
    index: Option<&Path>,
) -> Result<GitProcessResult, String> {
    let canceled = CancelOnDrop(Arc::new(AtomicBool::new(false)));
    let flag = Arc::clone(&canceled.0);
    let root = root.to_path_buf();
    let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let index = index.map(Path::to_path_buf);
    tauri::async_runtime::spawn_blocking(move || {
        launch_process(&root, &args, init, &flag, index.as_deref())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// 固定したGit引数を起動し、時間と入出力のサイズを制限する
fn launch_process(
    root: &Path,
    args: &[String],
    init: bool,
    canceled: &AtomicBool,
    index: Option<&Path>,
) -> Result<GitProcessResult, String> {
    if canceled.load(Ordering::Relaxed) {
        return Err("Git操作が中断されました".into());
    }
    let git = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .filter(|path| path.is_absolute() && !path.starts_with(root))
        .map(|dir| dir.join(if cfg!(windows) { "git.exe" } else { "git" }))
        .find(|path| path.is_file())
        .ok_or("Gitを起動できません。アプリのPATHでGitを利用できるようにしてください")?;
    let hooks = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let mut command = Command::new(git);
    command
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args([
            "--no-pager",
            "--no-replace-objects",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.quotePath=true",
            "-c",
            "diff.renames=false",
        ])
        .arg("-c")
        .arg(format!("core.hooksPath={}", hooks.display()));
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    if !init {
        command
            .arg("--git-dir")
            .arg(root.join(".git"))
            .arg("--work-tree")
            .arg(root);
    }
    let mut child = command.args(args).spawn().map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().ok_or("Git stdout")?;
    let stderr = child.stderr.take().ok_or("Git stderr")?;
    let output_reader = std::thread::spawn(move || collect(stdout));
    let error_reader = std::thread::spawn(move || collect(stderr));
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if canceled.load(Ordering::Relaxed) || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Git操作が中断されたか、15秒の実行上限に達しました".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let read = |task: std::thread::JoinHandle<Result<Vec<u8>, String>>| {
        while !task.is_finished() {
            if canceled.load(Ordering::Relaxed) || Instant::now() >= deadline {
                return Err("Git出力を受け取る時間の上限に達しました".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        task.join()
            .map_err(|_| "Git出力の読取が終了しました".to_owned())?
    };
    Ok(GitProcessResult {
        status,
        stdout: read(output_reader)?,
        stderr: read(error_reader)?,
    })
}

/// プロジェクトルートの通常のリポジトリだけを扱う
pub(super) fn has_repository(root: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(root.join(".git")) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            let metadata_root = root.join(".git");
            for name in ["HEAD", "objects", "refs", "refs/heads", "index", "config", "logs", "packed-refs"] {
                if metadata_root.join(name).symlink_metadata().is_ok_and(|entry| entry.file_type().is_symlink()) {
                    return Err("Gitメタデータにシンボリックリンクがあります".into());
                }
            }
            if metadata_root.join("commondir").symlink_metadata().is_ok() {
                return Err("共有Gitメタデータを持つ作業ツリーはターミナルで操作してください".into());
            }
            Ok(true)
        },
        Ok(_) => Err("通常の .git ディレクトリが必要です。リンクされた作業ツリー等はターミナルで操作してください".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

/// 作業ツリーを比較するときだけ、設定にある外部フィルターの起動を無効にする
async fn worktree_filter_options(root: &Path) -> Result<Vec<String>, String> {
    let keys = launch(root, &["config", "--null", "--name-only", "--list"], false).await?;
    let mut options = Vec::new();
    for key in keys.split('\0') {
        let Some((driver, setting)) = key.rsplit_once('.') else {
            continue;
        };
        if driver.starts_with("filter.")
            && matches!(setting, "clean" | "smudge" | "process" | "required")
        {
            options.push("-c".into());
            options.push(format!(
                "{key}={}",
                if setting == "required" { "false" } else { "" }
            ));
        }
    }
    Ok(options)
}

const DIFF: &[&str] = &[
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--full-index",
    "--no-renames",
    "--no-relative",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--ignore-submodules=none",
    "--submodule=short",
    "--patch-with-raw",
    "--no-abbrev",
];

/// Gitの読取要求で指定できるパスを、プロジェクト相対のリテラルパスへ限定する
fn path_argument(input: &Value) -> Result<Option<&str>, String> {
    let Some(path) = input.get("path") else {
        return Ok(None);
    };
    let text = path
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && !s.contains(['\\', '\0', ':'])
                && Path::new(s).components().all(|part| {
                    matches!(
                        part,
                        std::path::Component::Normal(_) | std::path::Component::CurDir
                    )
                })
        })
        .ok_or("pathはプロジェクト相対パスで指定してください")?;
    Ok(Some(text))
}

pub(super) enum Operation {
    Read(Value),
    Init,
    Branch(branches::BranchPlan),
    Stage {
        branch: String,
        parent: Option<String>,
        paths: Vec<String>,
        snapshot: String,
    },
    Commit {
        branch: String,
        parent: Option<String>,
        diff: String,
        message: String,
    },
}

/// 承認に表示する差分と参照を取得する。作業ツリーやインデックスは変更しない
pub(super) async fn prepare(root: &Path, tool: &str, arguments: &str) -> Result<Operation, String> {
    let input: Value = serde_json::from_str(arguments).map_err(|e| e.to_string())?;
    let fields = input
        .as_object()
        .ok_or("Gitの引数はJSONオブジェクトで指定してください")?;
    let allowed: &[&str] = match tool {
        "git_status" | "git_init" | "git_branches" => &[],
        "git_create_branch" | "git_switch_branch" | "git_merge" => &["branch"],
        "git_diff" => &["path", "staged"],
        "git_log" => &["path", "limit"],
        "git_show" => &["path", "commit"],
        "git_commit" => &["message"],
        "git_stage" => &["paths"],
        _ => return Err("未知のGitツールです".into()),
    };
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("Gitツールに未定義の引数があります".into());
    }
    let exists = has_repository(root)?;
    if tool == "git_init" {
        if exists {
            return Ok(Operation::Read(json!({"status":"already_initialized"})));
        }
        if root
            .ancestors()
            .skip(1)
            .any(|path| path.join(".git").symlink_metadata().is_ok())
        {
            return Err(
                "上位にGitリポジトリがあります。入れ子での初期化はターミナルで行ってください"
                    .into(),
            );
        }
        return Ok(Operation::Init);
    }
    if !exists {
        if tool == "git_status" {
            return Ok(Operation::Read(json!({"status":"not_initialized"})));
        }
        return Err("プロジェクト直下にGitリポジトリがありません".into());
    }
    if BRANCH_TOOLS.contains(&tool) {
        return branches::prepare(root, tool, &input).await;
    }
    let mut filters_disabled = false;
    let text = match tool {
        "git_status" => {
            let options = worktree_filter_options(root).await?;
            filters_disabled = !options.is_empty();
            let mut args: Vec<_> = options.iter().map(String::as_str).collect();
            args.extend([
                "status",
                "--porcelain=v1",
                "--branch",
                "--untracked-files=normal",
                "--ignore-submodules=dirty",
            ]);
            launch(root, &args, false).await?
        }
        "git_diff" => {
            let staged = input
                .get("staged")
                .map(|value| value.as_bool().ok_or("stagedは真偽値です"))
                .transpose()?
                .unwrap_or(false);
            let options = if staged {
                Vec::new()
            } else {
                worktree_filter_options(root).await?
            };
            filters_disabled = !options.is_empty();
            let mut args: Vec<_> = options.iter().map(String::as_str).collect();
            args.extend(DIFF);
            args.push(if staged {
                "--cached"
            } else {
                "--ignore-submodules=dirty"
            });
            args.push("--");
            args.extend(path_argument(&input)?);
            launch(root, &args, false).await?
        }
        "git_log" => {
            let limit = input
                .get("limit")
                .map(|v| {
                    v.as_u64()
                        .filter(|n| (1..=50).contains(n))
                        .ok_or("limitは1〜50です")
                })
                .transpose()?
                .unwrap_or(15);
            let limit = format!("-{limit}");
            let mut args = vec!["log", &limit, "--abbrev=12", "--format=%h %as %s", "--"];
            args.extend(path_argument(&input)?);
            launch(root, &args, false).await?
        }
        "git_show" => {
            let id = input["commit"]
                .as_str()
                .filter(|id| {
                    (7..=64).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
                .ok_or("commitはgit_logに表示されたコミットIDで指定してください")?;
            let revision = format!("{id}^{{commit}}");
            let mut args = vec![
                "show",
                "--no-ext-diff",
                "--no-textconv",
                "--no-notes",
                "--no-color",
                "--submodule=short",
                "--format=%H%n%as%n%B",
                &revision,
                "--",
            ];
            args.extend(path_argument(&input)?);
            launch(root, &args, false).await?
        }
        "git_stage" => {
            let supplied = input["paths"]
                .as_array()
                .filter(|paths| (1..=32).contains(&paths.len()))
                .ok_or("ステージする相対パスを1〜32件指定してください")?;
            let mut paths = Vec::new();
            for path in supplied {
                let path = path
                    .as_str()
                    .filter(|path| {
                        !path.contains(['\\', ':'])
                            && !path.chars().any(char::is_control)
                            && !path.split('/').any(|part| {
                                matches!(part, "" | "." | "..") || part.eq_ignore_ascii_case(".git")
                            })
                    })
                    .ok_or("ステージ対象はリポジトリ相対の実ファイルを指定してください")?;
                if paths.iter().any(|prior| prior == path) {
                    return Err("ステージ対象のパスが重複しています".into());
                }
                paths.push(path.to_owned());
            }
            let (branch, parent) = commit_target(root).await?;
            let snapshot = stage_snapshot(root, &paths).await?;
            return Ok(Operation::Stage {
                branch,
                parent,
                paths,
                snapshot,
            });
        }
        _ => {
            let message = input["message"]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty() && text.len() <= 4096 && !text.contains('\0'))
                .ok_or("messageは空でない4096バイト以下のテキストにしてください")?;
            let (branch, parent) = commit_target(root).await?;
            let mut args = DIFF.to_vec();
            args.extend(["--cached", "--"]);
            let diff = launch(root, &args, false).await?;
            if diff.is_empty() {
                return Err("コミットできるステージ済みの変更がありません".into());
            }
            return Ok(Operation::Commit {
                branch,
                parent,
                diff,
                message: message.to_owned(),
            });
        }
    };
    let mut result = json!({"status":"ok","output":text});
    if filters_disabled {
        result["note"] = json!("外部フィルターを無効化して比較しました。フィルター対象ファイルは通常のGit状態と異なる場合があります。");
    }
    Ok(Operation::Read(result))
}

/// マージ等の途中を避け、親コミットとブランチを固定する
async fn commit_target(root: &Path) -> Result<(String, Option<String>), String> {
    if [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ]
    .iter()
    .any(|name| root.join(".git").join(name).symlink_metadata().is_ok())
    {
        return Err("進行中のGit操作をターミナルで完了してください".into());
    }
    let branch = launch(root, &["symbolic-ref", "--quiet", "HEAD"], false)
        .await?
        .trim()
        .to_owned();
    if !branch.starts_with("refs/heads/") {
        return Err("コミット先のブランチを確認してください".into());
    }
    let refs = launch(
        root,
        &["for-each-ref", "--format=%(objectname) %(refname)", &branch],
        false,
    )
    .await?;
    let parent = refs
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find_map(|(id, name)| (name == branch).then(|| id.to_owned()));
    Ok((branch, parent))
}

/// フィルター対象を除き、現在の保存本文とステージの状態を承認用の比較値にする
async fn stage_snapshot(root: &Path, paths: &[String]) -> Result<String, String> {
    for path in paths {
        let target = super::tool_path(root, path)?;
        if !target.is_file() {
            return Err("ステージには保存済みの実ファイルを指定してください".into());
        }
        if target
            .ancestors()
            .skip(1)
            .take_while(|parent| *parent != root)
            .any(|parent| parent.join(".git").symlink_metadata().is_ok())
        {
            return Err(
                "別のGitリポジトリに属するファイルはそのリポジトリでステージしてください".into(),
            );
        }
    }
    let mut args = vec!["check-attr", "-z", "filter", "--"];
    args.extend(paths.iter().map(String::as_str));
    let attributes = launch(root, &args, false).await?;
    let values = attributes.split('\0').collect::<Vec<_>>();
    if values.len() != paths.len() * 3 + 1
        || !values
            .chunks_exact(3)
            .all(|entry| matches!(entry[2], "unspecified" | "unset"))
    {
        return Err("Gitフィルター対象はターミナルでステージしてください".into());
    }
    let mut args = vec!["hash-object", "--no-filters", "--"];
    args.extend(paths.iter().map(String::as_str));
    let hashes = launch(root, &args, false).await?;
    let mut args = vec!["ls-files", "--stage", "--"];
    args.extend(paths.iter().map(String::as_str));
    let index = launch(root, &args, false).await?;
    Ok(format!("{hashes}\n{index}"))
}

impl Operation {
    /// 承認画面に操作内容と差分を載せる
    pub(super) fn preview(&self, root: &Path) -> Option<String> {
        match self {
            Self::Read(_) => None,
            Self::Branch(plan) => Some(plan.preview(root)),
            Self::Init => Some(format!("git init\n{}", root.display())),
            Self::Stage { branch, paths, .. } => {
                Some(format!(
                "git add\n{}\n{branch}\n\nStage the complete saved contents of these files:\n{}",
                root.display(), paths.join("\n")))
            }
            Self::Commit {
                branch,
                parent,
                diff,
                message,
            } => Some(format!(
                "git commit\n{}\n{}\nHEAD: {}\n\n{}\n\n{}",
                root.display(),
                branch,
                parent.as_deref().unwrap_or("(initial commit)"),
                message,
                diff
            )),
        }
    }

    /// Gitが作業ツリーを更新する場合は、画面側の未保存編集も照合する
    pub(super) fn changes_worktree(&self) -> bool {
        matches!(self, Self::Branch(plan) if plan.changes_worktree())
    }

    /// メニューの解決内容を承認文へ追加し、表示する親コミットとの一致を確認する
    pub(super) fn menu_preview(
        &self,
        root: &Path,
        resolution: Option<&Resolution>,
    ) -> Result<Option<String>, String> {
        if let Some(resolution) = resolution {
            let Self::Branch(plan) = self else {
                return Err("マージの計画を確認してください".into());
            };
            return plan.resolution_preview(root, resolution).map(Some);
        }
        Ok(self.preview(root))
    }

    /// メニューでは競合の解決画面に必要な差分と仮本文を返す
    pub(super) async fn finish_menu(
        self,
        root: &Path,
        resolution: Option<Resolution>,
    ) -> Result<Value, String> {
        match self {
            Self::Branch(plan) => plan.finish_with_resolution(root, resolution, true).await,
            _ => self.finish(root).await,
        }
    }

    /// 承認後に差分を照合し、承認したツリーだけをブランチへ原子的に記録する
    pub(super) async fn finish(self, root: &Path) -> Result<Value, String> {
        match self {
            Self::Read(value) => Ok(value),
            Self::Branch(plan) => plan.finish(root).await,
            Self::Init => {
                if has_repository(root)?
                    || root
                        .ancestors()
                        .skip(1)
                        .any(|path| path.join(".git").symlink_metadata().is_ok())
                {
                    return Err("承認後にリポジトリの状態が変わりました".into());
                }
                launch(root, &["init", "--template="], true).await?;
                Ok(json!({"status":"initialized"}))
            }
            Self::Stage {
                branch,
                parent,
                paths,
                snapshot,
            } => {
                if !has_repository(root)?
                    || commit_target(root).await? != (branch, parent)
                    || stage_snapshot(root, &paths).await? != snapshot
                {
                    return Err(
                        "承認後に対象ファイル、ステージ、またはブランチが変わりました".into(),
                    );
                }
                let options = worktree_filter_options(root).await?;
                let mut args: Vec<_> = options.iter().map(String::as_str).collect();
                args.extend(["add", "--"]);
                args.extend(paths.iter().map(String::as_str));
                launch(root, &args, false).await?;
                Ok(json!({"status":"staged","paths":paths}))
            }
            Self::Commit {
                branch,
                parent,
                diff,
                message,
            } => {
                if !has_repository(root)?
                    || commit_target(root).await? != (branch.clone(), parent.clone())
                {
                    return Err("承認後にブランチまたはHEADが変わりました".into());
                }
                let tree = launch(root, &["write-tree"], false).await?;
                let tree = tree.trim();
                let empty;
                let base = if let Some(ref parent) = parent {
                    parent
                } else {
                    empty = launch(root, &["hash-object", "-w", "-t", "tree", "--stdin"], false)
                        .await?;
                    empty.trim()
                };
                let mut compare = DIFF.to_vec();
                compare.extend([base, tree, "--"]);
                if launch(root, &compare, false).await? != diff {
                    return Err(
                        "承認後にステージ済みの差分が変わりました。再確認してください".into(),
                    );
                }
                let mut commit = vec!["commit-tree", tree, "-m", &message];
                if let Some(ref parent) = parent {
                    commit.extend(["-p", parent]);
                }
                let id = launch(root, &commit, false).await?;
                let id = id.trim();
                let zero = "0".repeat(id.len());
                launch(
                    root,
                    &[
                        "update-ref",
                        "--no-deref",
                        "-m",
                        "MokujiCode: commit",
                        &branch,
                        id,
                        parent.as_deref().unwrap_or(&zero),
                    ],
                    false,
                )
                .await?;
                Ok(json!({"status":"committed","commit":id,"branch":branch}))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一時リポジトリで、承認の前後に差分が変わった場合と初回コミットを検証する
    #[test]
    fn approves_only_the_reviewed_staged_tree() {
        tauri::async_runtime::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().canonicalize().unwrap();
            let init = prepare(&root, "git_init", "{}").await.unwrap();
            assert!(init.preview(&root).unwrap().contains("git init"));
            assert!(!root.join(".git").exists());
            init.finish(&root).await.unwrap();
            launch(
                &root,
                &["config", "--local", "user.name", "Mokuji Test"],
                false,
            )
            .await
            .unwrap();
            launch(
                &root,
                &["config", "--local", "user.email", "fixture@example.invalid"],
                false,
            )
            .await
            .unwrap();
            std::fs::write(root.join(".gitignore"), "*.tmp\n").unwrap();
            std::fs::write(root.join("keep.txt"), "unstaged\n").unwrap();
            launch(&root, &["add", "--", ".gitignore"], false)
                .await
                .unwrap();
            let status = prepare(&root, "git_status", "{}")
                .await
                .unwrap()
                .finish(&root)
                .await
                .unwrap();
            assert!(status["output"].as_str().unwrap().contains("?? keep.txt"));
            let diff = prepare(&root, "git_diff", r#"{"staged":true,"path":".gitignore"}"#)
                .await
                .unwrap()
                .finish(&root)
                .await
                .unwrap();
            assert!(diff["output"].as_str().unwrap().contains("+*.tmp"));
            let candidate = crate::agent_changes::propose(
                &root,
                "propose_edit",
                r#"{"path":".gitignore","old_text":"*.tmp","new_text":"*.txt"}"#,
            )
            .unwrap();
            assert_eq!(candidate.path, ".gitignore");
            let message = r#"{"message":"Record ignore rules"}"#;
            let pending = prepare(&root, "git_commit", message).await.unwrap();
            let preview = pending.preview(&root).unwrap();
            assert!(preview.contains("+*.tmp") && !preview.contains("keep.txt"));
            std::fs::write(root.join(".gitignore"), "*.bak\n").unwrap();
            launch(&root, &["add", "--", ".gitignore"], false)
                .await
                .unwrap();
            let refused = pending.finish(&root).await.unwrap_err();
            assert!(refused.contains("ステージ済み"), "{refused}");
            let commit = prepare(&root, "git_commit", message)
                .await
                .unwrap()
                .finish(&root)
                .await
                .unwrap();
            assert_eq!(commit["status"], "committed");
            let log = prepare(&root, "git_log", r#"{"path":".gitignore","limit":1}"#)
                .await
                .unwrap()
                .finish(&root)
                .await
                .unwrap();
            assert!(log["output"]
                .as_str()
                .unwrap()
                .contains("Record ignore rules"));
            let details = json!({"commit":commit["commit"],"path":".gitignore"});
            let show = prepare(&root, "git_show", &details.to_string())
                .await
                .unwrap()
                .finish(&root)
                .await
                .unwrap();
            assert!(show["output"].as_str().unwrap().contains("+*.bak"));
            assert_eq!(
                launch(&root, &["ls-tree", "--name-only", "HEAD"], false)
                    .await
                    .unwrap()
                    .trim(),
                ".gitignore"
            );
            std::fs::write(root.join(".gitignore"), "*.bak\n*.log\n").unwrap();
            launch(&root, &["add", "--", ".gitignore"], false)
                .await
                .unwrap();
            let next = prepare(&root, "git_commit", r#"{"message":"Extend ignore rules"}"#)
                .await
                .unwrap();
            assert_eq!(next.finish(&root).await.unwrap()["status"], "committed");
        });
    }
}
