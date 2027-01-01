// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-27
// Chat CompletionsのSSEを読み取り、回答・Thinking・ツール要求を組み立てる

use serde::Serialize;
use serde_json::{json, Value};
use std::time::Instant;
use tauri::ipc::Channel;

/// 生成ごとの受信時刻とサーバーが報告した使用量を保持する
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct StreamMetrics {
    pub first_event_ms: Option<u64>,
    pub first_thinking_ms: Option<u64>,
    pub first_answer_ms: Option<u64>,
    pub first_tool_ms: Option<u64>,
    pub finish_reason: Option<String>,
    pub usage: Option<Value>,
    pub timings: Option<Value>,
    #[serde(default)]
    pub interrupted: bool,
}

fn elapsed_ms(start: Instant) -> u64 {
    start.elapsed().as_millis().min(u64::MAX as u128) as u64
}

// 大きな出力枠では各トークンにSSEのメタデータも付くため、本文とは別に通信量を制限する
const MAX_WIRE_BYTES: usize = 32 * 1024 * 1024;
pub(super) const MAX_TOOL_CALLS_PER_RESPONSE: usize = 4;

#[derive(Serialize)]
#[serde(tag = "kind", content = "text", rename_all = "snake_case")]
pub enum Progress {
    ApprovalClock { waiting: bool, elapsed_ms: u64 },
    Counting,
    Summarizing,
    Recovery {
        tokens: u32,
        limit: u32,
        done: usize,
        total: usize,
    },
    InputBudget {
        tokens: u32,
        limit: u32,
    },
    Round,
    RunLimits {
        tool_rounds: u32,
        elapsed_seconds: u64,
    },
    ToolRounds(u32),
    Research(String),
    Answer(String),
    ReplaceAnswer(String),
    ReplaceThinking(String),
    ConnectionRetry(String),
    Retry(usize),
    WorkMessage(String),
    OutputLimit(String),
    ProposalReport(String),
    ModelRequest(crate::agent::ModelRequestInfo),
    Thinking(String),
    Tool {
        name: String,
        arguments: String,
    },
    GitTarget {
        repository: String,
    },
    GitApproval {
        approval_id: String,
        repository: String,
        preview: String,
    },
    CommandApproval {
        approval_id: String,
        executable: String,
        argv: Vec<String>,
        cwd: String,
        timeout_seconds: u16,
    },
    DocumentSaved {
        path: String,
        info: serde_json::Value,
    },
    SaveApproval {
        approval_id: String,
        path: String,
        content: String,
    },
    PythonApproval {
        approval_id: String,
        code: String,
        cwd: String,
        timeout_seconds: u16,
    },
    GitWorktreeCheck {
        check_id: String,
    },
    AutoApplyCheck {
        proposal_id: String,
    },
    AutoApplyResult {
        saved_paths: Vec<std::path::PathBuf>,
        directory: bool,
        error: Option<String>,
    },
}

#[derive(Default, Serialize)]
struct ToolCall {
    id: String,
    function: Function,
    #[serde(rename = "type")]
    kind: &'static str,
}

#[derive(Default, Serialize)]
struct Function {
    name: String,
    arguments: String,
}

/// ツール引数として再送や実行ができるJSONオブジェクトか調べる
pub(crate) fn arguments_are_object(arguments: &str) -> bool {
    serde_json::from_str::<Value>(arguments).is_ok_and(|value| value.is_object())
}

/// チャンク境界でUTF-8文字やJSONが分かれても、完全なSSEイベントを組み立ててから処理する
pub async fn receive(
    response: reqwest::Response,
    progress: Option<&Channel<Progress>>,
    answer: &mut String,
    thinking: &mut String,
) -> Result<Value, String> {
    receive_measured(
        response,
        progress,
        answer,
        thinking,
        Instant::now(),
        &mut StreamMetrics::default(),
    )
    .await
}

/// 計数だけの通信を除き、生成開始から各種の最初の出力までを計る
pub async fn receive_measured(
    mut response: reqwest::Response,
    progress: Option<&Channel<Progress>>,
    answer: &mut String,
    thinking: &mut String,
    started: Instant,
    metrics: &mut StreamMetrics,
) -> Result<Value, String> {
    let mut wire_bytes = 0;
    let mut pending = Vec::new();
    let mut event = String::new();
    let mut calls: [Option<ToolCall>; MAX_TOOL_CALLS_PER_RESPONSE] = std::array::from_fn(|_| None);
    let mut tool_call_overflow = false;
    let mut finish = None;
    let mut done = false;
    let mut got_choice = false;
    let mut started_thinking = false;
    let mut timings = None;
    while !done {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(error) => {
                metrics.interrupted = true;
                return Err(format!("応答の受信が中断されました: {error}"));
            }
        };
        wire_bytes += chunk.len();
        if wire_bytes > MAX_WIRE_BYTES {
            return Err("サーバー応答が大きすぎます".into());
        }
        pending.extend_from_slice(&chunk);
        let mut consumed = 0;
        while let Some(offset) = pending[consumed..].iter().position(|&byte| byte == b'\n') {
            let end = consumed + offset;
            let line = std::str::from_utf8(&pending[consumed..end])
                .map_err(|e| e.to_string())?
                .trim_end_matches('\r');
            consumed = end + 1;
            if let Some(data) = line.strip_prefix("data:") {
                if !event.is_empty() {
                    event.push('\n');
                }
                event.push_str(data.strip_prefix(' ').unwrap_or(data));
                continue;
            }
            if !line.is_empty() || event.is_empty() {
                continue;
            }
            if event == "[DONE]" {
                done = true;
                break;
            }
            let payload: Value =
                serde_json::from_str(&event).map_err(|e| format!("SSE応答: {e}"))?;
            metrics
                .first_event_ms
                .get_or_insert_with(|| elapsed_ms(started));
            if payload["usage"].is_object() {
                metrics.usage = Some(payload["usage"].clone());
            }
            event.clear();
            if let Some(error) = payload["error"]["message"].as_str() {
                return Err(error.to_owned());
            }
            if payload["timings"].is_object() {
                timings = Some(payload["timings"].clone());
                metrics.timings = timings.clone();
            }
            let Some(choice) = payload["choices"].get(0) else {
                continue;
            };
            got_choice = true;
            if let Some(reason) = choice["finish_reason"].as_str() {
                finish = Some(reason.to_owned());
                metrics.finish_reason = finish.clone();
            }
            let delta = &choice["delta"];
            if let Some(text) = delta["reasoning_content"]
                .as_str()
                .or_else(|| delta["reasoning"].as_str())
            {
                if !text.is_empty() {
                    metrics
                        .first_thinking_ms
                        .get_or_insert_with(|| elapsed_ms(started));
                    // 区切りは次の推論本文が届いた場合にだけ、画面と履歴の両方に入れる
                    if !started_thinking && !thinking.is_empty() {
                        thinking.push_str("\n\n");
                        if let Some(progress) = progress {
                            let _ = progress.send(Progress::Thinking("\n\n".into()));
                        }
                    }
                    started_thinking = true;
                    thinking.push_str(text);
                    if let Some(progress) = progress {
                        let _ = progress.send(Progress::Thinking(text.into()));
                    }
                }
            }
            if let Some(text) = delta["content"].as_str() {
                if !text.is_empty() {
                    metrics
                        .first_answer_ms
                        .get_or_insert_with(|| elapsed_ms(started));
                }
                answer.push_str(text);
                if let Some(progress) = progress {
                    let _ = progress.send(Progress::Answer(text.into()));
                }
            }
            if let Some(parts) = delta["tool_calls"].as_array() {
                if !parts.is_empty() {
                    metrics
                        .first_tool_ms
                        .get_or_insert_with(|| elapsed_ms(started));
                }
                for part in parts {
                    let index = part["index"]
                        .as_u64()
                        .ok_or("ツール要求の番号を読み取れません")?;
                    if index >= MAX_TOOL_CALLS_PER_RESPONSE as u64 {
                        // 余分な要求は処理対象から外し、先頭4件を完成させるため受信を続ける
                        tool_call_overflow = true;
                        continue;
                    }
                    let index = index as usize;
                    let call = calls[index].get_or_insert_with(|| ToolCall {
                        kind: "function",
                        ..Default::default()
                    });
                    call.id.push_str(part["id"].as_str().unwrap_or_default());
                    call.function
                        .name
                        .push_str(part["function"]["name"].as_str().unwrap_or_default());
                    call.function
                        .arguments
                        .push_str(part["function"]["arguments"].as_str().unwrap_or_default());
                }
            }
        }
        pending.drain(..consumed);
    }
    if !got_choice || finish.is_none() || (!done && calls.iter().any(Option::is_some)) {
        metrics.interrupted = true;
        return Err("応答の途中で接続が終了しました".into());
    }
    let output_limited = finish.as_deref() == Some("length");
    if !matches!(finish.as_deref(), Some("stop" | "tool_calls" | "length")) {
        return Err("サーバーが応答を正常終了しませんでした".into());
    }
    if progress.is_none() && finish.as_deref() != Some("stop") {
        return Err(if output_limited {
            "生成上限に達しました。要約範囲を絞って再試行してください"
        } else {
            "要約が正常終了しませんでした"
        }
        .into());
    }
    let identifiable = |call: &ToolCall| !call.id.is_empty() && !call.function.name.is_empty();
    let mut calls: Vec<_> = calls.into_iter().flatten().collect();
    let mut seen = std::collections::HashSet::new();
    if calls
        .iter()
        .any(|call| !call.id.is_empty() && !seen.insert(call.id.clone()))
    {
        return Err("同じIDのツール要求が複数届きました。要求全体を停止しました".into());
    }
    if output_limited {
        // IDと関数名が揃わない要求は結果を対応付けられないため破棄する
        calls.retain(identifiable);
    }
    if tool_call_overflow && calls.is_empty() && !output_limited {
        return Err(
            "4件を超えるツール要求が届きましたが、実行できる要求を受信できませんでした".into(),
        );
    }
    if !calls.is_empty()
        && (!matches!(finish.as_deref(), Some("tool_calls" | "stop" | "length"))
            || (!output_limited
                && calls.iter().any(|call| {
                    !identifiable(call) || !arguments_are_object(&call.function.arguments)
                })))
    {
        return Err("ツール要求が途中で終了しました".into());
    }
    let mut message = json!({"role":"assistant","content":answer,
        "tool_calls":calls});
    if let Some(timings) = timings {
        message["mokuji_timings"] = timings;
    }
    if output_limited {
        message["mokuji_output_limited"] = json!(true);
    }
    if tool_call_overflow {
        // 内部制御用の値はOpenAI互換メッセージに含めずagent_runへ通知する
        message["mokuji_tool_call_overflow"] = json!(true);
    }
    Ok(message)
}

#[cfg(test)]
mod metrics_tests {
    use super::*;
    use std::io::{Read, Write};

    /// 推論、本文、ツール、終了理由と使用量がそれぞれ記録される
    #[test]
    fn measures_stream_events() {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buffer = [0; 4096];
            let _ = socket.read(&mut buffer);
            let body = concat!(
                "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"completion_tokens\":7},\"timings\":{\"prompt_n\":3}}\n\n",
                "data: [DONE]\n\n"
            );
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        let start = Instant::now();
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        let mut metrics = StreamMetrics::default();
        let mut answer = String::new();
        let mut thinking = String::new();
        receive_measured(
            response,
            None,
            &mut answer,
            &mut thinking,
            start,
            &mut metrics,
        )
        .await
        .unwrap();
        server.join().unwrap();
        assert_eq!(answer, "hello");
        assert_eq!(thinking, "think");
        assert!(metrics.first_event_ms.is_some());
        assert!(metrics.first_thinking_ms.is_some());
        assert!(metrics.first_answer_ms.is_some());
        assert!(metrics.first_tool_ms.is_none());
        assert_eq!(metrics.finish_reason.as_deref(), Some("stop"));
        assert_eq!(metrics.usage.unwrap()["completion_tokens"], 7);
        assert_eq!(metrics.timings.unwrap()["prompt_n"], 3);
        });
    }
}
