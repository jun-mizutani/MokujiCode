// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-27
// 利用者が承認した開発手順を隔離して実行し、終了状態と出力を返す

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Deserialize, Serialize)]
pub struct VerificationResult {
    state: String,
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    #[serde(default, skip_serializing)]
    truncated: bool,
}

/// 現在のOSでPythonと対応する隔離機構を使えるときだけモデルへツールを公開する
pub fn python_available() -> bool {
    #[cfg(target_os = "macos")]
    return macos::python_available();
    #[cfg(target_os = "linux")]
    return linux::python_available();
    #[cfg(target_os = "windows")]
    return windows::python_available();
    #[allow(unreachable_code)]
    false
}

/// Pythonの実行結果と一緒に記録するOS隔離方式の名前を返す
fn python_sandbox_name() -> &'static str {
    #[cfg(target_os = "macos")]
    return "macOS Seatbelt";
    #[cfg(target_os = "linux")]
    return "Linux bubblewrap";
    #[cfg(target_os = "windows")]
    return "Windows Sandbox";
    #[allow(unreachable_code)]
    "OS sandbox unavailable"
}

#[cfg(not(target_os = "macos"))]
pub async fn run(
    _: &Path,
    _: &Path,
    _: &[String],
    _: u16,
    _: tokio::sync::oneshot::Receiver<()>,
) -> Result<VerificationResult, String> {
    Err("このOSの隔離実行は準備中です".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub async fn run_python(_: &Path, _: &Path, _: &str, _: u16) -> Result<VerificationResult, String> {
    Err("このOSのPython隔離実行は準備中です".into())
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::{
        fs,
        io::{self, Read},
        os::unix::process::CommandExt,
        path::PathBuf,
        process::{Child, Command, Stdio},
        sync::mpsc,
        time::{Duration, Instant},
    };

    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }

    /// 実行終了や中断時にグループ全体を止め、出力パイプを閉じられるようにする
    struct ProcessGroup(Child);
    impl Drop for ProcessGroup {
        fn drop(&mut self) {
            // 新規プロセスグループは子のPIDを識別子として持つ
            unsafe { kill(-(self.0.id() as i32), 9) };
            let _ = self.0.wait();
        }
    }

    /// 出力を読み流し、画面に必要な末尾を最大16 KiB保持する
    fn capture(mut stream: impl Read) -> (String, bool) {
        let mut tail = Vec::new();
        let mut buffer = [0; 4096];
        let mut truncated = false;
        loop {
            match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    tail.extend_from_slice(&buffer[..count]);
                    let excess = tail.len().saturating_sub(16 * 1024);
                    truncated |= excess > 0;
                    tail.drain(..excess);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let text = String::from_utf8_lossy(&tail);
        (text.into_owned(), truncated)
    }

    /// SBPL文字列を組み立てる前にパスの表記を確認する
    fn literal(path: &Path) -> Result<String, String> {
        let value = path.to_str().ok_or("パスをUTF-8として読み取れません")?;
        if value.chars().any(char::is_control) {
            return Err("パスに制御文字があります".into());
        }
        Ok(format!(
            "\"{}\"",
            value.replace('\\', "\\\\").replace('"', "\\\"")
        ))
    }

    /// 読み取りは作業領域とツールチェーンに、書き込みは作業領域と一時領域に制限する
    fn policy(root: &Path, scratch: &Path, rust: Option<&Path>) -> Result<String, String> {
        let root_value = literal(root)?;
        let scratch_value = literal(scratch)?;
        let mut protections = String::new();
        if let Some(bin) = rust {
            let tools = literal(bin.parent().ok_or("Rustの配置を確認してください")?)?;
            protections.push_str(&format!("(allow file-read* (subpath {tools}))\n"));
        }
        // プロジェクトの管理データと、ホーム内にある両アプリの保存データを保護する
        let home = dirs::home_dir().ok_or("ホームフォルダーを確認してください")?;
        if root.parent().is_none() || root == home.canonicalize().unwrap_or_else(|_| home.clone())
        {
            return Err("作業専用のプロジェクトフォルダーを選択してください".into());
        }
        let management = [".git", ".codex", ".agents", ".aws", ".ssh"].map(|name| root.join(name));
        let private = [".ssh", ".aws", ".codex", "Library/Keychains",
            "Library/Application Support/MokujiAgent", "Library/Application Support/org.mztn.MokujiCode"]
            .map(|name| home.join(name)).map(|path| path.canonicalize().unwrap_or(path));
        for path in management.into_iter().chain(private) {
            let protected = literal(&path)?;
            protections.push_str(&format!("(deny file-read-data (subpath {protected}))\n(deny file-write* (subpath {protected}))\n"));
        }
        let app = std::env::current_exe().map_err(|error| error.to_string())?;
        let app = app
            .ancestors()
            .find(|path| path.extension().is_some_and(|ext| ext == "app"))
            .or_else(|| app.parent())
            .ok_or("アプリのパスがありません")?;
        protections.push_str(&format!("(deny file-write* (subpath {}))\n", literal(app)?));
        for path in app
            .ancestors()
            .skip(1)
            .take_while(|path| *path != root && path.starts_with(root))
        {
            protections.push_str(&format!(
                "(deny file-write-unlink (literal {}))\n",
                literal(path)?
            ));
        }
        Ok(format!(
            r#"(version 1)
(deny default)
(allow process-exec process-fork sysctl-read file-read-metadata)
(allow signal (target same-sandbox))
(allow process-info* (target same-sandbox))
(allow file-read* (literal "/") (subpath "/System") (subpath "/usr") (subpath "/bin")
    (subpath "/Library/Developer") (subpath "/Library/Frameworks") (subpath "/Applications/Xcode.app")
    (subpath "/private/var/db") (subpath "/opt/homebrew") (subpath "/usr/local")
    (subpath {root_value}) (subpath {scratch_value}) (literal "/private/etc/ssl/openssl.cnf") (literal "/dev/null"))
(allow file-write* (subpath {root_value}) (subpath {scratch_value}))
(allow file-write-data (literal "/dev/null"))
{protections}
(deny network*)"#
        ))
    }

    /// rustupのプロキシを経由せず、隔離環境から安定版の実体と標準ライブラリだけを参照する
    fn rust_bin() -> Option<PathBuf> {
        let home = dirs::home_dir()?;
        let bin = home
            .join(".rustup/toolchains")
            .join(format!("stable-{}-apple-darwin", std::env::consts::ARCH))
            .join("bin");
        (bin.join("cargo").is_file() && bin.join("rustc").is_file()).then_some(bin)
    }

    /// 既定のツール検索先とプロジェクト内の相対パスから実行ファイルを選ぶ
    pub(crate) fn program(name: &str, cwd: &Path) -> Result<PathBuf, String> {
        let path = Path::new(name);
        if path.is_absolute() || path.components().count() > 1 {
            return fs::canonicalize(cwd.join(path)).map_err(|error| error.to_string());
        }
        if matches!(name, "cargo" | "rustc") {
            if let Some(bin) = rust_bin() {
                return Ok(bin.join(name));
            }
        }
        SEARCH_PATH
            .split(':')
            .map(|dir| Path::new(dir).join(path))
            .find(|file| file.is_file())
            .ok_or_else(|| format!("{name} が見つかりません。実行ファイルのパスを指定してください"))
    }

    const SEARCH_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

    /// Python 3とSeatbeltの実行ファイルが揃うことを確認する
    /// 実行可能な Python を、ツール公開時と実行時で同じ順序で探す
    fn python_program() -> Option<&'static Path> {
        use std::os::unix::fs::PermissionsExt;
        [
            "/opt/homebrew/bin/python3",
            "/Library/Frameworks/Python.framework/Versions/Current/bin/python3",
            "/usr/local/bin/python3",
            "/usr/bin/python3",
        ]
        .into_iter()
        .map(Path::new)
        .find(|path| path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
    }

    pub fn python_available() -> bool {
        Path::new("/usr/bin/sandbox-exec").is_file() && python_program().is_some()
    }

    /// 確認済みの引数で子プロセスを起動し、状態を監視して終了時点の出力を返す
    pub async fn run(
        root: &Path,
        cwd: &Path,
        argv: &[String],
        seconds: u16,
        cancel: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<VerificationResult, String> {
        run_process(root, cwd, argv, seconds, None, Some(cancel)).await
    }

    /// Pythonの標準入力からコードを渡し、ファイルに保存せず隔離環境で実行する
    pub async fn run_python(
        root: &Path,
        cwd: &Path,
        code: &str,
        seconds: u16,
    ) -> Result<VerificationResult, String> {
        let executable = python_program().ok_or("利用できるPython 3を確認できません")?;
        let argv = vec![
            executable.to_string_lossy().into_owned(),
            "-I".into(),
            "-B".into(),
        ];
        run_process(root, cwd, &argv, seconds, Some(code), None).await
    }

    /// 承認済みの引数と必要な標準入力だけを子プロセスへ渡す
    async fn run_process(
        root: &Path,
        cwd: &Path,
        argv: &[String],
        seconds: u16,
        python_source: Option<&str>,
        mut cancel: Option<tokio::sync::oneshot::Receiver<()>>,
    ) -> Result<VerificationResult, String> {
        if !cwd.canonicalize().map_err(|e| e.to_string())?.starts_with(root) {
            return Err("プロジェクト内の作業場所を指定してください".into());
        }
        let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
        let job = scratch
            .path()
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let executable = program(&argv[0], cwd)?;
        let rust = rust_bin().filter(|bin| executable.parent() == Some(bin.as_path()));
        // 隔離環境でxcrunを経由せずにRustからリンカーとSDKを参照する
        let sdk = [
            ("/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin", "/Applications/Xcode.app/Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk"),
            ("/Library/Developer/CommandLineTools/usr/bin","/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk"),
        ].into_iter().find(|(bin,sdk)| Path::new(bin).join("cc").is_file() && Path::new(sdk).is_dir())
            .filter(|_| matches!(executable.file_name().and_then(|s|s.to_str()), Some("cargo"|"rustc")));
        let path = rust.as_ref().map_or_else(
            || SEARCH_PATH.to_string(),
            |bin| format!("{}:{SEARCH_PATH}", bin.display()),
        );
        let path = match sdk {
            Some((bin, _)) => format!("{bin}:{path}"),
            None => path,
        };
        let mut arguments = argv[1..].to_vec();
        if let Some(code) = python_source {
            let script = job.join("main.py");
            std::fs::write(&script, code).map_err(|error| error.to_string())?;
            arguments.push(script.to_string_lossy().into_owned());
        }
        let child = Command::new("/usr/bin/sandbox-exec")
            .arg("-p")
            .arg(policy(root, &job, rust.as_deref())?)
            .arg(executable)
            .args(&arguments)
            .current_dir(cwd)
            .env_clear()
            .envs(sdk.map(|(_, sdk)| ("SDKROOT", sdk)))
            .env("PATH", path)
            .env("HOME", &job)
            .env("TMPDIR", &job)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|error| error.to_string())?;
        let mut child = ProcessGroup(child);
        let stdout = child.0.stdout.take().ok_or("標準出力を取得できません")?;
        let stderr = child.0.stderr.take().ok_or("標準エラーを取得できません")?;
        let (stdout_tx, stdout_rx) = mpsc::sync_channel(1);
        let (stderr_tx, stderr_rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ = stdout_tx.send(capture(stdout));
        });
        std::thread::spawn(move || {
            let _ = stderr_tx.send(capture(stderr));
        });
        let deadline = Instant::now() + Duration::from_secs(u64::from(seconds));
        let (state, exit_code) = loop {
            if let Some(exit) = child.0.try_wait().map_err(|error| error.to_string())? {
                break (
                    if exit.success() { "passed" } else { "failed" },
                    exit.code(),
                );
            }
            if cancel
                .as_mut()
                .is_some_and(|receiver| receiver.try_recv().is_ok())
            {
                break ("cancelled", None);
            }
            if Instant::now() >= deadline {
                break ("timeout", None);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        drop(child);
        let (stdout, out_cut) = stdout_rx
            .recv_timeout(Duration::from_millis(500))
            .unwrap_or_else(|_| ("（標準出力の取得を終了しました）".into(), true));
        let (stderr, err_cut) = stderr_rx
            .recv_timeout(Duration::from_millis(500))
            .unwrap_or_else(|_| ("（標準エラーの取得を終了しました）".into(), true));
        Ok(VerificationResult {
            state: state.into(),
            exit_code,
            stdout,
            stderr,
            truncated: out_cut || err_cut,
        })
    }
}

#[cfg(target_os = "macos")]
pub use macos::{run, run_python};

/// 承認画面に実際の実行ファイルを提示し、相対指定でプロジェクト外へ出る操作を防ぐ
pub(crate) fn command_program(root: &Path, cwd: &Path, name: &str) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        let program = macos::program(name, cwd)?
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !Path::new(name).is_absolute() && name.contains('/') && !program.starts_with(root) {
            return Err("相対指定の実行ファイルはプロジェクト内に限ります".into());
        }
        if !program.is_file()
            || program
                .metadata()
                .map_err(|e| e.to_string())?
                .permissions()
                .mode()
                & 0o111
                == 0
        {
            return Err("実行可能ファイルを指定してください".into());
        }
        program
            .into_os_string()
            .into_string()
            .map_err(|_| "実行ファイルのパスを確認してください".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (root, cwd, name);
        Err("このOSの隔離実行は準備中です".into())
    }
}

#[cfg(target_os = "linux")]
#[path = "agent_verify_linux.rs"]
mod linux;

#[cfg(target_os = "linux")]
pub use linux::run_python;

#[cfg(target_os = "windows")]
#[path = "agent_verify_windows.rs"]
mod windows;

#[cfg(target_os = "windows")]
pub use windows::run_python;

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    // 実際のCコンパイラーで生成した実行ファイルを、同じ制限内で起動する
    #[test]
    fn builds_and_runs_a_small_c_program() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        std::fs::write(
            root.join("hello.c"),
            "#include <stdio.h>\nint main(void) { puts(\"hello\"); }\n",
        )
        .unwrap();
        tauri::async_runtime::block_on(async {
            let (_cancel, receiver) = tokio::sync::oneshot::channel();
            let tools = Path::new("/Library/Developer/CommandLineTools");
            let args = if tools.join("usr/bin/clang").is_file()
                && tools.join("SDKs/MacOSX.sdk").is_dir()
            {
                [
                    "/Library/Developer/CommandLineTools/usr/bin/clang",
                    "-isysroot",
                    "/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk",
                    "hello.c",
                    "-o",
                    "hello",
                ]
                .map(str::to_owned)
                .to_vec()
            } else {
                ["/usr/bin/clang", "hello.c", "-o", "hello"]
                    .map(str::to_owned)
                    .to_vec()
            };
            let result = run(&root, &root, &args, 15, receiver).await.unwrap();
            assert_eq!(result.state, "passed", "{}", result.stderr);
            let (_cancel, receiver) = tokio::sync::oneshot::channel();
            let result = run(&root, &root, &["./hello".into()], 5, receiver)
                .await
                .unwrap();
            assert_eq!(result.state, "passed", "{}", result.stderr);
            assert_eq!(result.stdout.trim(), "hello");
        });
    }

    // 一時プロジェクトの管理用ファイルで読み書き両方の拒否を確認する
    #[test]
    fn protected_project_files_are_private() {
        if !python_available() { return; }
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        for name in [".git", ".agents", ".codex", ".ssh", ".aws"] {
            std::fs::create_dir(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("protected.txt"), "KEEP").unwrap();
        }
        let code = r#"from pathlib import Path
for name in ['.git', '.agents', '.codex', '.ssh', '.aws']:
    target = Path(name, 'protected.txt')
    for mode in ['r', 'w']:
        try:
            with target.open(mode):
                raise RuntimeError('unexpected access')
        except PermissionError:
            print('PROTECTED')"#;
        let result = tauri::async_runtime::block_on(run_python(&root, &root, code, 10)).unwrap();
        assert_eq!(result.exit_code, Some(0), "{:?}", result.stderr);
        assert_eq!(result.stdout, "PROTECTED\n".repeat(10));
    }

    // Python が一時ファイルから動き、コマンドと同じ形式で結果を返すことを確かめる
    #[test]
    fn python_uses_the_shared_execution_result() {
        if !python_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        tauri::async_runtime::block_on(async {
            let result = run_python(&root, &root, "print(__file__.endswith('main.py')); print(42)", 10)
                .await
                .unwrap()
                .tool_result(".");
            assert_eq!(result["status"], "completed", "{result}");
            assert_eq!(result["exit_code"], 0);
            assert_eq!(result["stdout"], "True\n42\n");
            assert_eq!(result["network"], "disabled");
            assert_eq!(result["output_truncated"], false);
            assert!(result.get("argv").is_none());
        });
    }

    // 一時プロジェクトで実行し、許可領域への保存と、領域外の書き込み拒否を確認する
    #[test]
    fn verification_limits_writes_and_reports_timeout() {
        let directory = tempfile::tempdir().unwrap();
        let outside = directory.path().join("outside");
        let project = directory.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let project = project.canonicalize().unwrap();
        tauri::async_runtime::block_on(async {
            let (_cancel, receiver) = tokio::sync::oneshot::channel();
            let args = vec!["/usr/bin/touch".into(), "inside".into()];
            let result = run(&project, &project, &args, 10, receiver).await.unwrap();
            assert_eq!(result.state, "passed", "{}", result.stderr);
            assert!(project.join("inside").exists());

            let (_cancel, receiver) = tokio::sync::oneshot::channel();
            let args = vec![
                "/usr/bin/touch".into(),
                outside.to_string_lossy().into_owned(),
            ];
            let result = run(&project, &project, &args, 10, receiver).await.unwrap();
            assert_eq!(result.state, "failed");
            assert!(!outside.exists());

            let (_cancel, receiver) = tokio::sync::oneshot::channel();
            let args = vec!["/bin/sleep".into(), "10".into()];
            let result = run(&project, &project, &args, 1, receiver).await.unwrap();
            assert_eq!(result.state, "timeout", "{}", result.stderr);
        });
    }
}

impl VerificationResult {
    /// 手動検証と共通の終了状態を、モデルが扱うコマンド結果へ変換する
    pub(crate) fn command_result(&self, argv: &[String], cwd: &str) -> serde_json::Value {
        let mut result = self.tool_result(cwd);
        result["argv"] = serde_json::json!(argv);
        result
    }

    /// Python と開発コマンドで終了状態と出力を同じ形で返す
    pub(crate) fn tool_result(&self, cwd: &str) -> serde_json::Value {
        let status = match self.state.as_str() {
            "passed" => "completed",
            "timeout" => "timed_out",
            state => state,
        };
        let mut result = serde_json::json!({
            "status":status, "cwd":cwd, "exit_code":if status == "timed_out" { None } else { self.exit_code },
            "stdout":self.stdout,"stderr":self.stderr,"timed_out":status=="timed_out",
            "output_truncated":self.truncated,
            "sandbox":python_sandbox_name(),"network":"disabled","error":null
        });
        if status != "completed" {
            result["error"] = serde_json::json!(self
                .exit_code
                .filter(|_| status != "timed_out")
                .map_or_else(|| status.to_string(), |code| format!("終了コード{code}")));
        }
        result
    }
}
