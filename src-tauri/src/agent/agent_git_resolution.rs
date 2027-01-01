// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-10
// 対象コミットの差分を読み、作業用インデックスだけでマージの解決内容を組み立てる

use super::{launch, BranchKind, BranchPlan, ConflictPaths};
use crate::agent::agent_git::launch_with_index;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

const MAX_CONTENT: usize = 128 * 1024;
const UNSUPPORTED: &str = "この競合はターミナルで解決してください";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Resolution {
    root: PathBuf,
    head: String,
    tip: String,
    tree: String,
    choices: BTreeMap<String, Choice>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Choice {
    Current,
    Incoming,
    Manual { content: String },
}

#[derive(Serialize)]
pub(super) struct File {
    path: String,
    #[serde(skip)]
    mode: String,
    #[serde(skip)]
    current: String,
    #[serde(skip)]
    incoming: String,
    draft: String,
    diff: String,
}

/// 指定コミット上の正確なパスと属性を検査し、通常のテキストだけを手修正の対象にする
pub(super) async fn files(
    root: &Path,
    plan: &BranchPlan,
    tip: &str,
    tree: &str,
    conflict: &ConflictPaths,
    diff: bool,
) -> Result<Vec<File>, String> {
    if !conflict.text_only || !(1..=32).contains(&conflict.paths.len()) {
        return Err(UNSUPPORTED.into());
    }
    let mut bytes = 0;
    let mut files = Vec::new();
    for path in &conflict.paths {
        if path.chars().any(char::is_control) {
            return Err(UNSUPPORTED.into());
        }
        let mode = file_mode(root, &plan.head, path).await?;
        if file_mode(root, tip, path).await? != mode || file_mode(root, tree, path).await? != mode {
            return Err(UNSUPPORTED.into());
        }
        let current = file_text(root, &plan.head, path).await?;
        let incoming = file_text(root, tip, path).await?;
        let draft = file_text(root, tree, path).await?;
        let difference = if diff {
            launch(
                root,
                &[
                    "diff",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                    &plan.head,
                    tip,
                    "--",
                    path,
                ],
                false,
            )
            .await?
        } else {
            String::new()
        };
        bytes += current.len() + incoming.len() + draft.len() + difference.len();
        if bytes > 1024 * 1024 {
            return Err("競合の表示上限を超えました。ターミナルで解決してください".into());
        }
        files.push(File {
            path: path.clone(),
            mode,
            current,
            incoming,
            draft,
            diff: difference,
        });
    }
    Ok(files)
}

/// ワイルドカードを展開せず、ツリーで該当する1ファイルの実行属性を得る
async fn file_mode(root: &Path, tree: &str, path: &str) -> Result<String, String> {
    let listing = launch(
        root,
        &["ls-tree", "--full-tree", "-z", tree, "--", path],
        false,
    )
    .await?;
    let entry = listing.strip_suffix('\0').ok_or(UNSUPPORTED)?;
    let (header, entry_path) = entry.split_once('\t').ok_or(UNSUPPORTED)?;
    let mode = header.split_whitespace().next().ok_or(UNSUPPORTED)?;
    if path != entry_path || !matches!(mode, "100644" | "100755") {
        return Err(UNSUPPORTED.into());
    }
    Ok(mode.into())
}

/// チェックアウトや外部フィルターを使わずにGitの保存本文を読む
async fn file_text(root: &Path, tree: &str, path: &str) -> Result<String, String> {
    let content = launch(
        root,
        &["cat-file", "blob", &format!("{tree}:{path}")],
        false,
    )
    .await?;
    if content
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(UNSUPPORTED.into());
    }
    Ok(content)
}

impl BranchPlan {
    /// 選択を見せた時点の取り込み元と取り込み先が残っている場合に限り、操作確認を作る
    pub(in crate::agent::agent_git) fn resolution_preview(
        &self,
        root: &Path,
        resolution: &Resolution,
    ) -> Result<String, String> {
        let BranchKind::Merge {
            tip,
            fast_forward: false,
            ..
        } = &self.kind
        else {
            return Err("競合の解決対象が変わりました".into());
        };
        if resolution.root != root
            || resolution.head != self.head
            || &resolution.tip != tip
            || !(1..=32).contains(&resolution.choices.len())
        {
            return Err("競合の解決対象が変わりました".into());
        }
        let mut preview = self.preview(root);
        preview.push_str("\n\n解決内容でマージを完了");
        for (path, choice) in &resolution.choices {
            let label = match choice {
                Choice::Current => "現在側を採用",
                Choice::Incoming => "取り込み側を採用",
                Choice::Manual { content }
                    if content.len() <= MAX_CONTENT && !content.contains('\0') =>
                {
                    "修正した本文を採用"
                }
                Choice::Manual { .. } => return Err(UNSUPPORTED.into()),
            };
            if path.chars().any(char::is_control) {
                preview.push_str(&format!("\n{path:?} · {label}"));
            } else {
                preview.push_str(&format!("\n{path} · {label}"));
            }
        }
        Ok(preview)
    }
}

impl Resolution {
    /// すべての競合に一つずつ解決が指定されたことを照合し、一時インデックスへだけ記録する
    pub(super) async fn build_tree(
        self,
        root: &Path,
        plan: &BranchPlan,
        tip: &str,
        tree: &str,
        conflict: &ConflictPaths,
    ) -> Result<String, String> {
        if self.tree != tree || !self.choices.keys().eq(conflict.paths.iter()) {
            return Err("確認後に競合の状態が変わりました".into());
        }
        let files = files(root, plan, tip, tree, conflict, false).await?;
        let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
        let index = directory.path().join("index");
        let blob = directory.path().join("resolved");
        let blob_path = blob.to_str().ok_or("一時ファイルのパスを確認できません")?;
        launch_with_index(root, &["read-tree", tree], false, Some(&index))
            .await?
            .checked_output()?;
        for file in files {
            let choice = self
                .choices
                .get(&file.path)
                .ok_or("競合の解決内容を確認してください")?;
            let content = match choice {
                Choice::Current => &file.current,
                Choice::Incoming => &file.incoming,
                Choice::Manual { content } => {
                    if content == &file.draft
                        || content.lines().any(|line| {
                            line.strip_suffix(&format!(" {}", plan.head))
                                .is_some_and(|marker| {
                                    !marker.is_empty() && marker.bytes().all(|byte| byte == b'<')
                                })
                                || line.strip_suffix(&format!(" {tip}")).is_some_and(|marker| {
                                    !marker.is_empty() && marker.bytes().all(|byte| byte == b'>')
                                })
                        })
                    {
                        return Err(format!("競合マーカーを取り除いてください: {}", file.path));
                    }
                    content
                }
            };
            if content.len() > MAX_CONTENT || content.contains('\0') {
                return Err(UNSUPPORTED.into());
            }
            fs::write(&blob, content).map_err(|error| error.to_string())?;
            let hash = launch(
                root,
                &["hash-object", "-w", "--no-filters", "--", blob_path],
                false,
            )
            .await?;
            let update = format!("{},{},{}", file.mode, hash.trim(), file.path);
            launch_with_index(
                root,
                &["update-index", "--cacheinfo", &update],
                false,
                Some(&index),
            )
            .await?
            .checked_output()?;
        }
        Ok(
            launch_with_index(root, &["write-tree"], false, Some(&index))
                .await?
                .checked_output()?
                .trim()
                .into(),
        )
    }
}
