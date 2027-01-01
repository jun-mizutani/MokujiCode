// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-27
// 専用の測定入力で、実際の圧縮処理を繰り返し呼び出す
use super::{agent_context as ctx, agent_history::Turn, AgentState};
use crate::agent_prompts::{PromptKind, PromptLanguage};
use crate::agent_stream::Progress;
use serde_json::{json, Value};
use std::{path::Path, time::Instant};
use tauri::ipc::Channel;

pub async fn run() -> Result<(), String> {
    let root = std::env::var("MOKUJI_REPEAT_BENCH").map_err(|e| e.to_string())?;
    let root = Path::new(&root);
    if !root.join(".mokuji-benchmark").is_file() {
        return Err("benchmark marker required".into());
    }
    let fixture: Vec<Value> = serde_json::from_slice(
        &std::fs::read(root.join("fixture.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let endpoint = std::env::var("MOKUJI_BENCH_ENDPOINT").map_err(|e| e.to_string())?;
    let url = reqwest::Url::parse(&format!("{endpoint}/v1/chat/completions"))
        .map_err(|e| e.to_string())?;
    let count = reqwest::Url::parse(&format!("{endpoint}/v1/chat/completions/input_tokens"))
        .map_err(|e| e.to_string())?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(1200))
        .build()
        .map_err(|e| e.to_string())?;
    let language = PromptLanguage::En;
    let model = "local-coder";
    let system = ctx::system_message(
        &crate::agent_prompts::PromptSettings::default().request_prompt(language, None),
    );
    let tools = super::agent_tools::tool_definitions(language);
    let state = AgentState::default();
    let channel = Channel::<Progress>::new(|_| Ok(()));
    let mut history: Vec<Turn> = Vec::new();
    let mut previous = None;
    let mut results = Vec::new();
    let condition = std::env::var("MOKUJI_BENCH_CONDITION").unwrap_or_else(|_| "after".into());
    for cycle in 1..=5 {
        // 直近の一往復を原文として残すため、各回に対象と末尾を一件ずつ追加する
        for n in [2 * cycle - 2, 2 * cycle - 1] {
            let f = &fixture[n];
            let id = format!("read-{n}");
            let turn: Turn = serde_json::from_value(json!({
                "prompt":f["prompt"],"answer":f["answer"],"tools":[f["tool"]],
                "tool_exchange":[{"role":"assistant","content":"Reviewing the record","tool_calls":[
                    {"id":id,"type":"function","function":{"name":f["tool"],"arguments":f["arguments"].as_str().unwrap()}}]},
                    {"role":"tool","tool_call_id":id,"content":f["result"]}]
            })).map_err(|e| e.to_string())?;
            history.push(turn);
        }
        let end = history.len() - 1;
        let messages = ctx::context_messages(
            &system,
            &history,
            previous.as_ref(),
            &[json!({"role":"user","content":"Acknowledge."})],
        );
        let normal =
            json!({"model":model,"messages":messages,"tools":tools,"max_tokens":1,"stream":true});
        // 通常生成を一度実行し、直後の圧縮要求で先頭を再利用できる状態にする
        let warm = client
            .post(url.clone())
            .json(&normal)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?
            .bytes()
            .await
            .map_err(|e| e.to_string())?;
        if warm.is_empty() {
            return Err("empty warm response".into());
        }
        let scope = Path::new("/benchmark");
        state.record_request(scope, "normal", &normal, 0, &channel);
        let before = ctx::count_input_tokens(&client, count.clone(), &normal).await?;
        let start = Instant::now();
        let (text, timing, route) = if condition == "before" {
            // 旧実装の要約指示と短い作業記録による資料を再現する
            let start_at = previous
                .as_ref()
                .map_or(0, |s: &super::agent_history::ContextSummary| s.through);
            let mut material = format!(
                "previous_summary:
{}

completed_turns:",
                previous.as_ref().map_or("(empty)", |s| s.text.as_str())
            );
            for (i, t) in history.iter().enumerate().take(end).skip(start_at) {
                use std::fmt::Write;
                let _ = write!(
                    material,
                    "

### Turn {}
user:
{}
assistant:
{}",
                    i + 1,
                    ctx::source_request(t),
                    ctx::history_answer(t)
                );
            }
            let prompt = "Create a handoff from the completed conversation so the next task can continue accurately.Follow the order of completed_turns and organize user requests and corrections, decisions and their rationale, target paths, work performed, verified outcomes, unresolved issues, and next steps.For each turn, identify its purpose, work performed, result, and remaining issue. When grouping related turns, retain important corrections, changes in direction, and explicit requirements.Prioritize rationale and corrections from turns marked important in summary_note. Excluded turns are omitted from the input. Do not guess their contents.Do not add unsupported facts. Separate verified facts from inference. Thinking text is not included in the summary material.Write only the handoff in the primary language used in the conversation.";
            let body = json!({"model":model,"messages":[ctx::system_message(prompt),{"role":"user","content":material}],"max_tokens":8192,"stream":true});
            let response = client
                .post(url.clone())
                .json(&body)
                .send()
                .await
                .map_err(|e| e.to_string())?
                .error_for_status()
                .map_err(|e| e.to_string())?;
            let mut text = String::new();
            let reply =
                crate::agent_stream::receive(response, None, &mut text, &mut String::new()).await?;
            (
                text,
                reply["mokuji_timings"].clone(),
                "legacy-reconstructed",
            )
        } else {
            let mut used = 0;
            let settings = crate::agent_prompts::PromptSettings::default();
            let prompt = settings.text(PromptKind::Compaction, language);
            let (summary, _) = ctx::compact_context(
                &client,
                &url,
                &count,
                model,
                &system,
                &tools,
                prompt,
                &history,
                previous.as_ref(),
                &[],
                57088,
                8192,
                8192,
                before,
                None,
                Some(end),
                None,
                u32::MAX,
                &mut used,
                &channel,
                (&state, scope),
            )
            .await?
            .ok_or("summary rejected")?;
            // compact_context は計測値を要求記録に保存する
            let timing = state
                .requests
                .lock()
                .map_err(|e| e.to_string())?
                .back()
                .and_then(|r| r.info.timings.clone())
                .unwrap_or(Value::Null);
            let route = state
                .requests
                .lock()
                .map_err(|e| e.to_string())?
                .back()
                .map(|r| r.body["tools"].is_array())
                .unwrap_or(false);
            previous = Some(summary);
            let text = previous.as_ref().unwrap().text.clone();
            (
                text,
                timing,
                if route { "shared-prefix" } else { "dedicated" },
            )
        };
        let seconds = start.elapsed().as_secs_f64();
        if text.trim().is_empty() {
            return Err("empty summary".into());
        }
        if condition == "before" {
            previous = Some(super::agent_history::ContextSummary {
                through: end,
                text: text.clone(),
                before_tokens: before,
                after_tokens: 0,
                source_notes: vec![],
            });
        }
        results.push(json!({"cycle":cycle,"through":end,"wall_seconds":seconds,"timings":timing,"route":route,"summary":text}));
        std::fs::write(
            root.join("result.json"),
            serde_json::to_vec_pretty(&results).unwrap(),
        )
        .map_err(|e| e.to_string())?;
        eprintln!("code {condition} cycle {cycle} {seconds:.2}s");
    }
    Ok(())
}
