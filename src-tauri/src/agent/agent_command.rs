// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-27
// モデルの開発コマンドを一件ずつ確認し、隔離実行の結果を対話へ返す

use super::agent_tools::tool_path;
use crate::{agent_stream::Progress, agent_verify};
use serde_json::{json, Value};
use std::{future::Future, path::Path};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandArgs {
    argv: Vec<String>,
    cwd: String,
    timeout_seconds: u16,
}

/// モデルの引数をそのまま分離して扱い、シェル用の文字列への連結を避ける
fn parse(arguments: &str) -> Result<CommandArgs, String> {
    let args: CommandArgs =
        serde_json::from_str(arguments).map_err(|e| format!("run_command: {e}"))?;
    if args.argv.first().is_none_or(|name| name.trim().is_empty())
        || args.argv.len() > 64
        || args.argv.iter().any(|s| s.contains('\0') || s.len() > 8192)
        || args.argv.iter().map(String::len).sum::<usize>() > 32768
        || !(1..=600).contains(&args.timeout_seconds)
    {
        return Err("argvは1〜64項目、各8 KiB、合計32 KiB以内、時間は1〜600秒です".into());
    }
    Ok(args)
}

/// 承認を見送った場合は実行せず、同じ状態を両方の実行ツールから返す
pub(super) fn approval_denied() -> Value {
    json!({"status":"approval_denied","executed":false,"error":"利用者が実行を見送りました。再要求は利用者の指示を待ってください"})
}

/// 今回公開したツールかを照合し、利用者が確認した要求と実行直前のパスを照合する
pub(super) async fn execute<F: Future<Output = Result<bool, String>>>(
    root: &Path,
    tools: &Value,
    arguments: &str,
    approve: impl FnOnce(Box<dyn FnOnce(String) -> Progress + Send>) -> F,
) -> Result<Value, String> {
    if !tools
        .as_array()
        .is_some_and(|list| list.iter().any(|t| t["function"]["name"] == "run_command"))
    {
        return Err("この生成では run_command を利用できません".into());
    }
    let args = parse(arguments)?;
    let cwd = tool_path(root, &args.cwd)?;
    if !cwd.is_dir() {
        return Err("作業場所にはフォルダーを指定してください".into());
    }
    let program = agent_verify::command_program(root, &cwd, &args.argv[0])?;
    let executable = program.clone();
    let argv = args.argv.clone();
    let directory = cwd.display().to_string();
    let timeout_seconds = args.timeout_seconds;
    let approved = approve(Box::new(move |approval_id| Progress::CommandApproval {
        approval_id,
        executable,
        argv,
        cwd: directory,
        timeout_seconds,
    }))
    .await?;
    if !approved {
        return Ok(approval_denied());
    }
    if tool_path(root, &args.cwd)? != cwd
        || agent_verify::command_program(root, &cwd, &args.argv[0])? != program
    {
        return Err("承認待ちの間に実行ファイルまたは作業場所が変わりました".into());
    }
    let mut command = args.argv.clone();
    command[0] = program;
    // ターン中断時は実行処理の破棄に伴い子プロセス群を停止する
    let (_sender, cancel) = tokio::sync::oneshot::channel();
    match super::agent_metrics::timed(agent_verify::run(root, &cwd, &command, timeout_seconds, cancel)).await {
        Ok(result) => Ok(result.command_result(&args.argv, &args.cwd)),
        Err(error) => {
            Ok(json!({"status":"launch_failed","argv":args.argv,"cwd":args.cwd,"error":error}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::agent_tools::{project_tools, tool_definitions};
    use crate::agent_prompts::PromptLanguage;

    #[test]
    fn command_requires_tools_and_valid_arguments() {
        let tools = tool_definitions(PromptLanguage::Ja);
        let args = |argv: Value, secs: u32| {
            json!({"argv":argv,"cwd":".","timeout_seconds":secs}).to_string()
        };
        assert!(parse(&args(json!([]), 1)).is_err());
        assert!(parse(&args(json!(["cargo"]), 601)).is_err());
        assert!(parse(&args(json!(["cargo", "x".repeat(8193)]), 1)).is_err());
        assert!(parse(&args(json!(vec!["a"; 65]), 1)).is_err());
        assert!(parse(&args(json!(vec!["a".repeat(8192); 5]), 1)).is_err());
        assert!(parse(&args(json!(["cargo", "test"]), 600)).is_ok());
        tauri::async_runtime::block_on(async {
            let root = std::env::current_dir().unwrap();
            assert!(
                execute(&root, &tools, &args(json!(["cargo"]), 1), |_| async {
                    panic!()
                })
                .await
                .is_err()
            );
            let offered = project_tools(PromptLanguage::En, true);
            assert!(execute(
                &root,
                &offered,
                r#"{"argv":["cargo"],"cwd":"..","timeout_seconds":1}"#,
                |_| async { panic!() }
            )
            .await
            .is_err());
        });
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn approval_applies_once_and_returns_exit_and_output() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let tools = project_tools(PromptLanguage::Ja, true);
        tauri::async_runtime::block_on(async {
            let args = r#"{"argv":["/usr/bin/touch","created"],"cwd":".","timeout_seconds":10}"#;
            let result = execute(&root, &tools, args, |event| async {
                let Progress::CommandApproval {
                    approval_id,
                    argv,
                    cwd,
                    timeout_seconds,
                    ..
                } = event("once".into())
                else {
                    panic!()
                };
                assert_eq!(approval_id, "once");
                assert_eq!(argv, ["/usr/bin/touch", "created"]);
                assert_eq!(cwd, root.display().to_string());
                assert_eq!(timeout_seconds, 10);
                Ok(false)
            })
            .await
            .unwrap();
            assert_eq!(result["status"], "approval_denied");
            assert!(!root.join("created").exists());
            for (argv, status, code) in [
                (json!(["echo", "hello world; echo foo"]), "completed", 0),
                (json!(["/usr/bin/false"]), "failed", 1),
            ] {
                let result = execute(
                    &root,
                    &tools,
                    &json!({"argv":argv,"cwd":".","timeout_seconds":10}).to_string(),
                    |_| async { Ok(true) },
                )
                .await
                .unwrap();
                assert_eq!(result["exit_code"], code, "{result}");
                assert_eq!(result["status"], status);
                if code == 0 {
                    assert_eq!(result["stdout"], "hello world; echo foo\n");
                }
            }
        });
    }

    /// 手元の教材を一時領域に複製し、各版のテストを独立した承認要求で実行する
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "第11章の教材とRustツールチェーンが必要"]
    fn chapter_11_cargo() {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/mokuji_book/examples/10-settings");
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        for file in [
            "Cargo.toml",
            "valid.txt",
            "broken.txt",
            "src/lib.rs",
            "src/app.rs",
            "src/config.rs",
        ] {
            std::fs::copy(sample.join(file), root.join(file)).unwrap();
        }
        let tools = project_tools(PromptLanguage::Ja, true);
        tauri::async_runtime::block_on(async {
            for (version, code, count) in [
                ("steps/V1.rs", 101, 3),
                ("steps/V2.rs", 101, 4),
                ("src/ui.rs", 0, 5),
            ] {
                // アプリでの保存と同様に、教材の元の更新時刻を引き継がず書き込む
                std::fs::write(
                    root.join("src/ui.rs"),
                    std::fs::read(sample.join(version)).unwrap(),
                )
                .unwrap();
                let result = execute(&root,&tools,r#"{"argv":["cargo","test","--offline","--lib"],"cwd":".","timeout_seconds":120}"#, |_| async { Ok(true) }).await.unwrap();
                let message =
                    crate::agent::agent_run::tool_result_message(&json!({"id":version}), &result)
                        .unwrap();
                assert_eq!(message["role"], "tool");
                assert_eq!(message["tool_call_id"], version);
                let result: Value =
                    serde_json::from_str(message["content"].as_str().unwrap()).unwrap();
                eprintln!("{version}: {result}");
                assert_eq!(result["exit_code"], code);
                assert!(result["stdout"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("{count} passed")));
            }
        });
    }
}
