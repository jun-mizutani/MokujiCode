// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-27
// 開発対話から切り離した評価と、保存・再検証・ターン終了に伴う記録

use super::{
    agent_context::count_input_tokens,
    agent_history::session_path,
    agent_project::{load_development, project, DevelopmentSteps},
    agent_tools::{read_tool, resolve_snapshot_path},
    tool_path, ActiveRequest, AgentState, Running,
};
use crate::{
    agent_changes,
    agent_prompts::{PromptKind, PromptLanguage, PromptSettings},
    agent_verify,
};
use futures_util::future::{select, Either};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, path::Path, sync::atomic::Ordering, time::Duration};
use tokio::sync::oneshot;

fn begin(state: &AgentState, id: String) -> Result<(Running<'_>, oneshot::Receiver<()>), String> {
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("別の依頼を実行中です".into());
    }
    let guard = Running(state);
    let (cancel, rx) = oneshot::channel();
    *state
        .active
        .lock()
        .map_err(|_| "実行状態を取得できません")? = Some(ActiveRequest {
        id,
        cancel: Some(cancel),
        tool_approval: None,
        auto_apply: None,
        auto_python: false,
    });
    Ok((guard, rx))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Material {
    criteria: String,
    filename: String,
    first_line: u32,
    kind: String,
    source: String,
}

/// 通常対話の履歴やツールを参照せず、選択された資料だけを二番目のメッセージにする
fn review_messages(system: &str, material: Material) -> Result<Value, String> {
    if material.source.trim().is_empty()
        || material.first_line == 0
        || !matches!(material.kind.as_str(), "code" | "document")
    {
        return Err("レビュー対象を確認してください".into());
    }
    Ok(
        json!([{"role":"system","content":system},{"role":"user","content":serde_json::to_string(&material).map_err(|e|e.to_string())?}]),
    )
}

#[tauri::command]
pub(crate) async fn agent_review(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    request_id: String,
    language: PromptLanguage,
    material: Material,
) -> Result<Value, String> {
    let (_guard, rx) = begin(state.inner(), request_id)?;
    let profile = crate::agent_server::request_profile(&app)?;
    let (limit, input) = profile.token_budget()?;
    let url = profile.chat_url()?;
    let settings = PromptSettings::read(&app)?;
    let mut body = profile.review_sampling();
    body["messages"] = review_messages(settings.text(PromptKind::Review, language), material)?;
    body["model"] = json!(profile.model);
    body["max_tokens"] = json!(limit);
    body["reasoning_effort"] = json!("none");
    body["reasoning_budget_tokens"] = json!(0);
    body["stream"] = json!(false);
    let task = async move {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3600))
            .build()
            .map_err(|e| e.to_string())?;
        if count_input_tokens(
            &client,
            url.join("/v1/chat/completions/input_tokens")
                .map_err(|e| e.to_string())?,
            &body,
        )
        .await?
            > input
        {
            return Err("レビューの入力が上限を超えました。対象範囲を選んでください".into());
        }
        let reply: Value = client
            .post(url)
            .json(&body)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        let choice = &reply["choices"][0];
        let m = &choice["message"];
        if m["tool_calls"].as_array().is_some_and(|v| !v.is_empty()) {
            return Err(
                "レビューでツールが要求されました。資料と評価条件を確認してください".into(),
            );
        }
        let text = m["content"].as_str().unwrap_or_default();
        let length = choice["finish_reason"] == "length";
        if text.trim().is_empty() {
            return Err(if length {
                "レビュー本文の前に生成上限に達しました"
            } else if m["reasoning_content"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
            {
                "推論のみ受信しました。対象を絞ってください"
            } else {
                "レビューの本文を受け取れませんでした"
            }
            .into());
        }
        Ok(json!({"text":text,"length":length}))
    };
    match select(rx, Box::pin(task)).await {
        Either::Left(_) => Err("中断".into()),
        Either::Right((result, _)) => result,
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hooks {
    after_save: bool,
    after_build_failure: bool,
    pub(super) after_turn: bool,
}

fn load<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.to_string()),
    }
}
fn store(path: &Path, data: &impl Serialize) -> Result<(), String> {
    fs::create_dir_all(path.parent().ok_or("保存先を確認してください")?)
        .map_err(|e| e.to_string())?;
    agent_changes::write_atomic(
        path,
        &serde_json::to_vec(data).map_err(|e| e.to_string())?,
        true,
        None,
        || Ok(()),
    )
}
pub(super) fn hooks(file: &Path) -> Result<Hooks, String> {
    load(&file.with_extension("hooks.json"))
}

#[tauri::command]
pub(crate) fn agent_hooks(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    settings: Option<Hooks>,
) -> Result<Hooks, String> {
    let (_, file) = project(&app, &project_path)?;
    if let Some(options) = settings {
        if state.busy.swap(true, Ordering::AcqRel) {
            return Err("対話の実行が終わってから保存してください".into());
        }
        let _guard = Running(state.inner());
        store(&file.with_extension("hooks.json"), &options)?;
        return Ok(options);
    }
    hooks(&file)
}

pub(super) fn report(kind: &str, subject: &str, first: usize, second: usize) -> Value {
    json!({"kind":kind,"subject":subject,"first":first,"second":second})
}
impl Hooks {
    /// 保存したファイルを読み直す。読み取り不能と空白ゼロを区別する
    pub(super) fn saved(&self, root: &Path, path: &str) -> Option<Value> {
        if !self.after_save {
            return None;
        }
        let read = read_tool(root, "read_file", &json!({"path":path}).to_string(), &[]).ok();
        let Some(text) = read.as_ref().and_then(|r| r["content"].as_str()) else {
            return Some(report("saveCheckUnavailable", path, 0, 0));
        };
        let lines = text
            .split(['\r', '\n'])
            .filter(|s| s.ends_with([' ', '\t']))
            .count();
        Some(report(
            "saveCheck",
            path,
            lines,
            usize::from(!text.is_empty() && !text.ends_with(['\r', '\n'])),
        ))
    }
    fn failure(&self, output: &str) -> Option<Value> {
        if !self.after_build_failure {
            return None;
        }
        let subject = diagnostics(output)
            .into_iter()
            .find(|d| d["severity"].as_str().unwrap_or("").contains("error"))
            .map(|d| {
                format!(
                    "{} — {}",
                    d["location"].as_str().unwrap(),
                    d["message"]
                        .as_str()
                        .unwrap()
                        .chars()
                        .take(300)
                        .collect::<String>()
                )
            })
            .unwrap_or_default();
        Some(report("buildFailure", &subject, 0, 0))
    }
}

/// Rustの見出しと位置行、Clangの単行診断を同じ形にそろえる
fn diagnostics(output: &str) -> Vec<Value> {
    let ansi = regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap();
    let title = regex::Regex::new(r"^(error|warning|note|help)(?:\[[^\]]+\])?:\s*(.+)$").unwrap();
    let location = regex::Regex::new(r"^\s*(?:-->|:::)\s+(.+:\d+:\d+)\s*$").unwrap();
    let clang = regex::Regex::new(
        r"^(.+?:\d+(?::\d+)?):\s*(fatal error|error|warning|note|remark):\s*(.+)$",
    )
    .unwrap();
    let panic = regex::Regex::new(r"^thread '.+' .*panicked at (.+:\d+:\d+):\s*$").unwrap();
    let mut panic_at = None;
    let mut pending = None;
    let mut result = Vec::new();
    let clean = ansi.replace_all(output, "");
    for line in clean.lines() {
        if let Some(at) = panic_at.take() {
            result.push(json!({"location":at,"severity":"panic","message":line.trim()}));
            if result.len() == 50 {
                break;
            }
        }
        if let Some(c) = panic.captures(line) {
            panic_at = Some(c[1].to_owned());
            pending = None;
        } else if let Some(c) = clang.captures(line) {
            result.push(json!({"location":&c[1],"severity":&c[2],"message":&c[3]}));
            pending = None
        } else if let Some(c) = title.captures(line) {
            pending = Some((c[1].to_owned(), c[2].to_owned()))
        } else if let Some(c) = location.captures(line) {
            if let Some((severity, message)) = pending.take() {
                result.push(json!({"location":&c[1],"severity":severity,"message":message}))
            }
        } else if !line.starts_with(char::is_whitespace) {
            pending = None
        }
        if result.len() == 50 {
            break;
        }
    }
    result
}

/// 画面で利用者が選んだ既存文書と、開いた時点のディスク情報を照合する
#[derive(Deserialize)]
pub(crate) struct Save {
    path: String,
    content: String,
    expected: crate::FileInfo,
}

fn verify(root: &Path, save: &Save, after: bool) -> Result<std::path::PathBuf, String> {
    let target = resolve_snapshot_path(root, Path::new(&save.path))
        .ok_or("プロジェクト内の既存文書を指定してください")?;
    let info = crate::file_info(&target)?;
    let changed = if after {
        fs::read(&target).map_err(|e| e.to_string())? != save.content.as_bytes()
    } else {
        info != save.expected
    };
    if changed {
        return Err(format!("保存対象が変わりました: {}", save.path));
    }
    Ok(target)
}

#[tauri::command]
pub(crate) fn agent_verification_history(
    app: tauri::AppHandle,
    project_path: String,
    session_id: u16,
) -> Result<Vec<Value>, String> {
    let (_, file) = project(&app, &project_path)?;
    load(&session_path(&file, session_id)?.with_extension("verification.json"))
}

#[tauri::command]
pub(crate) async fn agent_recheck(
    app: tauri::AppHandle,
    state: tauri::State<'_, AgentState>,
    project_path: String,
    session_id: u16,
    approved: DevelopmentSteps,
    saves: Vec<Save>,
    request_id: String,
) -> Result<Value, String> {
    let (_guard, rx) = begin(state.inner(), request_id)?;
    let (root, file) = project(&app, &project_path)?;
    let path = session_path(&file, session_id)?.with_extension("verification.json");
    recheck(root, file, path, approved, saves, rx).await
}

/// 保存前に全件、個別保存の直前と各手順の直前に対象の版を検査する
async fn recheck(
    root: std::path::PathBuf,
    file: std::path::PathBuf,
    path: std::path::PathBuf,
    approved: DevelopmentSteps,
    saves: Vec<Save>,
    mut rx: oneshot::Receiver<()>,
) -> Result<Value, String> {
    let mut history: Vec<Value> = load(&path)?;
    let steps = load_development(&file.with_extension("development.json"))?;
    if !steps.commands_available()
        || (steps.build.is_none() && steps.test.is_none())
        || steps.build != approved.build
        || steps.test != approved.test
    {
        return Err("ビルドとテストの登録内容を確認してください".into());
    }
    let hooks = hooks(&file)?;
    let mut run = json!({"date":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64,"steps":[],"saved":[],"reports":[],"state":"running"});
    let result: Result<(), String> = async {
        for save in &saves {
            verify(&root, save, false)?;
        }
        for step in [&steps.build, &steps.test].into_iter().flatten() {
            if step.argv.is_empty()
                || !tool_path(&root, &step.cwd)?.is_dir()
                || !(1..=600).contains(&step.timeout_seconds)
            {
                return Err("開発手順を確認してください".into());
            }
        }
        for save in &saves {
            if rx.try_recv().is_ok() {
                run["state"] = json!("cancelled");
                return Ok(());
            }
            let target = verify(&root, save, false)?;
            let relative = target
                .strip_prefix(&root)
                .map_err(|e| e.to_string())?
                .to_string_lossy();
            let info = crate::write_text_file(
                target.to_string_lossy().into_owned(),
                save.content.clone(),
                Some(save.expected.clone()),
                None,
            )?;
            run["saved"]
                .as_array_mut()
                .unwrap()
                .push(json!({"path":save.path,"info":info}));
            if let Some(report) = hooks.saved(&root, &relative) {
                run["reports"].as_array_mut().unwrap().push(report)
            }
        }
        for (name, step) in [("build", steps.build), ("test", steps.test)] {
            let Some(step) = step else { continue };
            for save in &saves {
                verify(&root, save, true)?;
            }
            if rx.try_recv().is_ok() {
                run["state"] = json!("cancelled");
                return Ok(());
            }
            let cwd = tool_path(&root, &step.cwd)?;
            let mut argv = step.argv.clone();
            argv[0] = agent_verify::command_program(&root, &cwd, &argv[0])?;
            let (tx, cancel) = oneshot::channel();
            let task = Box::pin(agent_verify::run(
                &root,
                &cwd,
                &argv,
                step.timeout_seconds,
                cancel,
            ));
            let outcome = match select(&mut rx, task).await {
                Either::Left((_, pending)) => {
                    let _ = tx.send(());
                    let _ = pending.await;
                    run["state"] = json!("cancelled");
                    return Ok(());
                }
                Either::Right((result, _)) => result,
            };
            let mut item = match outcome {
                Ok(v) => v.command_result(&step.argv, &step.cwd),
                Err(e) => json!({"status":"launch_failed","error":e,"stderr":"","stdout":""}),
            };
            item["purpose"] = json!(name);
            item["command"] = json!(step);
            let output = format!(
                "{}\n{}",
                item["stderr"].as_str().unwrap_or_default(),
                item["stdout"].as_str().unwrap_or_default()
            );
            let passed = item["status"] == "completed";
            if !passed && name == "build" {
                if let Some(report) = hooks.failure(&output) {
                    run["reports"].as_array_mut().unwrap().push(report)
                }
            }
            item["resolved_argv"] = json!(argv);
            let mut unique = Vec::new();
            for stream in ["stderr", "stdout"] {
                let found = diagnostics(item[stream].as_str().unwrap_or_default());
                if found.len() == 50 {
                    item["diagnostics_truncated"] = json!(true)
                }
                for d in found {
                    if !unique.contains(&d) {
                        unique.push(d)
                    }
                }
            }
            item["diagnostics"] = json!(unique);
            if comparable(&item) {
                if let Some(old) = history
                    .iter()
                    .rev()
                    .filter(|v| v["state"] != "cancelled")
                    .filter_map(|r| r["steps"].as_array())
                    .flatten()
                    .find(|v| {
                        v["purpose"] == name
                            && v["command"] == item["command"]
                            && v["resolved_argv"] == item["resolved_argv"]
                    })
                {
                    if comparable(old) {
                        item["changes"] = changes(&old["diagnostics"], &item["diagnostics"])
                    }
                }
            }
            run["steps"].as_array_mut().unwrap().push(item);
            if !passed {
                run["state"] = json!("failed");
                return Ok(());
            }
        }
        run["state"] = json!("passed");
        Ok(())
    }
    .await;
    if let Err(e) = result {
        run["state"] = json!("failed");
        run["error"] = json!(e)
    }
    history.push(run.clone());
    if let Err(e) = store(&path, &history) {
        run["storage_error"] = json!(e)
    }
    Ok(run)
}

fn comparable(step: &Value) -> bool {
    matches!(step["status"].as_str(), Some("completed" | "failed"))
        && step["output_truncated"] == false
        && step["diagnostics_truncated"] != true
        && step["exit_code"].is_number()
}
fn changes(before: &Value, after: &Value) -> Value {
    let mut old = before.as_array().cloned().unwrap_or_default();
    let mut added = vec![];
    for d in after.as_array().into_iter().flatten() {
        let source = |v: &Value| {
            v["location"]
                .as_str()
                .unwrap_or_default()
                .rsplitn(3, ':')
                .last()
                .unwrap_or_default()
                .to_string()
        };
        if let Some(i) = old.iter().position(|v| v == d).or_else(|| {
            old.iter().position(|v| {
                v["message"] == d["message"]
                    && v["severity"] == d["severity"]
                    && source(v) == source(d)
            })
        }) {
            old.remove(i);
        } else {
            added.push(d)
        }
    }
    json!({"resolved":old,"new":added})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_review_matches_book() {
        let fixture: Value =
            serde_json::from_str(include_str!("fixtures/18-request.json")).unwrap();
        let material =
            serde_json::from_str(fixture["messages"][1]["content"].as_str().unwrap()).unwrap();
        let settings = PromptSettings::default();
        let actual = review_messages(
            settings.text(PromptKind::Review, PromptLanguage::Ja),
            material,
        )
        .unwrap();
        assert_eq!(actual, fixture["messages"]);
    }
    #[test]
    fn hooks_match_swift_fixture() {
        let dir = tempfile::tempdir().unwrap();
        let root = &dir.path().canonicalize().unwrap();
        let path = "app/tests/review.rs";
        fs::create_dir_all(root.join("app/tests")).unwrap();
        let text = include_str!("fixtures/18-review.rs")
            .trim_end()
            .replace("ui.apply(42);", "ui.apply(42);  ");
        fs::write(root.join(path), &text).unwrap();
        let example: Value = serde_json::from_str(include_str!("fixtures/19-hooks.json")).unwrap();
        let hooks: Hooks = serde_json::from_value(example["settings"].clone()).unwrap();
        assert!(Hooks::default().saved(root, path).is_none());
        assert_eq!(
            hooks.saved(root, path).unwrap(),
            example["turn"]["hookReports"][0]
        );
        assert_eq!(fs::read_to_string(root.join(path)).unwrap(), text);
        assert_eq!(hooks.failure("error[E0425]: cannot find value `missing` in this scope\n --> tests/review.rs:6:14").unwrap(),example["verification"]["hookReports"][0]);
        assert_eq!(
            report("turnSummary", "", 1, 0),
            example["turn"]["hookReports"][1]
        );
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn recheck_real_commands() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("app");
        fs::create_dir(&root).unwrap();
        let file = base.join("session.json");
        let path = file.with_extension("verification.json");
        let data = json!({"build":{"argv":["/bin/sh","-c","if grep -q bad review.rs; then echo 'review.rs:6:14: error: missing' >&2; exit 1; fi"],"cwd":".","timeout_seconds":10},"test":{"argv":["/usr/bin/touch","tested"],"cwd":".","timeout_seconds":10}});
        store(&file.with_extension("development.json"), &data).unwrap();
        store(
            &file.with_extension("hooks.json"),
            &json!({"afterSave":true,"afterBuildFailure":true,"afterTurn":true}),
        )
        .unwrap();
        let target = root.join("review.rs");
        fs::write(&target, "old").unwrap();
        let save = |text: &str| Save {
            path: target.to_string_lossy().into_owned(),
            expected: crate::file_info(&target).unwrap(),
            content: text.into(),
        };
        let run = |saves| {
            let (_tx, rx) = oneshot::channel();
            tauri::async_runtime::block_on(recheck(
                root.clone(),
                file.clone(),
                path.clone(),
                serde_json::from_value(data.clone()).unwrap(),
                saves,
                rx,
            ))
            .unwrap()
        };
        let stale = save("bad");
        fs::write(&target, "external").unwrap();
        assert_eq!(run(vec![stale])["state"], "failed");
        assert_eq!(fs::read_to_string(&target).unwrap(), "external");
        let failed = run(vec![save("bad ")]);
        assert_eq!(failed["reports"][1]["kind"], "buildFailure", "{failed}");
        assert!(!root.join("tested").exists());
        let passed = run(vec![save("fixed\n")]);
        assert_eq!(passed["state"], "passed", "{passed}");
        assert_eq!(
            passed["steps"][0]["changes"]["resolved"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(root.join("tested").exists());
        assert_eq!(load::<Vec<Value>>(&path).unwrap().len(), 3);
    }
}

/// 送信時の本文を表示して承認を待ち、ディスクの版とプロジェクト内の保存先を再照合する
pub(super) async fn save_document(
    root: &Path,
    tools: &Value,
    arguments: &str,
    snapshots: &[super::agent_tools::EditorSnapshot],
    state: &AgentState,
    request_id: &str,
    progress: &tauri::ipc::Channel<crate::agent_stream::Progress>,
) -> Result<(Value, Option<(std::path::PathBuf, String)>), String> {
    use crate::agent_stream::Progress;
    if !tools
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v["function"]["name"] == "save_file"))
    {
        return Err("save_file を利用できません".into());
    }
    let args: Value = serde_json::from_str(arguments).map_err(|e| e.to_string())?;
    let path = args["path"]
        .as_str()
        .filter(|_| args.as_object().is_some_and(|v| v.len() == 1))
        .ok_or("path を確認してください")?;
    let file = tool_path(root, path)?;
    let snapshot = snapshots
        .iter()
        .find(|s| s.path == file)
        .ok_or("未保存の文書を確認してください")?;
    let baseline = snapshot
        .expected
        .clone()
        .ok_or("文書を開き直してください")?;
    let target = file.to_string_lossy().into_owned();
    let content = &snapshot.content;
    let current = crate::file_info(&file)?;
    if current != baseline {
        return Err("ディスク上のファイルが変更されています".into());
    }
    if fs::read(&file).map_err(|e| e.to_string())? == content.as_bytes() {
        return Ok((
            json!({"status":"already_saved","path":path,"byte_count":content.len(),"sha256":current.sha256}),
            None,
        ));
    }
    let approved =
        super::agent_run::request_tool_approval(state, request_id, progress, |approval_id| {
            Progress::SaveApproval {
                approval_id,
                path: target.clone(),
                content: content.clone(),
            }
        })
        .await?;
    if !approved {
        return Ok((super::agent_command::approval_denied(), None));
    }
    if tool_path(root, path)? != file {
        return Err("保存先を確認してください".into());
    }
    let info = crate::write_text_file(target.clone(), content.clone(), Some(baseline), None)?;
    let _ = progress.send(Progress::DocumentSaved {
        path: target,
        info: json!(info),
    });
    Ok((
        json!({"status":"saved","path":path,"byte_count":info.size,"sha256":info.sha256}),
        Some((file, path.to_owned())),
    ))
}
