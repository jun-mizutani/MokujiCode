// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-27
// Tauriのエージェントモジュールと実行中の共通状態をまとめる

use serde::Serialize;
use serde_json::Value;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::{collections::VecDeque, path::PathBuf};
use tokio::sync::oneshot;

pub(crate) mod agent_workflow;
mod agent_artifacts;
pub(crate) mod agent_context;
mod agent_git;
pub(crate) mod agent_git_menu;
pub(crate) mod agent_git_repositories;
pub(crate) mod agent_history;
mod agent_metrics;
pub(crate) mod agent_project;
mod agent_receipts;
pub(crate) mod agent_references;
mod agent_research;
mod agent_replay;
mod agent_command;
pub(crate) mod agent_run;
#[path = "agent/agent_live_context.rs"]
mod agent_live_context;
pub(crate) mod agent_storage;
pub(crate) mod agent_tools;

pub(crate) use agent_tools::tool_path;

#[derive(Default)]
pub struct AgentState {
    busy: AtomicBool,
    active: Mutex<Option<ActiveRequest>>,
    requests: Mutex<VecDeque<ModelRequest>>,
}

/// 実際に生成へ送る本文をプロセス内に保持し、画面から要求されたときだけ返す
struct ModelRequest {
    scope: PathBuf,
    body: Value,
    info: ModelRequestInfo,
}

#[derive(Clone, Serialize)]
pub struct ModelRequestInfo {
    id: u64,
    kind: &'static str,
    input_tokens: u32,
    timings: Option<Value>,
}

impl AgentState {
    /// 計数だけの要求を除き、生成の送信開始時に同じJSONを記録する
    fn record_request(
        &self,
        scope: &std::path::Path,
        kind: &'static str,
        body: &Value,
        input_tokens: u32,
        progress: &tauri::ipc::Channel<crate::agent_stream::Progress>,
    ) -> u64 {
        let Ok(mut requests) = self.requests.lock() else {
            return 0;
        };
        let id = requests.back().map_or(1, |request| request.info.id + 1);
        let info = ModelRequestInfo {
            id,
            kind,
            input_tokens,
            timings: None,
        };
        let _ = progress.send(crate::agent_stream::Progress::ModelRequest(info.clone()));
        if requests.len() == 12 {
            requests.pop_front();
        }
        requests.push_back(ModelRequest {
            scope: scope.to_owned(),
            body: body.clone(),
            info,
        });
        id
    }

    /// サーバーが返した計測値を同じ要求に追加する
    fn record_timings(
        &self,
        id: u64,
        reply: &Value,
        progress: &tauri::ipc::Channel<crate::agent_stream::Progress>,
    ) {
        let Some(timings) = reply.get("mokuji_timings") else {
            return;
        };
        let Ok(mut requests) = self.requests.lock() else {
            return;
        };
        if let Some(request) = requests.iter_mut().find(|request| request.info.id == id) {
            request.info.timings = Some(timings.clone());
            let _ = progress.send(crate::agent_stream::Progress::ModelRequest(
                request.info.clone(),
            ));
        }
    }
}

struct ActiveRequest {
    id: String,
    cancel: Option<oneshot::Sender<()>>,
    tool_approval: Option<PendingToolApproval>,
    auto_apply: Option<(String, oneshot::Sender<Option<(Vec<String>, bool)>>)>,
    auto_python: bool,
}

/// AIが提示したPythonを一件ずつ確認し、同じ要求への承認だけを返す
pub(crate) struct PendingToolApproval {
    pub(crate) id: String,
    pub(crate) response: oneshot::Sender<bool>,
}

struct Running<'a>(&'a AgentState);
impl Drop for Running<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.0.active.lock() {
            *active = None;
        }
        self.0.busy.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod request_tests {
    use super::*;
    use serde_json::json;

    /// 計数した本文とサーバー計測値を、種類と対話を保ったまま対応付ける
    #[test]
    fn observations_keep_payload_and_only_update_the_matching_request() {
        let state = AgentState::default();
        let scope = std::path::Path::new("session.json");
        let progress = tauri::ipc::Channel::new(|_| Ok(()));
        let body = json!({"messages":[{"role":"user","content":"keep this"}],"stream":true});
        let normal = state.record_request(scope, "normal", &body, 1242, &progress);
        let explanation =
            state.record_request(scope, "explanation", &json!({"messages":[]}), 12, &progress);
        state.record_timings(
            normal,
            &json!({"mokuji_timings":{"cache_n":1200,"prompt_n":42}}),
            &progress,
        );
        let requests = state.requests.lock().unwrap();
        assert_ne!(normal, explanation);
        assert_eq!(requests[0].scope, scope);
        assert_eq!(requests[0].body, body);
        assert_eq!(requests[0].info.input_tokens, 1242);
        assert_eq!(requests[0].info.timings.as_ref().unwrap()["cache_n"], 1200);
        assert_eq!(requests[1].info.kind, "explanation");
        assert!(requests[1].info.timings.is_none());
    }
}

#[cfg(feature = "harness-bench")]
mod compaction_bench;
#[cfg(feature = "harness-bench")]
pub(crate) use compaction_bench::run as run_compaction_bench;
