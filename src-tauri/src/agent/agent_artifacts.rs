// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-21
// 元の依頼ごとに成果物を記録し、候補の状態とディスクを照合する

use super::{agent_history::Turn, tool_path};
use crate::agent_changes::{normalize_relative, Proposal};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::Path, sync::LazyLock};

const MAX_TARGETS: usize = 32;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ArtifactProgress {
    pub(super) origin: usize,
    targets: Vec<ArtifactTarget>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ArtifactTarget {
    path: String,
    kind: ArtifactKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ArtifactKind {
    File,
    Directory,
    Dependency,
}

/// 成果物には、アプリが作業フォルダー内で扱える相対パスだけを登録する
fn artifact_path(path: &str) -> Option<&str> {
    let path = normalize_relative(path).ok()?;
    (path.len() <= 1024 && !path.contains(['?', '#']) && !path.chars().any(char::is_control))
        .then_some(path)
}

impl ArtifactProgress {
    /// 新しい依頼の成果物リストを用意する
    pub(super) fn new(origin: usize) -> Self {
        Self {
            origin,
            targets: Vec::new(),
        }
    }

    /// 同じ対象を一件にまとめ、依存として見つけたファイルは明示的な要求があれば昇格する
    pub(super) fn track(&mut self, path: &str, kind: ArtifactKind) {
        let Some(path) = artifact_path(path) else {
            return;
        };
        if let Some(target) = self.targets.iter_mut().find(|target| target.path == path) {
            if target.kind == ArtifactKind::Dependency {
                target.kind = kind;
            }
        } else if self.targets.len() < MAX_TARGETS {
            self.targets.push(ArtifactTarget {
                path: path.to_owned(),
                kind,
            });
        }
    }

    /// 親フォルダー不足で候補を作れなかった場合も、次に処理するパスを覚える
    pub(super) fn track_missing_parent(&mut self, file: &str, directory: &str) {
        self.track(directory, ArtifactKind::Directory);
        self.track(file, ArtifactKind::File);
    }

    /// モデルが列挙した予定のファイルを登録する。実際の候補は別のツールで作る
    pub(super) fn record_plan(&mut self, arguments: &str) -> Result<Value, String> {
        let args: Value = serde_json::from_str(arguments).map_err(|err| err.to_string())?;
        let paths = args["paths"]
            .as_array()
            .filter(|paths| !paths.is_empty() && paths.len() <= MAX_TARGETS)
            .ok_or("pathsに作成・編集する相対パスを1〜32件指定してください")?;
        let paths = paths
            .iter()
            .map(|path| {
                path.as_str()
                    .and_then(artifact_path)
                    .ok_or("対象にはプロジェクト内の相対パスを指定してください")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let additional = paths
            .iter()
            .copied()
            .filter(|path| !self.targets.iter().any(|target| target.path == *path))
            .collect::<std::collections::HashSet<_>>()
            .len();
        if self.targets.len() + additional > MAX_TARGETS {
            return Err("この依頼に登録できる成果物は最大32件です".into());
        }
        for path in &paths {
            self.track(path, ArtifactKind::File);
        }
        Ok(
            json!({"paths":paths,"state":"tracked","message":"Use a proposal tool to supply the actual change."}),
        )
    }

    /// 候補からパスを取得し、HTMLに静的に記述されたローカルスクリプトも追跡する
    pub(super) fn track_proposal(&mut self, proposal: &Proposal) {
        static SCRIPT: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r#"(?is)<script\b[^>]*?\s+src\s*=\s*["']([^"']+\.(?:m?js))["']"#)
                .expect("HTML script path pattern")
        });
        if !proposal.files.is_empty() {
            for file in &proposal.files {
                self.track_proposal(file);
            }
            return;
        }
        self.track(
            &proposal.path,
            if proposal.directory {
                ArtifactKind::Directory
            } else {
                ArtifactKind::File
            },
        );
        if proposal.directory || !proposal.path.to_ascii_lowercase().ends_with(".html") {
            return;
        }
        static HTML_COMMENT: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?s)<!--.*?(?:-->|\z)").expect("HTML comment pattern")
        });
        let markup = HTML_COMMENT.replace_all(&proposal.new_text, "");
        for capture in SCRIPT.captures_iter(&markup) {
            let src = &capture[1];
            if src.starts_with('/') || src.contains([':', '\\']) {
                continue;
            }
            let mut parts = proposal.path.split('/').collect::<Vec<_>>();
            parts.pop();
            let mut inside = true;
            for part in src.split('/') {
                match part {
                    "." => (),
                    ".." if parts.pop().is_some() => (),
                    ".." => {
                        inside = false;
                        break;
                    }
                    _ => parts.push(part),
                }
            }
            if inside {
                self.track(&parts.join("/"), ArtifactKind::Dependency);
            }
        }
    }

    /// 候補の適用記録と現在のファイルを照合して、画面と次回入力に同じ進捗を返す
    pub(super) fn status(&self, root: &Path, history: &[Turn], current: &[Proposal]) -> Vec<Value> {
        let proposals = history
            .get(self.origin..)
            .into_iter()
            .flatten()
            .flat_map(|turn| &turn.proposals)
            .chain(current)
            .collect::<Vec<_>>();
        self.targets.iter().map(|target| {
            let exists = tool_path(root, &target.path).is_ok_and(|path| {
                if target.kind == ArtifactKind::Directory { path.is_dir() } else { path.is_file() }
            });
            let proposal = proposals.iter().rev().find(|p| p.paths().contains(&target.path.as_str()));
            let state = match proposal {
                Some(p) if !p.applied => "pending_review",
                Some(_) if exists => "applied",
                None if exists && target.kind != ArtifactKind::File => "exists",
                _ => "needs_proposal",
            };
            json!({"path":target.path,"kind":target.kind,"state":state,"proposal_id":proposal.map(|p| &p.id)})
        }).collect()
    }
}

/// 直前のターンが属する作業だけを復元する。別の依頼を挟んだときに過去の未適用候補で送信を止めない
pub(super) fn resume(root: &Path, history: &[Turn], origin: usize) -> Option<ArtifactProgress> {
    let turn = history
        .get(origin..)?
        .iter()
        .rev()
        .find(|turn| turn.artifact_progress.is_some())?;
    let progress = turn.artifact_progress.as_ref()?;
    if progress.origin != origin {
        return None;
    }
    (turn.implementation_pending
        || progress.status(root, history, &[]).iter().any(|item| {
            matches!(
                item["state"].as_str(),
                Some("needs_proposal" | "pending_review")
            )
        }))
    .then(|| progress.clone())
}

/// 描画のたびにディスクと候補の現在値を照合し、適用や削除の直後も状態を更新する
pub(super) fn refresh_view(root: &Path, turns: &mut [Turn]) {
    if let Some(last) = turns.last() {
        let statuses = last
            .artifact_progress
            .clone()
            .or_else(|| resume(root, turns, last.resumed_from?))
            .map(|progress| progress.status(root, turns, &[]))
            .unwrap_or_default();
        if let Some(last) = turns.last_mut() {
            last.artifact_status = statuses;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 利用者の指定とモデルの登録が、先頭の ./ の有無にかかわらず一件になる
    #[test]
    fn tracks_dot_prefixed_and_plain_paths_as_one_target() {
        let mut progress = ArtifactProgress::new(0);
        progress.track("./pastel-room_ik.html", ArtifactKind::File);
        assert_eq!(progress.targets.len(), 1);
        let plan = progress
            .record_plan(r#"{"paths":["pastel-room_ik.html"]}"#)
            .unwrap();
        assert_eq!(plan["paths"], json!(["pastel-room_ik.html"]));
        assert_eq!(progress.targets.len(), 1);
        assert_eq!(progress.targets[0].path, "pastel-room_ik.html");
    }

    /// 再開元が一致する場合に限り未完了の成果物を引き継ぐ
    #[test]
    fn resume_only_selected_origin() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let mut history: Vec<Turn> = serde_json::from_value(json!([
            {"prompt":"Create demo.html", "answer":"Pending", "tools":[],
             "implementation_pending":true,
             "artifact_progress":{"origin":0,"targets":[{"path":"demo.html","kind":"file"}]}},
            {"prompt":"Read MANUAL.md", "answer":"Reviewed", "tools":["read_file"]}
        ]))
        .unwrap();
        assert_eq!(
            resume(&root, &history, 0).unwrap().targets[0].path,
            "demo.html"
        );
        assert!(resume(&root, &history, 1).is_none());

        std::fs::write(root.join("demo.js"), "").unwrap();
        history.push(
            serde_json::from_value(json!({
                "prompt":"Implement a newer task","answer":"Finished","tools":[],
                "artifact_progress":{"origin":2,"targets":[{"path":"demo.js","kind":"dependency"}]}
            }))
            .unwrap(),
        );
        assert!(resume(&root, &history, 2).is_none());
    }
}
