// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 依頼の種類と訂正の関係をモデルの構造化回答から受け取る

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Intent {
    pub implementation: bool,
    pub correction: bool,
    pub issue_id: Option<String>,
    pub resume: bool,
    pub resume_turn: Option<usize>,
    pub syntax_repair: bool,
    pub staged: bool,
    pub proposal_only: bool,
    pub save_path: Option<String>,
    pub targets: Vec<String>,
    pub related_turn: Option<usize>,
}


/// 通常のツール引数から作業の種別だけを分離する。利用者の文章やファイル本文は解析しない
pub(crate) fn supported(name: &str) -> bool {
    matches!(name, "read_file" | "file_info" | "search_files" | "list_files" | "plan_artifacts" | "create_directory" | "propose_file" | "propose_edit" | "propose_edit_lines" | "propose_edits")
}

pub(super) fn separate(name: &str, args: &str, len: usize) -> Option<(String, Option<String>, Option<usize>)> {
    if !supported(name) { return None; }
    let mut value: Value = serde_json::from_str(args).ok()?;
    let fields = value.as_object_mut()?;
    let issue = fields.remove("issue_id");
    let mode = fields.remove("request_mode");
    let back = fields.remove("turns_back");
    if issue.is_none() && mode.is_none() && back.is_none() { return None; }
    let index = match back {
        None => len.checked_sub(1),
        Some(v) => v.as_u64().filter(|n| (1..=3).contains(n)).and_then(|n| len.checked_sub(n as usize)),
    };
    let valid = mode.as_ref().and_then(Value::as_str).filter(|m| matches!(*m, "implement" | "correct" | "resume" | "staged" | "syntax_repair" | "proposal_only"));
    Some((value.to_string(), valid.map(str::to_owned), index))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_only_top_level() {
        let (args, mode, index) = separate("propose_file", r#"{"request_mode":"correct","turns_back":2,"issue_id":"I:p","content":"resume"}"#, 3).unwrap();
        assert_eq!(args, r#"{"content":"resume"}"#);
        assert_eq!(mode.as_deref(), Some("correct"));
        assert_eq!(index, Some(1));
        let (_, mode, index) = separate("read_file", r#"{"request_mode":"yes","turns_back":4}"#, 5).unwrap();
        assert!(mode.is_none() && index.is_none());
        assert!(separate("git_commit", r#"{"request_mode":"implement"}"#, 0).is_none());
    }
}
