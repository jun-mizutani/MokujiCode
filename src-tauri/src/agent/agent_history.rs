// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-21
// 対話番号、往復と要約の永続化、履歴上の変更候補を管理する

use super::{
    agent_project::{active_project_location, project, RunLimits},
    agent_tools::SelectedCode,
    AgentState, Running,
};
use crate::agent_changes::{self, Proposal};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

const MAX_HISTORY_RECORD: u64 = 64 * 1024 * 1024;

/// 要約の境界は、この対話の保存済み往復の先頭から何件を反映したかで表す
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct ContextSummary {
    pub(super) through: usize,
    pub(super) text: String,
    pub(super) before_tokens: u32,
    pub(super) after_tokens: u32,
    // 採用時点のメモを記録し、境界より前の変更も次の圧縮で検出する
    #[serde(default)]
    pub(super) source_notes: Vec<(usize, SummaryNote)>,
}

#[derive(Serialize, Deserialize)]
pub struct Turn {
    /// 依頼直前に送った作業資料。最新の適用状態は毎回別に組み立てる
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) request_references: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) hook_reports: Vec<Value>,
    pub(super) prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) intent: Option<super::agent_run::intent::Intent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) selection: Option<SelectedCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) image_name: Option<String>,
    // 修正案の画面表示と、モデルが生成した最終本文を別々に保持する
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) application_report: Option<String>,
    pub(super) answer: String,
    #[serde(default)]
    pub(super) thinking: String,
    pub(super) tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) work_messages: Vec<WorkMessage>,
    /// 採用した途中要約と、その要約に含めた先頭からの操作数
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) live_summary: Option<(String,usize)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) tool_records: Vec<HistoryToolRecord>,
    // 画面用の短い記録とは分け、途中要約や保留用の置換より前の要求・結果を保存する
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) tool_exchange: Vec<Value>,
    #[serde(default)]
    pub(super) proposals: Vec<Proposal>,
    #[serde(default)]
    pub(super) error: Option<String>,
    #[serde(default)]
    pub(super) input_counts: Vec<u32>,
    #[serde(default)]
    pub(super) input_limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) context_summary: Option<ContextSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) context_restored_from: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) context_restored_manual: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) manual_summaries: Vec<ContextSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) summary_note: Option<SummaryNote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) recovery_results: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) resumed_from: Option<usize>,
    #[serde(default)]
    pub(super) tool_continuation_pending: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) implementation_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) artifact_progress: Option<super::agent_artifacts::ArtifactProgress>,
    #[serde(default, skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub(super) artifact_status: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) run_usage: Option<RunUsage>,
}

/// 一つのモデル応答の本文と、その応答で最初に要求されたツールの位置を記録する
#[derive(Serialize, Deserialize)]
pub(super) struct WorkMessage {
    pub(super) before_tool: usize,
    pub(super) text: String,
}

/// 履歴検索に使い、復元時に返す長さを抑えたツール記録
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct HistoryToolRecord {
    pub(super) call_id: String,
    pub(super) name: String,
    pub(super) arguments: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) display_arguments: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) git_repository: Option<String>,
    pub(super) result_excerpt: String,
    // 通常対話で再利用する原文。履歴検索・復元では引き続き短い抜粋を使う
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) read_result: Option<Value>,
    pub(super) succeeded: bool,
    #[serde(default)]
    pub(super) deferred: bool,
}

/// 各往復を要約するときの利用者の指定
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SummaryNote {
    Important,
    Excluded,
}

pub(super) const HISTORY_TOOL_RECORD_LIMIT: usize = 48;
pub(super) const HISTORY_TOOL_TEXT_LIMIT: usize = 600;

/// 保存記録を上限付きで履歴検索・復元ツールへ渡す
pub(super) fn execute_history_tool(
    name: &str,
    arguments: &str,
    history: &[Turn],
) -> Result<Value, String> {
    let arguments: Value =
        serde_json::from_str(arguments).map_err(|_| "JSON引数を確認してください")?;
    let object = arguments
        .as_object()
        .filter(|object| object.len() == 1)
        .ok_or("ツールの引数は指定項目を一つだけ含むJSON objectにしてください")?;

    match name {
        "search_history" => {
            let query = object
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|query| !query.is_empty() && query.chars().count() <= 256)
                .ok_or("1〜256文字のqueryを指定してください")?;
            Ok(search_history(query, history))
        }
        "restore_history" => {
            let turn_id = object
                .get("turn_id")
                .and_then(Value::as_str)
                .ok_or("search_historyの結果にあるturn_idを指定してください")?;
            let index = turn_id
                .parse::<usize>()
                .ok()
                .filter(|number| *number > 0)
                .and_then(|number| number.checked_sub(1))
                .ok_or("turn_idを確認してください")?;
            let turn = history.get(index).ok_or("指定した往復が見つかりません")?;
            Ok(restore_history(index, turn, history))
        }
        _ => Err("履歴ツール名を確認してください".into()),
    }
}

/// 現在の対話に含まれる依頼・回答・推論・ツール記録を語句で検索する
fn search_history(query: &str, history: &[Turn]) -> Value {
    let terms = query
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|term| !term.is_empty())
        .collect::<Vec<_>>();
    let mut matches = history
        .iter()
        .enumerate()
        .filter_map(|(index, turn)| {
            let tools = turn
                .tools
                .iter()
                .cloned()
                .chain(turn.tool_records.iter().map(|record| {
                    format!(
                        "{} {} {}",
                        record.name, record.arguments, record.result_excerpt
                    )
                }))
                .chain(turn.recovery_results.iter().map(Value::to_string))
                .collect::<Vec<_>>()
                .join("\n");
            let proposal_paths = turn
                .proposals
                .iter()
                .flat_map(|proposal| proposal.paths())
                .collect::<Vec<_>>()
                .join("\n");
            let notes = turn
                .work_messages
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let fields = [
                notes.as_str(),
                turn.prompt.as_str(),
                turn.answer.as_str(),
                turn.thinking.as_str(),
                tools.as_str(),
                proposal_paths.as_str(),
                turn.error.as_deref().unwrap_or_default(),
            ];
            let score = terms
                .iter()
                .map(|term| {
                    fields
                        .iter()
                        .map(|field| occurrence_count(term, field))
                        .sum::<usize>()
                })
                .sum::<usize>();
            if score == 0 {
                return None;
            }
            let tool_excerpt = turn.tool_records.iter().find_map(|record| {
                let text = format!(
                    "{} {} {}",
                    record.name, record.arguments, record.result_excerpt
                );
                terms
                    .iter()
                    .any(|term| text.to_lowercase().contains(term))
                    .then(|| history_excerpt(&text, &terms, 240))
            });
            Some((
                index,
                score,
                json!({
                    "turn_id": (index + 1).to_string(),
                    "state": turn_state(turn),
                    "signals": summary_signals(turn.summary_note),
                    "prompt_excerpt": history_excerpt(&turn.prompt, &terms, 240),
                    "answer_excerpt": history_excerpt(&turn.answer, &terms, 240),
                    "tool_excerpt": tool_excerpt,
                    "score": score
                }),
            ))
        })
        .collect::<Vec<_>>();
    matches.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| right.0.cmp(&left.0)));
    json!({
        "query": query,
        "matches": matches.into_iter().take(8).map(|(_, _, item)| item).collect::<Vec<_>>()
    })
}

/// 指定した往復の保存資料を、次のモデル入力に収まるサイズで返す
fn restore_history(index: usize, turn: &Turn, history: &[Turn]) -> Value {
    let related_turn_ids = turn
        .resumed_from
        .filter(|related| *related < history.len())
        .map(|related| vec![(related + 1).to_string()])
        .unwrap_or_default();
    let tool_records = turn
        .tool_records
        .iter()
        .take(4)
        .map(|record| {
            json!({
                "call_id": record.call_id,
                "name": record.name,
                "arguments": record.arguments,
                "result_excerpt": record.result_excerpt,
                "succeeded": record.succeeded,
                "deferred": record.deferred
            })
        })
        .collect::<Vec<_>>();
    let proposals = turn
        .proposals
        .iter()
        .take(8)
        .map(|proposal| {
            json!({
                "id": proposal.id,
                "paths": proposal.paths(),
                "directory": proposal.directory,
                "state": if proposal.applied { "applied" } else { "pending" }
            })
        })
        .collect::<Vec<_>>();
    let recovery_results = turn
        .recovery_results
        .iter()
        .take(3)
        .map(|result| history_excerpt(&result.to_string(), &[], HISTORY_TOOL_TEXT_LIMIT))
        .collect::<Vec<_>>();

    json!({
        "turn_id": (index + 1).to_string(),
        "state": turn_state(turn),
        "signals": summary_signals(turn.summary_note),
        "related_turn_ids": related_turn_ids,
        "prompt": history_excerpt(&turn.prompt, &[], 2_200),
        "answer": history_excerpt(&turn.answer, &[], 3_000),
        "thinking": history_excerpt(&turn.thinking, &[], 500),
        "work_messages": turn.work_messages.iter().rev().take(6).rev()
            .map(|m| history_excerpt(&m.text, &[], 400)).collect::<Vec<_>>(),
        "error": turn.error.as_deref().map(|error| history_excerpt(error, &[], 1_000)),
        "tools": turn.tools.iter().take(8).collect::<Vec<_>>(),
        "implementation_pending": turn.implementation_pending,
        "tool_records": tool_records,
        "recovery_results": recovery_results,
        "proposals": proposals
    })
}

/// 保存されたエラーと未完了のツール継続情報から往復の状態を返す
fn turn_state(turn: &Turn) -> &'static str {
    if turn.error.is_some() {
        "failed"
    } else if turn.tool_continuation_pending || turn.implementation_pending {
        "needs_continuation"
    } else {
        "completed"
    }
}

/// 要約メモを検索結果の信号名へ変換する
fn summary_signals(note: Option<SummaryNote>) -> Vec<&'static str> {
    match note {
        Some(SummaryNote::Important) => vec!["important"],
        Some(SummaryNote::Excluded) => vec!["excluded"],
        None => Vec::new(),
    }
}

/// 検索語の出現数を大文字小文字を区別せず数える
fn occurrence_count(term: &str, text: &str) -> usize {
    if term.is_empty() {
        return 0;
    }
    text.to_lowercase().match_indices(term).count()
}

/// 検索語の前後を優先して、文字数上限内の抜粋を作る
pub(super) fn history_excerpt(text: &str, terms: &[String], limit: usize) -> String {
    let characters = text.chars().collect::<Vec<_>>();
    if characters.len() <= limit {
        return text.to_owned();
    }
    let lower = text.to_lowercase();
    let match_index = terms
        .iter()
        .find_map(|term| lower.find(term))
        .map(|byte_index| lower[..byte_index].chars().count());
    let start = match_index
        .map(|position| position.saturating_sub(limit / 3))
        .unwrap_or(0);
    let excerpt = characters
        .iter()
        .skip(start)
        .take(limit)
        .copied()
        .collect::<String>();
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        excerpt,
        if start + limit < characters.len() {
            "…"
        } else {
            ""
        }
    )
}

/// 原文を保持したまま、指定した一往復の要約メモだけを更新する
#[tauri::command]
pub fn agent_set_summary_note(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    session_id: u16,
    turn_index: usize,
    note: Option<SummaryNote>,
) -> Result<(), String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("応答が終わってから要約メモを変更してください".into());
    }
    let _running = Running(state.inner());
    let (_, original) = project(&app, &project_path)?;
    let path = session_path(&original, session_id)?;
    let mut history = load_history(&path)?;
    history
        .get_mut(turn_index)
        .ok_or("対象の往復がありません")?
        .summary_note = note;
    save_history_turn(&path, &history, turn_index, false)
}

/// 対話履歴に記録する使用量と、その依頼に適用された上限
#[derive(Serialize, Deserialize)]
pub(super) struct RunUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) metrics: Option<super::agent_metrics::RunMetrics>,
    /// アプリの通知をモデルの作業メッセージから分離し、次の生成へ混入させない
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) output_limit_notes: Vec<String>,
    pub(super) tool_rounds: u32,
    pub(super) elapsed_seconds: u64,
    pub(super) input_tokens: u32,
    pub(super) limits: RunLimits,
}

#[derive(Serialize)]
pub struct SessionTitle {
    id: u16,
    title: Option<String>,
}

/// 分割済みの履歴は先頭の一往復だけを読み、依頼文を対話タイトルとして返す
#[tauri::command]
pub fn agent_session_titles(
    app: tauri::AppHandle,
    project_path: String,
) -> Result<Vec<SessionTitle>, String> {
    let (_, original) = active_project_location(&app, &project_path, true)?;
    Ok(session_ids(&original)?
        .into_iter()
        .map(|id| {
            let title = session_path(&original, id)
                .ok()
                .and_then(|path| {
                    if path.with_extension("turns").is_dir() {
                        let file =
                            fs::File::open(path.with_extension("turns").join("0.json")).ok()?;
                        read_history_record::<Turn>(file).ok()
                    } else {
                        load_history(&path).ok()?.into_iter().next()
                    }
                })
                .map(|turn| turn.prompt);
            SessionTitle { id, title }
        })
        .collect())
}

/// 対話ごとの往復ファイルを順に読み、分割前の対話も従来の形式で開く
pub(super) fn load_history(path: &Path) -> Result<Vec<Turn>, String> {
    let directory = path.with_extension("turns");
    match fs::read_dir(&directory) {
        Ok(entries) => {
            let mut indices = Vec::new();
            for entry in entries {
                let entry = entry.map_err(|error| error.to_string())?;
                if let Some(index) = entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.strip_suffix(".json"))
                    .and_then(|stem| stem.parse::<usize>().ok())
                {
                    indices.push(index);
                }
            }
            indices.sort_unstable();
            indices
                .into_iter()
                .enumerate()
                .map(|(expected, index)| {
                    if index != expected {
                        return Err(format!(
                            "対話の往復ファイルが連続していません（第{}往復）",
                            expected + 1
                        ));
                    }
                    let record = directory.join(format!("{index}.json"));
                    read_history_record(fs::File::open(record).map_err(|error| error.to_string())?)
                        .map_err(|error| format!("第{}往復: {error}", index + 1))
                })
                .collect()
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => match fs::File::open(path) {
            Ok(file) => read_history_record(file),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error.to_string()),
        },
        Err(error) => Err(error.to_string()),
    }
}

/// 読み込み上限をJSONファイルごとに適用する
fn read_history_record<T: serde::de::DeserializeOwned>(file: fs::File) -> Result<T, String> {
    let mut data = Vec::new();
    file.take(MAX_HISTORY_RECORD + 1)
        .read_to_end(&mut data)
        .map_err(|error| error.to_string())?;
    if data.len() as u64 > MAX_HISTORY_RECORD {
        return Err("履歴ファイル一件が64 MiBを超えています".into());
    }
    serde_json::from_slice(&data).map_err(|error| error.to_string())
}

const MAX_SESSIONS: u16 = 256;

/// 最初の対話を1番として扱い、追加の対話を番号ごとのファイルに分ける
pub(super) fn session_path(original: &Path, session_id: u16) -> Result<PathBuf, String> {
    if session_id == 1 {
        if original
            .with_extension("session-one-deleted")
            .try_exists()
            .map_err(|error| error.to_string())?
        {
            return Err("対話が見つかりません".into());
        }
        return Ok(original.to_path_buf());
    }
    if !(2..=MAX_SESSIONS).contains(&session_id) {
        return Err("対話番号を確認してください".into());
    }
    let path = original
        .with_extension("sessions")
        .join(format!("{session_id}.json"));
    if !path.is_file() {
        return Err("対話が見つかりません".into());
    }
    Ok(path)
}

/// 本文を毎回読み込まず、保存済みの対話番号を一覧する
pub(super) fn session_ids(original: &Path) -> Result<Vec<u16>, String> {
    let mut ids = Vec::new();
    if !original
        .with_extension("session-one-deleted")
        .try_exists()
        .map_err(|error| error.to_string())?
    {
        ids.push(1);
    }
    match fs::read_dir(original.with_extension("sessions")) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|error| error.to_string())?;
                if !entry
                    .file_type()
                    .map_err(|error| error.to_string())?
                    .is_file()
                {
                    continue;
                }
                let name = entry.file_name();
                if let Some(id) = name
                    .to_str()
                    .and_then(|name| name.strip_suffix(".json"))
                    .and_then(|stem| stem.parse::<u16>().ok().filter(|id| id.to_string() == stem))
                    .filter(|id| (2..=MAX_SESSIONS).contains(id))
                {
                    ids.push(id);
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    ids.sort_unstable();
    Ok(ids)
}

/// 選んだプロジェクトの対話番号を画面へ渡す
#[tauri::command]
pub fn agent_sessions(app: tauri::AppHandle, project_path: String) -> Result<Vec<u16>, String> {
    let (_, original) = project(&app, &project_path)?;
    session_ids(&original)
}

/// 空の対話を一つ作り、その保存先をほかの対話と分ける
#[tauri::command]
pub fn agent_new_session(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
) -> Result<u16, String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let _running = Running(state.inner());
    let (_, original) = project(&app, &project_path)?;
    let ids = session_ids(&original)?;
    let id = (2..=MAX_SESSIONS)
        .find(|id| !ids.contains(id))
        .ok_or("対話の作成上限に達しました")?;
    let directory = original.with_extension("sessions");
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    agent_changes::write_atomic(
        &directory.join(format!("{id}.json")),
        b"[]",
        false,
        None,
        || Ok(()),
    )?;
    Ok(id)
}

/// 選んだ対話の履歴と変更候補を画面へ渡す
#[tauri::command]
pub fn agent_history(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    session_id: u16,
) -> Result<Vec<Turn>, String> {
    let (root, original) = project(&app, &project_path)?;
    let path = session_path(&original, session_id)?;
    let idle = state
        .busy
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok();
    let _running = idle.then(|| Running(state.inner()));
    let mut history = load_history(&path)?;
    // 実行中の候補は送信終了時に記録するため、停止中だけ保存記録を照合する
    if idle {
        super::agent_receipts::reconcile(&root, &path, &mut history)?;
    }
    super::agent_artifacts::refresh_view(&root, &mut history);
    Ok(history)
}

/// 選択中の対話から未適用の候補を一件削除し、その往復を保存する
#[tauri::command]
pub fn agent_delete_proposal(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    session_id: u16,
    proposal_id: String,
) -> Result<Vec<Turn>, String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let _running = Running(state.inner());
    let (root, original) = project(&app, &project_path)?;
    let path = session_path(&original, session_id)?;
    let mut turns = load_history(&path)?;
    super::agent_receipts::reconcile(&root, &path, &mut turns)?;
    let (turn_index, proposal_index) = turns
        .iter()
        .enumerate()
        .find_map(|(index, turn)| {
            turn.proposals
                .iter()
                .position(|proposal| proposal.id == proposal_id && !proposal.applied)
                .map(|position| (index, position))
        })
        .ok_or("削除できる未適用の候補が見つかりません")?;
    turns[turn_index].proposals.remove(proposal_index);
    save_history_turn(&path, &turns, turn_index, false)?;
    super::agent_artifacts::refresh_view(&root, &mut turns);
    Ok(turns)
}

/// タブを開く前、差分の計算時、反映後の三回とも履歴の候補を照合する
/// 同じ対話で適用した各ファイルの版を集め、行指定の候補を照合する
fn applied_revisions(turns: &[Turn]) -> HashMap<String, HashSet<String>> {
    let mut saved_revisions = HashMap::<String, HashSet<String>>::new();
    for proposal in turns
        .iter()
        .flat_map(|turn| &turn.proposals)
        .filter(|proposal| proposal.applied)
    {
        for (path, revision) in proposal.file_results() {
            saved_revisions
                .entry(path.to_owned())
                .or_default()
                .insert(revision.to_owned());
        }
    }
    saved_revisions
}

/// タブから反映後の本文が返ってきた時点で適用を記録し、対象ファイルへの書き込みは通常保存に任せる
#[tauri::command]
pub fn agent_editor_change(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    session_id: u16,
    proposal_id: String,
    snapshot: Option<super::agent_tools::EditorSnapshot>,
    applied_text: Option<String>,
) -> Result<Value, String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let _running = Running(state.inner());
    let (root, original) = project(&app, &project_path)?;
    let path = session_path(&original, session_id)?;
    let mut turns = load_history(&path)?;
    let revisions = applied_revisions(&turns);
    let (index, proposal) = turns.iter_mut().enumerate().find_map(|(index, turn)| {
        turn.proposals.iter_mut().find(|p| p.id == proposal_id).map(|p| (index, p))
    }).ok_or("確認待ちの候補が見つかりません")?;
    let target = agent_changes::editor_target(&root, proposal)?;
    let Some(doc) = snapshot else { return Ok(json!({"path":target})); };
    if super::agent_tools::resolve_snapshot_path(&root, &doc.path).as_ref() != Some(&target) {
        return Err("対象のタブを確認してください".into());
    }
    let expected = doc.expected.as_ref().ok_or("文書を開き直してください")?;
    let known = revisions.get(&proposal.path)
        .is_some_and(|versions| versions.contains(&agent_changes::digest(&doc.content)));
    let after = agent_changes::editor_change(&root, proposal, expected, &doc.content, known)?;
    let Some(applied) = applied_text else { return Ok(json!({"content":after})); };
    if after != applied {
        return Err("編集内容が変わりました".into());
    }
    proposal.mark_editor_applied(&after);
    save_history_turn(&path, &turns, index, false)?;
    Ok(json!({"turns":turns}))
}

/// 承認済み候補を対話から取り出して適用し、候補を適用済みとして保存する
#[tauri::command]
pub fn agent_apply(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    session_id: u16,
    proposal_id: String,
    dirty_paths: Vec<String>,
) -> Result<Value, String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let _running = Running(state.inner());
    let (root, original) = project(&app, &project_path)?;
    let path = session_path(&original, session_id)?;
    let mut turns = load_history(&path)?;
    super::agent_receipts::reconcile(&root, &path, &mut turns)?;
    let (turn_index, proposal_index) = turns
        .iter()
        .enumerate()
        .find_map(|(index, turn)| {
            turn.proposals
                .iter()
                .position(|candidate| candidate.id == proposal_id && !candidate.applied)
                .map(|position| (index, position))
        })
        .ok_or("確認待ちの候補が見つかりません")?;
    let saved_revisions = applied_revisions(&turns);
    if agent_changes::rebase_known_changes(
        &root,
        &mut turns[turn_index].proposals[proposal_index],
        &dirty_paths,
        &saved_revisions,
    )? {
        // 保存後に対話の更新が失敗しても、再試行で書き込み済みの版を判定できるよう先に記録する
        save_history_turn(&path, &turns, turn_index, false)?;
    }
    let proposal = &turns[turn_index].proposals[proposal_index];
    let directory = proposal.directory;
    let (saved_paths, error) = super::agent_receipts::apply_recorded(
        &root,
        &path,
        turn_index,
        proposal_index + 1,
        &turns[turn_index].prompt,
        true,
        proposal,
        &dirty_paths,
    );
    if let Some(error) = error {
        if saved_paths.is_empty() {
            return Err(error);
        }
        return Ok(
            json!({"turns":turns,"saved_paths":saved_paths,"error":error,"directory":directory}),
        );
    }
    turns[turn_index].proposals[proposal_index].applied = true;
    if let Err(error) = save_history_turn(&path, &turns, turn_index, false) {
        // ディスクに達した変更を画面へ返し、同じ内容の再適用は版で判別する
        return Ok(
            json!({"turns":load_history(&path)?,"saved_paths":saved_paths,"directory":directory,
            "error":format!("ファイルは保存されましたが、候補の状態を記録できませんでした。{error}")}),
        );
    }
    super::agent_receipts::finish(&path, &proposal_id);
    super::agent_artifacts::refresh_view(&root, &mut turns);
    Ok(json!({"turns":turns,"saved_paths":saved_paths,"directory":directory}))
}

/// 新しい往復を追加するか、メモや変更候補の状態を含む既存の往復一件だけを置き換える
pub(super) fn save_history_turn(
    path: &Path,
    turns: &[Turn],
    index: usize,
    append: bool,
) -> Result<(), String> {
    let directory = path.with_extension("turns");
    let parent = path.parent().ok_or("対話の保存先がありません")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    if directory.is_dir() {
        return write_turn(&directory, index, &turns[index], !append);
    }

    // 初回の保存時はすべての往復が揃った状態で公開し、旧JSONを原本として保持する
    let staging = tempfile::Builder::new()
        .prefix(".mokuji-turns-")
        .tempdir_in(parent)
        .map_err(|error| error.to_string())?;
    for (index, turn) in turns.iter().enumerate() {
        write_turn(staging.path(), index, turn, false)?;
    }
    fs::rename(staging.path(), &directory).map_err(|error| error.to_string())?;
    sync_history_directory(parent)
}

/// 往復一件を一時ファイルへ書いてから公開する
fn write_turn(directory: &Path, index: usize, turn: &Turn, overwrite: bool) -> Result<(), String> {
    let data = serde_json::to_vec(turn).map_err(|error| error.to_string())?;
    if data.len() as u64 > MAX_HISTORY_RECORD {
        return Err("履歴の一往復が64 MiBを超えています".into());
    }
    agent_changes::write_atomic(
        &directory.join(format!("{index}.json")),
        &data,
        overwrite,
        None,
        || Ok(()),
    )?;
    sync_history_directory(directory)
}

/// 保存記録を整理する前に、履歴ファイルの名前の更新を同期する
fn sync_history_directory(directory: &Path) -> Result<(), String> {
    #[cfg(unix)]
    fs::File::open(directory)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())?;
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 旧JSONから分割したあと、旧上限を超える対話も追加できることを確認する
    #[test]
    fn migrates_and_updates_one_turn_without_replacing_other_records() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("7.json");
        let legacy = json!([{"prompt":"最初の依頼","answer":"最初の回答","tools":[]}]);
        fs::write(&path, legacy.to_string()).unwrap();
        let mut turns = load_history(&path).unwrap();

        turns.push(
            serde_json::from_value(json!({
                "prompt":"次の依頼","answer":"a".repeat(5 * 1024 * 1024),"tools":[]
            }))
            .unwrap(),
        );
        save_history_turn(&path, &turns, 1, true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), legacy.to_string());
        let records = path.with_extension("turns");
        let second = fs::read(records.join("1.json")).unwrap();
        assert!(save_history_turn(&path, &turns, 1, true).is_err());

        turns[0].summary_note = Some(SummaryNote::Important);
        save_history_turn(&path, &turns, 0, false).unwrap();
        assert_eq!(fs::read(records.join("1.json")).unwrap(), second);
        let loaded = load_history(&path).unwrap();
        assert_eq!(loaded.len(), 2);
        assert!(loaded[0].summary_note == Some(SummaryNote::Important));
        assert_eq!(loaded[1].answer.len(), 5 * 1024 * 1024);
    }
}
