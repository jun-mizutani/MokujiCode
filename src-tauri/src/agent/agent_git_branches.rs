// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-10
// ブランチ操作の承認用計画と、作業ツリーを保護する検証を扱う

use super::{commit_target, launch, launch_result, worktree_filter_options, Operation};
use serde_json::{json, Value};
use std::path::Path;

#[path = "agent_git_resolution.rs"]
mod resolution;
pub(crate) use resolution::Resolution;

pub(crate) const BRANCH_TOOLS: &[&str] = &[
    "git_branches",
    "git_create_branch",
    "git_switch_branch",
    "git_merge",
];

pub(crate) struct BranchPlan {
    current: String,
    head: String,
    branch: String,
    kind: BranchKind,
}

enum BranchKind {
    Create,
    Switch {
        tip: String,
    },
    Merge {
        tip: String,
        fast_forward: bool,
        comparison: String,
    },
}

/// ローカルブランチの使い捨て表示ではなく、現在の参照と完全なコミットIDを返す
pub(super) async fn prepare(root: &Path, tool: &str, fields: &Value) -> Result<Operation, String> {
    if tool == "git_branches" {
        let output = launch(
            root,
            &[
                "for-each-ref",
                "--sort=refname",
                "--format=%(HEAD) %(refname:lstrip=2) %(objectname)",
                "refs/heads",
            ],
            false,
        )
        .await?;
        let current = launch(root, &["symbolic-ref", "--quiet", "HEAD"], false)
            .await
            .ok();
        return Ok(Operation::Read(
            json!({"status":"ok", "output":output, "current_branch":current.and_then(|name| name.trim().strip_prefix("refs/heads/").map(str::to_owned))}),
        ));
    }
    let name = fields["branch"]
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 240
                && !s.starts_with('-')
                && !s.starts_with("refs/")
                && *s != "HEAD"
                && !s.contains(['\\', ':'])
                && !s.chars().any(char::is_control)
        })
        .ok_or("branchはローカルブランチ名で指定してください")?;
    let branch = format!("refs/heads/{name}");
    launch(root, &["check-ref-format", &branch], false).await?;
    let (current, head) = commit_target(root).await?;
    let head = head.ok_or("初回コミットを作成してからブランチを操作してください")?;
    let tip = branch_tip(root, &branch).await?;
    if tool == "git_create_branch" {
        if tip.is_some() {
            return Err("同じ名前のブランチが存在します".into());
        }
        return Ok(Operation::Branch(BranchPlan {
            current,
            head,
            branch,
            kind: BranchKind::Create,
        }));
    }
    let tip =
        tip.ok_or("選んだローカルブランチが存在しません。git_branchesで名前を確認してください")?;
    if tool == "git_switch_branch" && branch == current {
        return Ok(Operation::Read(
            json!({"status":"already_on_branch", "branch":branch, "commit":head}),
        ));
    }
    require_clean(root).await?;
    let kind = if tool == "git_switch_branch" {
        verify_checkout(root, &head, &tip).await?;
        BranchKind::Switch { tip }
    } else {
        let base = launch(root, &["merge-base", "--all", &head, &tip], false)
            .await
            .map_err(|error| format!("共通の履歴を確認できません: {error}"))?;
        if base.lines().any(|id| id == tip) {
            return Ok(Operation::Read(
                json!({"status":"already_up_to_date", "branch":current, "source_branch":branch, "commit":head}),
            ));
        }
        let fast_forward = base.lines().any(|id| id == head);
        if fast_forward {
            verify_checkout(root, &head, &tip).await?;
        }
        let comparison = launch(
            root,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("{head}...{tip}"),
            ],
            false,
        )
        .await?;
        BranchKind::Merge {
            tip,
            fast_forward,
            comparison,
        }
    };
    Ok(Operation::Branch(BranchPlan {
        current,
        head,
        branch,
        kind,
    }))
}

/// 承認と実行直前に、対象名そのものの参照を解決する
async fn branch_tip(root: &Path, branch: &str) -> Result<Option<String>, String> {
    let refs = launch(
        root,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname) %(symref)",
            branch,
        ],
        false,
    )
    .await?;
    for line in refs.lines() {
        let mut words = line.split_whitespace();
        if let (Some(id), Some(name)) = (words.next(), words.next()) {
            if name == branch {
                if words.next().is_some() {
                    return Err("間接参照のブランチはターミナルで操作してください".into());
                }
                return Ok(Some(id.to_owned()));
            }
        }
    }
    Ok(None)
}

/// ステージ済み・未ステージ・未追跡の作業を保護し、自動stashを使わない
async fn require_clean(root: &Path) -> Result<(), String> {
    let options = worktree_filter_options(root).await?;
    let mut args: Vec<_> = options.iter().map(String::as_str).collect();
    args.extend([
        "--no-optional-locks",
        "status",
        "--porcelain=v1",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ]);
    if !launch(root, &args, false).await?.is_empty() {
        return Err(
            "作業ツリーとステージを整理してからブランチを切り替えるかマージしてください".into(),
        );
    }
    Ok(())
}

/// 書き換えるパスを確かめ、外部フィルターやサブモジュールの更新が必要な場合は処理を止める
async fn verify_checkout(root: &Path, head: &str, target: &str) -> Result<(), String> {
    let entries = launch(
        root,
        &[
            "diff",
            "--raw",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--ignore-submodules=none",
            head,
            target,
            "--",
        ],
        false,
    )
    .await?;
    let entries = entries
        .trim_end_matches('\0')
        .split('\0')
        .collect::<Vec<_>>();
    if entries.len() == 1 && entries[0].is_empty() {
        return Ok(());
    }
    let paths: Vec<_> = entries.chunks_exact(2).map(|entry| entry[1]).collect();
    for entry in entries.chunks_exact(2) {
        if entry[0].starts_with(":160000 ") || entry[0].split_whitespace().nth(1) == Some("160000")
        {
            return Err("サブモジュールが変わるブランチ操作はターミナルで行ってください".into());
        }
    }
    if paths.len() * 2 != entries.len()
        || paths
            .iter()
            .any(|path| path.contains(char::REPLACEMENT_CHARACTER))
    {
        return Err("変更されるファイルを確認できません".into());
    }
    for batch in paths.chunks(128) {
        let tree = format!("--source={target}");
        let mut args = vec!["check-attr", &tree, "-z", "filter", "--"];
        args.extend(batch.iter().copied());
        let attrs = launch(root, &args, false).await?;
        let values = attrs.split('\0').collect::<Vec<_>>();
        if values.len() != batch.len() * 3 + 1
            || !values
                .chunks_exact(3)
                .all(|parts| matches!(parts[2], "unspecified" | "unset"))
        {
            return Err(
                "外部Gitフィルター対象を含むブランチ操作はターミナルで行ってください".into(),
            );
        }
    }
    Ok(())
}

/// 独自の外部マージドライバーを起動せず、競合のない場合だけマージ結果のツリーを得る
async fn merge_tree(root: &Path, head: &str, tip: &str) -> Result<MergeTree, String> {
    let keys = launch(root, &["config", "--null", "--name-only", "--list"], false).await?;
    if keys
        .split('\0')
        .any(|key| key.starts_with("merge.") && key.ends_with(".driver"))
    {
        return Err(
            "外部マージドライバーを設定しているリポジトリはターミナルでマージしてください".into(),
        );
    }
    let result = launch_result(
        root,
        &[
            "-c",
            "merge.renormalize=false",
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--messages",
            "-z",
            head,
            tip,
        ],
        false,
    )
    .await?;
    let conflict = result.status.code() == Some(1);
    let output = if conflict {
        String::from_utf8(result.stdout).map_err(|_| "Git出力をUTF-8として表示できません")?
    } else {
        result
            .checked_output()
            .map_err(|error| format!("マージ結果を計算できませんでした: {error}"))?
    };
    let mut records = output.split_terminator('\0');
    let tree = records.next().ok_or("マージ結果のツリーを確認できません")?;
    if tree.len() != head.len() || !tree.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("マージ結果のツリーを確認できません".into());
    }
    let conflict = conflict.then(|| conflict_paths(records));
    Ok(MergeTree {
        id: tree.into(),
        conflict,
    })
}

struct MergeTree {
    id: String,
    conflict: Option<ConflictPaths>,
}

struct ConflictPaths {
    paths: std::collections::BTreeSet<String>,
    text_only: bool,
}

impl ConflictPaths {
    /// 作業ツリーを更新する前に、競合したリポジトリ相対パスを結果へ添える
    fn message(&self) -> String {
        let mut message = "競合が発生したためマージを中止しました。ブランチ、ステージ、作業ツリーは操作前の状態です。".to_owned();
        if !self.paths.is_empty() {
            message.push_str("\n\n競合したパス");
            for path in &self.paths {
                message.push('\n');
                if path.chars().any(char::is_control) {
                    message.push_str(&format!("{path:?}"));
                } else {
                    message.push_str(path);
                }
            }
        }
        message
    }
}

/// Gitが区切ったファイル一覧と実際の競合通知を読み、本文の競合だけをアプリで解決できる対象にする
fn conflict_paths(mut records: impl Iterator<Item = impl AsRef<str>>) -> ConflictPaths {
    let mut paths = records
        .by_ref()
        .take_while(|path| !path.as_ref().is_empty())
        .map(|path| path.as_ref().to_owned())
        .collect::<std::collections::BTreeSet<_>>();
    let remaining = records.collect::<Vec<_>>();
    let mut cursor = 0;
    let mut text_only = true;
    let mut saw_conflict = false;
    while let Some(count) = remaining
        .get(cursor)
        .and_then(|field| field.as_ref().parse::<usize>().ok())
    {
        if count >= remaining.len() - cursor - 1 {
            break;
        }
        let first_path = cursor + 1;
        let kind = first_path + count;
        let label = remaining[kind].as_ref();
        if label.starts_with("CONFLICT") {
            saw_conflict = true;
            text_only &= label == "CONFLICT (contents)";
            paths.extend(
                remaining[first_path..kind]
                    .iter()
                    .map(|path| path.as_ref().to_owned()),
            );
        }
        cursor = kind + 2;
    }
    ConflictPaths {
        paths,
        text_only: text_only && saw_conflict,
    }
}

impl BranchPlan {
    /// 操作前にリポジトリ、現在の参照、対象の参照と版を表示する
    pub(super) fn preview(&self, root: &Path) -> String {
        let (operation, tip, note) = match &self.kind {
            BranchKind::Create => (
                "git branch",
                self.head.as_str(),
                "Create only; keep the current branch.".to_owned(),
            ),
            BranchKind::Switch { tip } => (
                "git switch",
                tip.as_str(),
                "Switch the saved working tree to the selected branch.".to_owned(),
            ),
            BranchKind::Merge {
                tip,
                fast_forward,
                comparison,
            } => (
                "git merge",
                tip.as_str(),
                format!(
                    "{}\nCommits unique to current / source: {}",
                    if *fast_forward {
                        "Fast-forward the current branch."
                    } else {
                        "Build a merge commit if Git finds no conflicts."
                    },
                    comparison
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" / ")
                ),
            ),
        };
        format!(
            "{operation}\n{}\n\nCurrent: {}\nHEAD: {}\nTarget: {}\nCommit: {}\n\n{}",
            root.display(),
            self.current,
            self.head,
            self.branch,
            tip,
            note
        )
    }

    /// 作成は参照だけを追加し、切り替えとマージは保存済みの作業ツリーを更新する
    pub(super) fn changes_worktree(&self) -> bool {
        !matches!(self.kind, BranchKind::Create)
    }

    /// 承認後に参照・作業ツリー・取り込み先を照合し、変更があれば中止する
    pub(super) async fn finish(self, root: &Path) -> Result<Value, String> {
        self.finish_with_resolution(root, None, false).await
    }

    /// 自動マージが競合したときは、メニューだけに手修正用の仮本文と差分を渡す
    pub(super) async fn finish_with_resolution(
        self,
        root: &Path,
        resolution: Option<Resolution>,
        menu: bool,
    ) -> Result<Value, String> {
        if let Some(resolution) = &resolution {
            self.resolution_preview(root, resolution)?;
        }
        if !super::has_repository(root)?
            || commit_target(root).await? != (self.current.clone(), Some(self.head.clone()))
        {
            return Err("承認後に現在のブランチまたはHEADが変わりました".into());
        }
        let current_tip = branch_tip(root, &self.branch).await?;
        if matches!(self.kind, BranchKind::Create) {
            if current_tip.is_some() {
                return Err("承認後に対象ブランチが作成されました".into());
            }
            let zero = "0".repeat(self.head.len());
            launch(
                root,
                &[
                    "update-ref",
                    "--no-deref",
                    "-m",
                    "Mokuji: create branch",
                    &self.branch,
                    &self.head,
                    &zero,
                ],
                false,
            )
            .await?;
            return Ok(
                json!({"status":"branch_created", "branch":self.branch, "current_branch":self.current, "commit":self.head}),
            );
        }
        let tip = match &self.kind {
            BranchKind::Switch { tip } | BranchKind::Merge { tip, .. } => tip,
            BranchKind::Create => unreachable!(),
        };
        if current_tip.as_ref() != Some(tip) {
            return Err("承認後に対象ブランチのコミットが変わりました".into());
        }
        require_clean(root).await?;
        let options = worktree_filter_options(root).await?;
        let mut args: Vec<_> = options.iter().map(String::as_str).collect();
        args.extend([
            "-c",
            "submodule.recurse=false",
            "-c",
            "maintenance.auto=false",
            "-c",
            "rerere.enabled=false",
        ]);
        match &self.kind {
            BranchKind::Switch { .. } => {
                verify_checkout(root, &self.head, tip).await?;
                if commit_target(root).await? != (self.current.clone(), Some(self.head.clone()))
                    || branch_tip(root, &self.branch).await?.as_ref() != Some(tip)
                {
                    return Err("切り替え準備中にブランチの状態が変わりました".into());
                }
                args.extend([
                    "switch",
                    "--no-guess",
                    "--no-recurse-submodules",
                    "--no-overwrite-ignore",
                    "--",
                    self.branch
                        .strip_prefix("refs/heads/")
                        .unwrap_or(&self.branch),
                ]);
                launch(root, &args, false).await?;
                Ok(
                    json!({"status":"branch_switched", "branch":self.branch, "commit":tip, "worktree_changed":true}),
                )
            }
            BranchKind::Merge { fast_forward, .. } => {
                let target = if *fast_forward {
                    tip.clone()
                } else {
                    let merge = merge_tree(root, &self.head, tip).await?;
                    let tree = match (merge.conflict, resolution) {
                        (Some(conflict), Some(resolution)) => {
                            resolution
                                .build_tree(root, &self, tip, &merge.id, &conflict)
                                .await?
                        }
                        (Some(conflict), None) if menu => {
                            let message = conflict.message();
                            let files =
                                resolution::files(root, &self, tip, &merge.id, &conflict, true)
                                    .await
                                    .map_err(|error| format!("{message}\n\n{error}"))?;
                            return Ok(
                                json!({"status":"merge_conflict","message":message,"files":files,
                                "head":self.head,"tip":tip,"tree":merge.id}),
                            );
                        }
                        (Some(conflict), None) => return Err(conflict.message()),
                        (None, Some(_)) => return Err("確認後に競合の状態が変わりました".into()),
                        (None, None) => merge.id,
                    };
                    verify_checkout(root, &self.head, &tree).await?;
                    let message = format!("Merge {} into {}", self.branch, self.current);
                    launch(
                        root,
                        &[
                            "commit-tree",
                            &tree,
                            "-p",
                            &self.head,
                            "-p",
                            tip,
                            "-m",
                            &message,
                        ],
                        false,
                    )
                    .await?
                    .trim()
                    .to_owned()
                };
                if *fast_forward {
                    verify_checkout(root, &self.head, &target).await?;
                }
                if commit_target(root).await? != (self.current.clone(), Some(self.head.clone()))
                    || branch_tip(root, &self.branch).await?.as_ref() != Some(tip)
                {
                    return Err("マージ準備中にブランチの状態が変わりました".into());
                }
                require_clean(root).await?;
                let merge_options = format!(
                    "branch.{}.mergeOptions=",
                    self.current.trim_start_matches("refs/heads/")
                );
                args.extend([
                    "-c",
                    &merge_options,
                    "merge",
                    "--ff-only",
                    "--no-autostash",
                    "--no-overwrite-ignore",
                    "--no-verify-signatures",
                    "--no-edit",
                    "--no-gpg-sign",
                    &target,
                ]);
                launch(root, &args, false).await?;
                Ok(
                    json!({"status":"merged", "branch":self.current, "source_branch":self.branch,
                    "commit":target, "fast_forward":fast_forward, "worktree_changed":true}),
                )
            }
            BranchKind::Create => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::agent_git;

    async fn git(root: &Path, args: &[&str]) -> String {
        launch(root, args, false).await.unwrap().trim().into()
    }

    async fn request(root: &Path, name: &str, branch: &str) -> Result<Operation, String> {
        agent_git::prepare(root, name, &json!({"branch":branch}).to_string()).await
    }

    async fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        launch(
            &root,
            &["init", "--template=", "--initial-branch=main"],
            true,
        )
        .await
        .unwrap();
        git(&root, &["config", "--local", "user.name", "Mokuji Tests"]).await;
        git(
            &root,
            &["config", "--local", "user.email", "tests@example.invalid"],
        )
        .await;
        save(&root, "shared.txt", "base\n").await;
        (dir, root)
    }

    async fn save(root: &Path, name: &str, text: &str) {
        std::fs::write(root.join(name), text).unwrap();
        git(root, &["add", "--", name]).await;
        git(root, &["commit", "-m", name]).await;
    }

    async fn finish(root: &Path, name: &str, branch: &str) -> Value {
        request(root, name, branch)
            .await
            .unwrap()
            .finish(root)
            .await
            .unwrap()
    }

    #[test]
    fn branch_creation_switch_and_fast_forward_preserve_unapproved_changes() {
        tauri::async_runtime::block_on(async {
            let (_dir, root) = fixture().await;
            assert!(request(&root, "git_create_branch", "-f").await.is_err());
            let create = request(&root, "git_create_branch", "feature/ui")
                .await
                .unwrap();
            let preview = create.preview(&root).unwrap();
            assert!(preview.contains(root.to_str().unwrap()));
            assert!(preview.contains("Current: refs/heads/main"));
            assert!(preview.contains("Target: refs/heads/feature/ui"));
            assert!(!git(&root, &["branch", "--list"])
                .await
                .contains("feature/ui"));
            assert_eq!(
                create.finish(&root).await.unwrap()["status"],
                "branch_created"
            );
            assert_eq!(git(&root, &["branch", "--show-current"]).await, "main");

            let switch = request(&root, "git_switch_branch", "feature/ui")
                .await
                .unwrap();
            std::fs::write(root.join("untracked.txt"), "keep this").unwrap();
            assert!(switch.finish(&root).await.is_err());
            assert_eq!(git(&root, &["branch", "--show-current"]).await, "main");
            std::fs::remove_file(root.join("untracked.txt")).unwrap();

            assert_eq!(
                finish(&root, "git_switch_branch", "feature/ui").await["status"],
                "branch_switched"
            );
            save(&root, "feature.txt", "feature\n").await;
            finish(&root, "git_switch_branch", "main").await;
            let stale = request(&root, "git_merge", "feature/ui").await.unwrap();
            let tip = git(&root, &["rev-parse", "feature/ui"]).await;
            git(&root, &["branch", "-f", "feature/ui", "main"]).await;
            assert!(stale.finish(&root).await.is_err());
            assert!(!root.join("feature.txt").exists());
            git(&root, &["branch", "-f", "feature/ui", &tip]).await;

            let result = finish(&root, "git_merge", "feature/ui").await;
            assert_eq!(result["fast_forward"], true);
            assert_eq!(git(&root, &["rev-parse", "HEAD"]).await, tip);
            assert_eq!(
                std::fs::read_to_string(root.join("feature.txt")).unwrap(),
                "feature\n"
            );
            assert_eq!(
                finish(&root, "git_merge", "feature/ui").await["status"],
                "already_up_to_date"
            );
        });
    }

    #[test]
    fn divergent_merge_records_both_parents_and_conflict_leaves_worktree_intact() {
        tauri::async_runtime::block_on(async {
            let (_dir, root) = fixture().await;
            finish(&root, "git_create_branch", "topic").await;
            save(&root, "main.txt", "main\n").await;
            let main = git(&root, &["rev-parse", "HEAD"]).await;
            finish(&root, "git_switch_branch", "topic").await;
            save(&root, "topic.txt", "topic\n").await;
            let topic = git(&root, &["rev-parse", "HEAD"]).await;
            finish(&root, "git_switch_branch", "main").await;
            assert_eq!(
                finish(&root, "git_merge", "topic").await["fast_forward"],
                false
            );
            let parents = git(&root, &["show", "-s", "--format=%P", "HEAD"]).await;
            assert_eq!(parents, format!("{main} {topic}"));

            finish(&root, "git_create_branch", "conflict").await;
            save(&root, "shared.txt", "main version\n").await;
            let before = git(&root, &["rev-parse", "HEAD"]).await;
            finish(&root, "git_switch_branch", "conflict").await;
            save(&root, "shared.txt", "conflicting version\n").await;
            finish(&root, "git_switch_branch", "main").await;
            let merge = request(&root, "git_merge", "conflict").await.unwrap();
            let error = merge.finish(&root).await.unwrap_err();
            assert!(error.contains("競合したパス\nshared.txt"), "{error}");
            assert_eq!(git(&root, &["rev-parse", "HEAD"]).await, before);
            assert_eq!(git(&root, &["status", "--porcelain"]).await, "");
            assert!(!root.join(".git/MERGE_HEAD").exists());
        });
    }
    #[test]
    fn conflict_resolution_uses_explicit_choices_and_two_parents() {
        tauri::async_runtime::block_on(async {
            let (_directory, root) = fixture().await;
            save(&root, "incoming.txt", "base\n").await;
            save(&root, "manual.txt", "base\n").await;
            finish(&root, "git_create_branch", "topic").await;
            for file in ["shared.txt", "incoming.txt", "manual.txt"] {
                save(&root, file, "ours\n").await;
            }
            let ours = git(&root, &["rev-parse", "HEAD"]).await;
            finish(&root, "git_switch_branch", "topic").await;
            for file in ["shared.txt", "incoming.txt", "manual.txt"] {
                save(&root, file, "theirs\n").await;
            }
            let theirs = git(&root, &["rev-parse", "HEAD"]).await;
            finish(&root, "git_switch_branch", "main").await;
            let index = std::fs::read(root.join(".git/index")).unwrap();
            let plan = request(&root, "git_merge", "topic").await.unwrap();
            let conflict = plan.finish_menu(&root, None).await.unwrap();
            assert_eq!(conflict["status"], "merge_conflict");
            assert_eq!(conflict["files"].as_array().unwrap().len(), 3);
            assert!(conflict["files"][0]["diff"]
                .as_str()
                .unwrap()
                .contains("+theirs"));
            assert_eq!(std::fs::read(root.join(".git/index")).unwrap(), index);
            assert_eq!(git(&root, &["rev-parse", "HEAD"]).await, ours);
            let resolution = serde_json::from_value(json!({
                "root":root, "head":ours, "tip":theirs, "tree":conflict["tree"],
                "choices":{"shared.txt":{"kind":"current"},"incoming.txt":{"kind":"incoming"},
                    "manual.txt":{"kind":"manual","content":"resolved manually\n"}}
            }))
            .unwrap();
            let plan = request(&root, "git_merge", "topic").await.unwrap();
            assert!(plan
                .menu_preview(&root, Some(&resolution))
                .unwrap()
                .unwrap()
                .contains("manual.txt"));
            let merged = plan.finish_menu(&root, Some(resolution)).await.unwrap();
            assert_eq!(merged["status"], "merged");
            assert_eq!(
                git(&root, &["show", "-s", "--format=%P", "HEAD"]).await,
                format!("{ours} {theirs}")
            );
            assert_eq!(
                std::fs::read_to_string(root.join("shared.txt")).unwrap(),
                "ours\n"
            );
            assert_eq!(
                std::fs::read_to_string(root.join("incoming.txt")).unwrap(),
                "theirs\n"
            );
            assert_eq!(
                std::fs::read_to_string(root.join("manual.txt")).unwrap(),
                "resolved manually\n"
            );
            assert_eq!(git(&root, &["status", "--porcelain"]).await, "");
        });
    }
}
