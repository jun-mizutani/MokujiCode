// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 長い実装の試験で実際の対話処理を呼び、画面の自動適用応答を代行する

use crate::{agent, agent_prompts::PromptLanguage, agent_server::ServerManager};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};
use tauri::{
    ipc::{Channel, InvokeResponseBody},
    Manager,
};

/// 専用HOMEの印と試験入力を確認し、通常の利用者データから分離する
pub fn run_harness_bench() {
    let home = PathBuf::from(std::env::var_os("HOME").expect("benchmark HOME"));
    assert!(
        home.is_absolute() && home.join(".mokuji-benchmark").is_file(),
        "benchmark HOME required"
    );
    let project = home
        .join("project")
        .canonicalize()
        .expect("benchmark project");
    assert!(project.starts_with(home.canonicalize().expect("benchmark HOME")));
    let prompt = fs::read_to_string(home.join("prompt.txt")).expect("benchmark prompt");
    let mut context = crate::app_context();
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .manage(agent::AgentState::default())
        .manage(ServerManager::default())
        .setup(move |app| {
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let request_id = uuid::Uuid::new_v4().to_string();
                let callback_id = request_id.clone();
                let callback_app = handle.clone();
                let events = Arc::new(Mutex::new(Vec::<Value>::new()));
                let callback_events = events.clone();
                let started = Instant::now();
                let trace_path = home.join("bench-events.jsonl");
                let first_thinking = AtomicBool::new(false);
                let first_answer = AtomicBool::new(false);
                let auto_mode = std::env::var("MOKUJI_BENCH_AUTO_APPLY").unwrap_or_default();
                let test_project = project.clone();
                let save_checks = std::sync::atomic::AtomicUsize::new(0);
                let progress = Channel::new(move |body| {
                    if let InvokeResponseBody::Json(raw) = body {
                        if let Ok(event) = serde_json::from_str::<Value>(&raw) {
                            let kind = event["kind"].as_str().unwrap_or_default();
                            if kind == "round" {
                                first_thinking.store(false, Ordering::Relaxed);
                                first_answer.store(false, Ordering::Relaxed);
                            }
                            let trace = match kind {
                                "thinking" => !first_thinking.swap(true, Ordering::Relaxed),
                                "answer" => !first_answer.swap(true, Ordering::Relaxed),
                                "counting" | "round" | "input_budget" | "tool" | "retry"
                                | "output_limit" | "auto_apply_check" | "auto_apply_result" | "research" => true,
                                _ => false,
                            };
                            if trace {
                                let mut line =
                                    json!({"kind":kind,"ms":started.elapsed().as_millis() as u64});
                                if kind == "tool" {
                                    line["name"] = event["text"]["name"].clone();
                                } else if kind == "research" {
                                    line["notice"] = event["text"].clone();
                                } else if kind == "input_budget" {
                                    line["budget"] = event["text"].clone();
                                }
                                if let Ok(mut file) = fs::OpenOptions::new()
                                    .create(true)
                                    .append(true)
                                    .open(&trace_path)
                                {
                                    let _ = writeln!(file, "{line}");
                                }
                            }
                            if let Ok(mut log) = callback_events.lock() {
                                let mut entry =
                                    json!({"kind":kind,"ms":started.elapsed().as_millis() as u64});
                                if kind == "tool" {
                                    entry["name"] = event["text"]["name"].clone();
                                }
                                log.push(entry);
                            }
                            let state = callback_app.state::<agent::AgentState>();
                            match kind {
                                "auto_apply_check" => {
                                    if let Some(id) = event["text"]["proposal_id"].as_str() {
                                        if auto_mode == "external_update" {
                                            fs::write(
                                                test_project.join("example.py"),
                                                "external\n",
                                            )
                                            .expect("benchmark external update");
                                        }
                                        if auto_mode == "cancel" {
                                            let _ = agent::agent_run::agent_cancel(
                                                callback_app.state(),
                                                callback_id.clone(),
                                            );
                                        }
                                        agent::agent_run::agent_auto_apply_ready(
                                            state,
                                            callback_id.clone(),
                                            id.into(),
                                            if matches!(auto_mode.as_str(), "off" | "cancel")
                                                || (auto_mode == "off_second"
                                                    && save_checks.fetch_add(1, Ordering::Relaxed)
                                                        > 0)
                                            {
                                                None
                                            } else {
                                                Some(vec![])
                                            },
                                            Some(matches!(
                                                auto_mode.as_str(),
                                                "continue" | "off_second"
                                            )),
                                        );
                                    }
                                }
                                "git_worktree_check" => {
                                    if let Some(id) = event["text"]["check_id"].as_str() {
                                        agent::agent_run::agent_auto_apply_ready(
                                            state,
                                            callback_id.clone(),
                                            id.into(),
                                            None,
                                            None,
                                        );
                                    }
                                }
                                "git_approval" | "python_approval" => {
                                    if let Some(id) = event["text"]["approval_id"].as_str() {
                                        let _ = agent::agent_run::agent_approve_tool(
                                            state,
                                            callback_id.clone(),
                                            id.into(),
                                            false,
                                        );
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Ok(())
                });
                let second_progress = progress.clone();
                let resume = std::env::var("MOKUJI_BENCH_RESUME").as_deref() == Ok("1");
                let result = if resume {
                    agent::agent_run::bench_resume(&handle, &project.to_string_lossy(),
                        std::env::var("MOKUJI_BENCH_OMIT_NOTE").as_deref() == Ok("1"))
                } else {
                    agent::agent_run::agent_send(
                    handle.clone(),
                    handle.state::<agent::AgentState>(),
                    project.to_string_lossy().into_owned(),
                    1,
                    prompt,
                    Some("en".into()),
                    Some(PromptLanguage::En),
                    progress,
                    request_id.clone(),
                    None,
                    None,
                    vec![],
                    None,
                )
                    .await
                };
                let mut result = result;
                let mut followups: Vec<String> = fs::read(home.join("followups.json"))
                    .ok().and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_default();
                if followups.is_empty() && home.join("followup.txt").is_file() {
                    followups.push(fs::read_to_string(home.join("followup.txt")).unwrap());
                }
                for (index, followup) in followups.into_iter().enumerate() {
                    if index == 0 && home.join("restore-output.txt").is_file() {
                        let path = home.join("Library/Application Support/org.mztn.MokujiCode/server-profiles.json");
                        if let Ok(bytes) = fs::read(&path) {
                            if let Ok(mut settings) = serde_json::from_slice::<Value>(&bytes) {
                                settings["profiles"][0]["output_limit"] = json!(16384);
                                let _ = fs::write(path, serde_json::to_vec(&settings).unwrap());
                            }
                        }
                    }
                    if let Ok(ref turns) = result {
                        let _ = fs::write(home.join("partial-result.json"), serde_json::to_vec(turns).unwrap());
                    } else { break; }
                    if !resume && !(index == 0 && std::env::var("MOKUJI_BENCH_KEEP_PENDING").as_deref() == Ok("1")) {
                    if let Err(error) = agent::agent_run::bench_apply(&handle, &project.to_string_lossy()) {
                        eprintln!("benchmark apply: {error}");
                        break;
                    }
                    }
                    result = agent::agent_run::agent_send(
                        handle.clone(), handle.state::<agent::AgentState>(),
                        project.to_string_lossy().into_owned(), 1, followup,
                        Some("ja".into()), Some(PromptLanguage::Ja), second_progress.clone(),
                        request_id.clone(), None, None, vec![], None
                    ).await;
                }
                if result.is_ok() && home.join("apply-final.txt").is_file() {
                    if let Err(error) = agent::agent_run::bench_apply(&handle, &project.to_string_lossy()) {
                        eprintln!("benchmark final apply: {error}");
                    }
                }
                if let Ok(ref turns) = result {
                    let _ = fs::write(home.join("partial-result.json"), serde_json::to_vec(turns).unwrap());
                }
                let report = match result {
                    Ok(turns) => json!({"turns":turns,"events":*events.lock().unwrap()}),
                    Err(error) => json!({"error":error,"events":*events.lock().unwrap()}),
                };
                if let Err(error) = fs::write(
                    home.join("turn-result.json"),
                    serde_json::to_vec_pretty(&report).unwrap(),
                ) {
                    eprintln!("benchmark result: {error}");
                    handle.exit(1);
                    return;
                }
                handle.exit(0);
            });
            Ok(())
        })
        .build(context)
        .expect("benchmark app")
        .run(|_, _| {});
}
