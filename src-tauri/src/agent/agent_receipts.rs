// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 保存直前の候補を記録し、停止後に実ファイルの版と履歴を照合する

use super::agent_history::{save_history_turn, Turn};
use crate::agent_changes::{self, Proposal};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_RECEIPT: u64 = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Receipt {
    root: PathBuf,
    turn_index: usize,
    #[serde(default)]
    sequence: usize,
    prompt: String,
    japanese: bool,
    proposal: Proposal,
    committed: bool,
}

fn directory(session: &Path) -> PathBuf {
    session.with_extension("receipts")
}

fn receipt_path(session: &Path, id: &str) -> Result<PathBuf, String> {
    uuid::Uuid::parse_str(id).map_err(|_| "候補IDを確認してください")?;
    Ok(directory(session).join(format!("{id}.json")))
}

/// Unixでは名前の変更を含むディレクトリの更新を同期する
fn sync_directory(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    fs::File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|e| e.to_string())?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn write_receipt(session: &Path, receipt: &Receipt, overwrite: bool) -> Result<(), String> {
    let path = receipt_path(session, &receipt.proposal.id)?;
    let dir = directory(session);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if let Some(parent) = dir.parent() {
        sync_directory(parent)?;
    }
    let bytes = serde_json::to_vec(receipt).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_RECEIPT {
        return Err("保存記録が容量上限を超えています".into());
    }
    agent_changes::write_atomic(&path, &bytes, overwrite, None, || Ok(()))?;
    sync_directory(&dir)
}

/// 記録の永続化に成功した場合だけ、承認済み候補を保存する
pub(super) fn apply_recorded(
    root: &Path,
    session: &Path,
    turn_index: usize,
    sequence: usize,
    prompt: &str,
    japanese: bool,
    proposal: &Proposal,
    dirty: &[String],
) -> (Vec<PathBuf>, Option<String>) {
    let mut receipt = Receipt {
        root: root.to_owned(),
        turn_index,
        sequence,
        prompt: prompt.to_owned(),
        japanese,
        proposal: proposal.clone(),
        committed: false,
    };
    if let Err(error) = write_receipt(session, &receipt, false) {
        return (
            Vec::new(),
            Some(format!("保存前の記録を作成できませんでした: {error}")),
        );
    }
    let result = agent_changes::apply_files(root, proposal, dirty);
    if result.1.is_none() {
        for path in &result.0 {
            if let Some(parent) = path.parent() {
                let _ = sync_directory(parent);
            }
        }
        receipt.committed = true;
        // 更新に失敗しても、保存前の記録と変更後の版から復旧できる
        let _ = write_receipt(session, &receipt, true);
    } else if result.0.is_empty() {
        finish(session, &proposal.id);
    }
    result
}

/// 履歴への反映が終わった候補の記録だけを整理する
pub(super) fn finish(session: &Path, id: &str) {
    if let Ok(path) = receipt_path(session, id) {
        if fs::remove_file(path).is_ok() {
            let dir = directory(session);
            let _ = sync_directory(&dir);
            let _ = fs::remove_dir(&dir);
        }
    }
}

/// 中断した保存を実ファイルと照合し、履歴へ反映する。保存の再実行は行わない
pub(super) fn reconcile(root: &Path, session: &Path, turns: &mut Vec<Turn>) -> Result<(), String> {
    let entries = match fs::read_dir(directory(session)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let mut receipts = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|v| v.to_str()) != Some("json") {
            continue;
        }
        let mut bytes = Vec::new();
        fs::File::open(&path)
            .map_err(|e| e.to_string())?
            .take(MAX_RECEIPT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_RECEIPT {
            return Err("保存記録が容量上限を超えています".into());
        }
        let receipt: Receipt = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if receipt_path(session, &receipt.proposal.id)? != path || receipt.root != root {
            return Err("保存記録の対象プロジェクトを確認してください".into());
        }
        receipts.push(receipt);
    }
    receipts.sort_by_key(|receipt| (receipt.turn_index, receipt.sequence));
    for mut receipt in receipts {
        let index = receipt.turn_index;
        let versions = agent_changes::observed_versions(root, &receipt.proposal);
        let results = versions
            .iter()
            .filter(|(_, state)| *state == "result")
            .count();
        let applied = receipt.committed || (!versions.is_empty() && results == versions.len());
        receipt.proposal.applied = applied;
        let note = if receipt.japanese {
            format!("中断した保存記録を復旧しました。変更後の版と一致する対象は {results}/{} 件です。確認が必要な候補は Changes に残します。残作業を確認してください。", versions.len())
        } else {
            format!("Recovered an interrupted save record. {results}/{} paths match the proposed result. Review pending changes and remaining work.", versions.len())
        };
        if index > turns.len() {
            return Err("保存記録の対話位置を確認してください".into());
        }
        if index == turns.len() {
            let turn: Turn = serde_json::from_value(serde_json::json!({
                "prompt":receipt.prompt, "answer":note, "tools":[],
                "proposals":[receipt.proposal], "implementation_pending":true
            }))
            .map_err(|e| e.to_string())?;
            turns.push(turn);
            save_history_turn(session, turns, index, true)?;
        } else {
            if turns[index].prompt != receipt.prompt {
                return Err("保存記録と対話の依頼が一致しません".into());
            }
            if turns[index]
                .proposals
                .iter()
                .any(|p| p.id == receipt.proposal.id && p.applied)
            {
                finish(session, &receipt.proposal.id);
                continue;
            }
            if let Some(proposal) = turns[index]
                .proposals
                .iter_mut()
                .find(|p| p.id == receipt.proposal.id)
            {
                proposal.applied |= applied;
            } else {
                turns[index].proposals.push(receipt.proposal.clone());
            }
            turns[index].implementation_pending = true;
            turns[index].answer.push_str(&format!("\n\n{note}"));
            save_history_turn(session, turns, index, false)?;
        }
        finish(session, &receipt.proposal.id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::agent_history::load_history;
    use super::*;
    use serde_json::json;

    fn prepare(root: &Path, session: &Path, proposal: Proposal) -> Receipt {
        let receipt = Receipt {
            root: root.to_owned(),
            turn_index: 0,
            sequence: 1,
            prompt: "Create a file".into(),
            japanese: false,
            proposal,
            committed: false,
        };
        write_receipt(session, &receipt, false).unwrap();
        receipt
    }

    fn new_file(root: &Path, path: &str) -> Proposal {
        agent_changes::propose(
            root,
            "propose_file",
            &json!({"path":path,"content":"value = 1\n"}).to_string(),
        )
        .unwrap()
    }

    /// 親テストが別プロセスとして起動し、保存直後に履歴を書かず終了する
    #[test]
    fn crash_child() {
        let Some(base) = std::env::var_os("MOKUJI_RECEIPT_TEST_DIR") else {
            return;
        };
        let base = PathBuf::from(base);
        let root = base.join("project").canonicalize().unwrap();
        let session = base.join("session.json");
        let receipt = prepare(&root, &session, new_file(&root, "example.py"));
        let (_, error) = agent_changes::apply_files(&root, &receipt.proposal, &[]);
        assert!(error.is_none());
        std::process::exit(73);
    }

    #[test]
    fn recovers_after_process_exits_between_save_and_history() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("project");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let session = base.path().join("session.json");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "agent::agent_receipts::tests::crash_child",
                "--nocapture",
            ])
            .env("MOKUJI_RECEIPT_TEST_DIR", base.path())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(73));
        let mut turns = load_history(&session).unwrap();
        assert!(turns.is_empty());
        reconcile(&root, &session, &mut turns).unwrap();
        assert_eq!(turns.len(), 1);
        assert!(turns[0].proposals[0].applied);
        assert_eq!(
            fs::read_to_string(root.join("example.py")).unwrap(),
            "value = 1\n"
        );
        assert!(!directory(&session).exists());
        reconcile(&root, &session, &mut turns).unwrap();
        assert_eq!(load_history(&session).unwrap().len(), 1);
    }

    #[test]
    fn pending_and_conflicting_receipts_never_write_files() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("project");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let session = base.path().join("session.json");
        let receipt = prepare(&root, &session, new_file(&root, "example.py"));
        fs::write(root.join("example.py"), "external\n").unwrap();
        let mut turns = Vec::new();
        reconcile(&root, &session, &mut turns).unwrap();
        assert!(!turns[0].proposals[0].applied);
        assert!(turns[0].answer.contains("0/1"));
        assert_eq!(
            fs::read_to_string(root.join("example.py")).unwrap(),
            "external\n"
        );
        assert!(agent_changes::apply_files(&root, &receipt.proposal, &[])
            .1
            .is_some());
    }

    #[test]
    fn partial_group_stays_pending_and_preserves_external_changes() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("project");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let session = base.path().join("session.json");
        let proposal = agent_changes::propose(&root, "propose_edits",
            &json!({"edits":[],"creates":[{"path":"one.py","content":"one"},{"path":"two.py","content":"two"}]}).to_string()).unwrap();
        let receipt = prepare(&root, &session, proposal);
        agent_changes::apply(&root, &receipt.proposal.files[0], &[]).unwrap();
        fs::write(root.join("two.py"), "external").unwrap();
        let mut turns = Vec::new();
        reconcile(&root, &session, &mut turns).unwrap();
        assert!(!turns[0].proposals[0].applied);
        assert!(turns[0].answer.contains("1/2"));
        assert_eq!(fs::read_to_string(root.join("two.py")).unwrap(), "external");
        assert!(agent_changes::apply_files(&root, &receipt.proposal, &[])
            .1
            .is_some());
    }

    #[test]
    fn already_recorded_proposal_is_not_duplicated() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("project");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let session = base.path().join("session.json");
        let receipt = prepare(&root, &session, new_file(&root, "example.py"));
        let mut proposal = receipt.proposal.clone();
        agent_changes::apply(&root, &proposal, &[]).unwrap();
        proposal.applied = true;
        let turn: Turn = serde_json::from_value(json!({"prompt":"Create a file",
            "answer":"saved","tools":[],"proposals":[proposal]}))
        .unwrap();
        let mut turns = vec![turn];
        save_history_turn(&session, &turns, 0, true).unwrap();
        reconcile(&root, &session, &mut turns).unwrap();
        assert_eq!(turns[0].proposals.len(), 1);
        assert_eq!(turns[0].answer, "saved");
    }
}
