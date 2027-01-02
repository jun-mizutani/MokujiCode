// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-22
// モデル入力へ混ぜず、利用者の一往復に対応する性能記録を集める

use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct RunMetrics {
    pub version: u32,
    #[serde(default)]
    pub approval_wait_ms: u64,
    pub intent_ms: u64,
    pub intent_outcome: String,
    pub elapsed_ms: u64,
    pub first_save_ms: Option<u64>,
    pub generations: Vec<Generation>,
    pub tools: Vec<Tool>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Generation {
    #[serde(default)]
    pub cache_trace: Option<Value>,
    pub input_tokens: u32,
    pub retry: bool,
    #[serde(default)]
    pub research_phase: Option<super::agent_research::Phase>,
    #[serde(default)]
    pub research_rounds: u32,
    #[serde(default)]
    pub since_save_ms: u64,
    pub start_ms: u64,
    pub headers_ms: Option<u64>,
    pub elapsed_ms: Option<u64>,
    pub stream: crate::agent_stream::StreamMetrics,
    pub received: bool,
}

#[derive(Serialize, Deserialize, Default)]
pub(super) struct Tool {
    pub name: String,
    #[serde(default)]
    pub approval_wait_ms: u64,
    #[serde(default)]
    pub execution_ms: u64,
    #[serde(default)]
    pub processing_ms: u64,
    #[serde(default)]
    pub verification: Option<Value>,
    pub elapsed_ms: u64,
    pub success: bool,
    pub reused: bool,
    pub deferred: bool,
}

pub(super) fn ms(start: Instant) -> u64 {
    start.elapsed().as_millis().min(u64::MAX as u128) as u64
}

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{sync::Mutex, time::Duration};

/// 一依頼の承認待ちと子プロセス実行を分ける。中断時にも待機中の経過を取得できる
#[derive(Default)]
pub(super) struct Clock {
    approval: Mutex<(Duration, Option<Instant>)>,
    execution: Mutex<Duration>,
}
tokio::task_local! { pub(super) static CLOCK: std::sync::Arc<Clock>; }

impl Clock {
    pub fn waiting(&self, begin: bool) {
        let mut state = self.approval.lock().unwrap();
        if begin {
            state.1 = Some(Instant::now());
        } else if let Some(t) = state.1.take() {
            state.0 += t.elapsed();
        }
    }
    pub fn wait(&self) -> Duration {
        let state = self.approval.lock().unwrap();
        state.0 + state.1.map_or(Duration::ZERO, |t| t.elapsed())
    }
    pub fn active(&self, start: Instant) -> Duration {
        start.elapsed().saturating_sub(self.wait())
    }
    pub fn execution(&self) -> Duration {
        *self.execution.lock().unwrap()
    }
    /// 待機で延長された分を再計算し、実行時間を使い切った時点でタイムアウトを通知する
    pub async fn deadline(&self, start: Instant, limit: Duration) {
        loop {
            let left = limit.saturating_sub(self.active(start));
            if left.is_zero() {
                return;
            }
            tokio::time::sleep(left.max(Duration::from_millis(10))).await;
        }
    }
}

/// プロセス起動から終了までを計測し、承認や結果の整形と分ける
pub(super) async fn timed<T>(future: impl std::future::Future<Output = T>) -> T {
    let start = Instant::now();
    let result = future.await;
    let _ = CLOCK.try_with(|c| *c.execution.lock().unwrap() += start.elapsed());
    result
}

fn digest(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

/// 本文・画像そのものを複製せず、連続する通常生成間で一致するメッセージ数を記録する
pub(super) fn trace(
    body: &Value,
    boundary: usize,
    summary: Option<&str>,
    previous: Option<&Value>,
) -> Value {
    let messages = body["messages"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let hashes: Vec<_> = messages.iter().map(digest).collect();
    let tools = digest(&body["tools"]);
    let common = previous.and_then(|p| p["hashes"].as_array()).map(|prev| {
        hashes
            .iter()
            .zip(prev)
            .take_while(|(a, b)| b.as_str() == Some(a.as_str()))
            .count()
    });
    let first_difference = previous.and_then(|p| {
        let index = common?;
        if index == p["hashes"].as_array()?.len() && index == messages.len() {return None}
        Some(json!({"position":index+1,"before":p["roles"][index],"after":messages.get(index).map(|m|&m["role"])}))
    });
    json!({"first_difference":first_difference,"roles": messages.iter().map(|m| &m["role"]).collect::<Vec<_>>(),
        "count":messages.len(),"hashes":hashes,"tools_hash":tools,"common_messages":common,
        "tools_changed":previous.map(|p|p["tools_hash"]!=tools),
        "image":messages.iter().any(|m|m["content"].as_array().is_some_and(|a|a.iter().any(|v|v["type"]=="image_url"))),
        "through":boundary,"summary_hash":summary.map(|v|digest(&json!(v)))})
}

/// 実測値と一致しなかった箇所を併記する。ログを取得できない場合も原因を断定しない
pub(super) fn diagnose(trace: &mut Value, timings: Option<&Value>, server: Option<Value>) {
    let cached = timings.and_then(|t| t["cache_n"].as_u64());
    trace["reuse"] = json!(match cached {
        None => "unreported",
        Some(0) => "zero",
        Some(_) => "reused",
    });
    let slot = server
        .as_ref()
        .and_then(|s| s["events"].as_array())
        .and_then(|events| events.iter().find_map(|e| e["id"].as_u64()));
    trace["slot"] = json!(slot);
    if cached == Some(0) {
        trace["server_log"] = json!(server);
    }
}

// 手動適用の順序に依存せず、検証当時の適用済み候補と保存操作の集合を照合する
pub(super) fn snapshot(ids: &[String]) -> String {
    let mut keys = ids.to_vec();
    keys.sort();
    digest(&json!(keys))
}

pub(super) fn status(check: Option<&Value>, snapshot: &str) -> &'static str {
    let Some(c) = check else { return "unverified" };
    if c["snapshot"] != snapshot { return "unverified: earlier or unknown save set"; }
    if c["status"] != "completed" || c["exit"] != 0 { return "check failed or incomplete"; }
    match c["plan"]["scope"].as_str() {
        Some("implementation") => "implementation check ran (model-declared scope); assess output",
        Some("design") => "design only; implementation unverified",
        _ => "unknown check scope; implementation unverified",
    }
}

// 新しい対象は最初の適用済み候補に結び、同一問題として明示された訂正だけを集計する
pub(super) fn issues(history: &[super::agent_history::Turn]) -> Vec<(String,String,usize)> {
    let mut rows: Vec<(String,String,usize)> = vec![];
    for turn in history.iter().rev().take(5) {
        let Some(p) = turn.proposals.iter().find(|p|p.applied && !p.directory) else {continue};
        let id = turn.intent.as_ref().and_then(|i|i.issue_id.clone()).unwrap_or_else(||format!("I:{}",p.id));
        let correction = usize::from(turn.intent.as_ref().is_some_and(|i|i.correction || i.syntax_repair));
        if let Some(row) = rows.iter_mut().find(|row|row.0==id) {
            row.2 += correction;
        } else {
            let label = p.work_note.as_ref().map(|n|n.decision.as_str()).unwrap_or(&turn.prompt);
            rows.push((id,label.chars().take(120).collect(),correction));
        }
    }
    rows
}

pub(super) fn checklist(p:&crate::agent_changes::Proposal) -> Vec<(String,String)> {
    let Some(note) = &p.work_note else {return vec![]};
    let items = if note.checks.is_empty() && !note.verification.is_empty() {
        std::slice::from_ref(&note.verification)
    } else { note.checks.as_slice() };
    items.iter().enumerate().map(|(i,text)|(format!("{}:V{}",p.id,i+1),text.clone())).collect()
}

// 検証対象のIDと標準出力を突き合わせ、実行終了だけで項目を完了にしない
pub(super) fn proof(record:&Value, result:&Value) -> Option<String> {
    let key = record["plan"]["check_id"].as_str()?;
    if record["plan"]["scope"]!="implementation" || record["exit"]!=0 || record["status"]!="completed"
        || result["output_truncated"]==true {return None}
    let output:Value = serde_json::from_str(result["stdout"].as_str()?).ok()?;
    if output["check_id"]!=key || output["passed"]!=true {return None}
    let evidence = output["evidence"].as_str()?.trim();
    (!evidence.is_empty()).then(||evidence.chars().take(160).collect())
}

// 最新の試行を採用し、保存集合が変われば以前の成功を再確認待ちに戻す
pub(super) fn checklist_view(proposals:&[&crate::agent_changes::Proposal], checks:&[&Value], snapshot:&str) -> Vec<Value> {
    let mut rows=vec![];
    for p in proposals.iter().rev() {
        for (id,item) in checklist(p) {
            let last=checks.iter().rev().find(|c|c["plan"]["check_id"]==id);
            let state = if !p.applied {"pending_save"}
                else if let Some(c)=last {
                    if c["snapshot"]!=snapshot {"recheck"}
                    else if c["evidence"].is_string() {"confirmed"} else {"unverified"}
                } else {"unverified"};
            let mut row=json!({"id":id,"item":item,"state":state});
            if state=="confirmed" {row["evidence"]=last.unwrap()["evidence"].clone();}
            rows.push(row);
            if rows.len()==12 {return rows}
        }
    }
    rows
}

/// 実行引数から任意の検証計画を分離する。説明欄をコマンドへ渡さない
pub(super) fn separate(args: &str) -> Option<(String, Value)> {
    let mut obj: Value = serde_json::from_str(args).ok()?;
    let plan = obj.as_object_mut()?.remove("verification")?;
    let mut fields = json!({});
    for key in ["check_id", "scope", "target", "hypothesis", "method", "expected", "remaining"] {
        if let Some(v) = plan[key].as_str() {
            fields[key] = json!(v.chars().take(160).collect::<String>());
        }
    }
    Some((obj.to_string(), fields))
}

/// 正常終了と目的達成を分け、同一の保存状態で確認を重ねる場合は新しい確認条件を促す
pub(super) fn verification(
    result: &mut Value,
    plan: Option<&Value>,
    revision: &str,
    count: usize,
    previous: Option<&Value>,
    english: bool,
) -> Value {
    let observed = ["stdout", "stderr"].map(|k| {
        result[k]
            .as_str()
            .unwrap_or("")
            .trim()
            .chars()
            .take(120)
            .collect::<String>()
    });
    let mut record = json!({"save":revision,"check":count,"plan":plan,"exit":result["exit_code"],
        "status":result["status"],"output":observed,"output_hash":digest(&json!([result["stdout"],result["stderr"]]))});
    // 保存基準と出力の両方が一致する成功だけを連続回数に含める
    let streak = if record["exit"] == 0 && record["status"] == "completed" {
        1 + previous
            .filter(|p| p["save"] == revision && p["output_hash"] == record["output_hash"])
            .and_then(|p| p["same_success_output"].as_u64())
            .unwrap_or(0)
    } else {
        0
    };
    record["same_success_output"] = json!(streak);
    result["same_success_output"] = json!(streak);
    result["check_number"] = json!(count);
    result["save_reference"] = json!(revision);
    if count >= 3 {
        result["review_checks"] = json!(if english {
            "Review checks since the last recorded save. Report evidence and remaining uncertainty. Run another check only for a new condition, stating its target and expected result. Exit 0 alone does not prove the goal."
        } else {
            "同じ保存記録で検証を重ねています。確認済みの根拠と未確認事項を整理し、新しい条件の検証が必要な場合だけ対象と期待結果を示して実行してください。終了コード0は実行の成功を示します。"
        });
    }
    record
}

/// 保存済みの後続候補が明示的に参照した項目だけを対応済みにする
pub(super) fn tasks(proposals: &[&crate::agent_changes::Proposal]) -> String {
    let mut result = Vec::new();
    let mut links = std::collections::HashMap::new();
    for p in proposals.iter().rev() {
        if let Some(note) = &p.work_note {
            for (i, item) in note.remaining.iter().enumerate() {
                let key = format!("{}:R{}", p.id, i + 1);
                let state = links
                    .get(&key.to_ascii_lowercase())
                    .map(|id| format!("addressed by {id}"))
                    .unwrap_or_else(|| "open".into());
                result.push(format!("{key} [{state}] {item}"));
                if result.len() >= 12 {
                    return result.join("\n");
                }
            }
            if p.applied {
                for link in &note.resolves {
                    links.insert(link.to_ascii_lowercase(), &p.id);
                }
            }
        }
    }
    result.join("\n")
}

#[cfg(test)]
mod verification_tests {
    use super::*;

    #[test]
    fn checks_separate_metadata_and_prompt_only_after_three() {
        let (args, plan) =
            separate(r#"{"code":"print(2)","verification":{"expected":"2","code":"other"}}"#)
                .unwrap();
        assert_eq!(args, r#"{"code":"print(2)"}"#);
        assert_eq!(plan, json!({"expected":"2"}));
        let mut previous = None;
        for i in 1..=4 {
            let mut result = json!({"status":"completed","exit_code":0,"stdout":"2"});
            let record = verification(&mut result, Some(&plan), "S", i, previous.as_ref(), false);
            assert_eq!(record["output"][0], "2");
            assert_eq!(record["same_success_output"], i);
            previous = Some(record);
            assert_eq!(result.get("review_checks").is_some(), i >= 3);
        }
    }

    #[test]
    fn prefix_is_independent_of_tool_changes() {
        let mut body = json!({"messages":[{"role":"system","content":"private"},{"role":"user","content":"abc"}],"tools":[]});
        let first = trace(&body, 0, None, None);
        body["messages"][1]["content"] = json!([{"type":"image_url"}]);
        body["tools"] = json!([1]);
        let second = trace(&body, 1, Some("private"), Some(&first));
        assert_eq!(second["common_messages"], 1);
        assert_eq!(second["tools_changed"], true);
        assert_eq!(second["image"], true);
        assert!(!second.to_string().contains("private"));
    }

    #[test]
    fn approval_is_excluded_from_elapsed() {
        let clock = Clock::default();
        let start = Instant::now() - Duration::from_secs(10);
        clock.approval.lock().unwrap().1 = Some(start + Duration::from_secs(1));
        assert!(clock.active(start) < Duration::from_secs(2));
        clock.waiting(false);
        assert!(clock.wait() >= Duration::from_secs(9));
    }

    #[test]
    fn only_later_applied_change_addresses_item() {
        let dir = tempfile::tempdir().unwrap();
        let create = |path: &str, note: Value| {
            crate::agent_changes::propose(
                &dir.path().canonicalize().unwrap(),
                "propose_file",
                &json!({"path":path,"content":"a","work_note":note}).to_string(),
            )
            .unwrap()
        };
        let first = create(
            "one.txt",
            json!({"decision":"base","remaining":["color","size"]}),
        );
        let mut next = create(
            "two.txt",
            json!({"decision":"color","resolves":[format!("{}:R1",first.id)]}),
        );
        assert!(!tasks(&[&first, &next]).contains("addressed"));
        next.applied = true;
        let txt = tasks(&[&first, &next]);
        assert!(txt.contains(&format!("addressed by {}", next.id)));
        assert!(txt.contains("R2 [open]"));
        assert!(!tasks(&[&next, &first]).contains("addressed"));
    }
}

#[test]
fn saved_checks_and_repeated_corrections() {
    let snapshot_a = snapshot(&["a".into()]);
    let snapshot_ab = snapshot(&["b".into(),"a".into()]);
    let mut check = json!({"snapshot":snapshot_a,"status":"completed","exit":0,"plan":{"scope":"design"}});
    assert!(status(Some(&check),&snapshot_a).contains("design only"));
    check["plan"]["scope"]=json!("implementation");
    assert!(status(Some(&check),&snapshot_a).contains("check ran"));
    assert!(status(Some(&check),&snapshot_ab).starts_with("unverified"));
    let turn = || serde_json::from_value(json!({"prompt":"x","answer":"y","tools":[],
        "intent":{"correction":true},"proposals":[{"id":"p","path":"file.js","old_text":"a",
        "new_text":"b","applied":true,"result_revision":"r"}]})).unwrap();
    assert_eq!(issues(&[turn()])[0].2,1);
    let mut second = turn();
    second.proposals[0].id="other".into();
    assert_eq!(issues(&[turn(),second]).len(),2);
    let mut second = turn();
    second.proposals[0].id="other".into();
    second.intent.as_mut().unwrap().issue_id=Some("I:p".into());
    assert_eq!(issues(&[turn(),second])[0].2,2);
    check["plan"]["check_id"]=json!("p:V1");
    let output=json!({"stdout":r#"{"check_id":"p:V1","passed":true,"evidence":"x=1"}"#});
    assert_eq!(proof(&check,&output).as_deref(),Some("x=1"));
    let mut saved = turn();
    let p = &mut saved.proposals[0];
    p.work_note = crate::agent_work_note::WorkNote::parse(&json!({"decision":"change","checks":["position","appearance"]}));
    check["snapshot"]=json!("s");
    check["evidence"]=json!(proof(&check,&output));
    let rows = checklist_view(&[p], &[&check], "s");
    assert_eq!(rows[0]["state"], "confirmed");
    assert_eq!(rows[1]["state"], "unverified");
    assert_eq!(checklist_view(&[p], &[&check], "new")[0]["state"], "recheck");
    let mut failed=check.clone();
    failed["evidence"]=Value::Null;
    assert_eq!(checklist_view(&[p], &[&check,&failed], "s")[0]["state"], "unverified");
    assert!(proof(&check,&json!({"stdout":"ok"})).is_none());
    check["plan"]["scope"]=json!("design");
    assert!(proof(&check,&output).is_none());
}
