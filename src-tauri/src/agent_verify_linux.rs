// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-11-30
// Linuxのbubblewrap隔離環境で承認済みPythonコードを実行する

use super::VerificationResult;
use std::{
    fs,
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{mpsc, OnceLock},
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

/// 中断や時間切れでbubblewrapとその配下のプロセスをまとめて終了する
struct ProcessGroup(Child);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        unsafe { kill(-(self.0.id() as i32), 9) };
        let _ = self.0.wait();
    }
}

/// 出力を読み続けながら表示に使う末尾16 KiBだけを保持する
fn capture_tail(mut stream: impl Read) -> (String, bool) {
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

/// PATH内の指定プログラムを絶対パスに解決する
fn find_program(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|directory| directory.join(name))
        .find(|path| path.is_file())
        .and_then(|path| fs::canonicalize(path).ok())
}

/// 読み取り専用で公開するシステム領域内のPythonだけを選ぶ
fn python_program() -> Option<PathBuf> {
    let directories = [
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/opt/python/bin",
        "/opt/conda/bin",
    ];
    let names = std::iter::once("python3".to_owned())
        .chain((10..=16).map(|minor| format!("python3.{minor}")));
    directories
        .iter()
        .flat_map(|directory| {
            names
                .clone()
                .map(move |name| Path::new(directory).join(name))
        })
        .filter(|path| path.is_file())
        .filter_map(|path| fs::canonicalize(path).ok())
        .find(|path| {
            ["/usr", "/bin", "/opt"]
                .iter()
                .any(|prefix| path.starts_with(prefix))
        })
}

/// bwrapがユーザー・ネットワーク名前空間を実際に作れることを初回だけ確認する
fn bubblewrap_usable() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let Some(bwrap) = find_program("bwrap") else {
            return false;
        };
        Command::new(bwrap)
            .args([
                "--die-with-parent",
                "--new-session",
                "--unshare-all",
                "--disable-userns",
                "--ro-bind",
                "/usr",
                "/usr",
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--",
                "/usr/bin/true",
            ])
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

/// Pythonとbubblewrapが揃ったLinux環境だけに実行ツールを提示する
pub fn python_available() -> bool {
    bubblewrap_usable() && python_program().is_some()
}

/// Pythonコードをプロジェクト内の作業場所でネットワークなしに実行する
pub async fn run_python(
    root: &Path,
    cwd: &Path,
    code: &str,
    seconds: u16,
) -> Result<VerificationResult, String> {
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let cwd = cwd.canonicalize().map_err(|error| error.to_string())?;
    let relative_cwd = cwd
        .strip_prefix(&root)
        .map_err(|_| "作業場所はプロジェクト内のフォルダーを指定してください")?;
    let bwrap = find_program("bwrap").ok_or("bubblewrap（bwrap）が見つかりません")?;
    if !bubblewrap_usable() {
        return Err("bubblewrapのユーザー名前空間を利用できません".into());
    }
    let python = python_program().ok_or("隔離環境から読み取れるPython 3が見つかりません")?;
    let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
    let scratch = scratch
        .path()
        .canonicalize()
        .map_err(|error| error.to_string())?;

    let mut command = Command::new(bwrap);
    command
        .args([
            "--die-with-parent",
            "--new-session",
            "--unshare-all",
            "--disable-userns",
            "--ro-bind",
            "/usr",
            "/usr",
        ])
        .arg("--dir")
        .arg("/etc");

    // Pythonと標準ツールは読み取り専用に公開し、ホームやその他のホスト領域は公開しない
    for (source, target) in [
        ("/bin", "/bin"),
        ("/sbin", "/sbin"),
        ("/lib", "/lib"),
        ("/lib64", "/lib64"),
        ("/opt", "/opt"),
    ] {
        if Path::new(source).exists() {
            command.args(["--ro-bind", source, target]);
        }
    }
    for source in ["/etc/ld.so.cache", "/etc/localtime"] {
        if Path::new(source).is_file() {
            command.args(["--ro-bind", source, source]);
        }
    }

    command
        .args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"])
        .args(["--dir", "/tmp/home"])
        .args(["--bind"])
        .arg(&scratch)
        .args(["/tmp/mokuji-job", "--dir", "/workspace", "--bind"])
        .arg(&root)
        .arg("/workspace");

    // 誤操作やモデルの指示でGit・秘密設定領域を変更しないよう、sandbox内では空領域に置き換える
    for protected in [".git", ".codex", ".agents", ".aws"] {
        if fs::symlink_metadata(root.join(protected)).is_ok() {
            command
                .args(["--tmpfs"])
                .arg(format!("/workspace/{protected}"));
        }
    }
    let sandbox_cwd = if relative_cwd.as_os_str().is_empty() {
        "/workspace".to_owned()
    } else {
        format!("/workspace/{}", relative_cwd.to_string_lossy())
    };
    command
        .arg("--chdir")
        .arg(&sandbox_cwd)
        .arg("--clearenv")
        .args([
            "--setenv",
            "PATH",
            "/usr/local/bin:/usr/bin:/bin:/opt/python/bin:/opt/conda/bin",
            "--setenv",
            "HOME",
            "/tmp/home",
            "--setenv",
            "TMPDIR",
            "/tmp/mokuji-job",
            "--setenv",
            "PYTHONDONTWRITEBYTECODE",
            "1",
            "--setenv",
            "PYTHONNOUSERSITE",
            "1",
            "--",
        ])
        .arg(python)
        .args(["-I", "-B", "-"])
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);

    let child = command.spawn().map_err(|error| {
        format!("bubblewrapを起動できません。ユーザー名前空間が利用可能か確認してください: {error}")
    })?;
    let mut child = ProcessGroup(child);
    let mut stdin = child
        .0
        .stdin
        .take()
        .ok_or("Pythonの標準入力を準備できません")?;
    stdin
        .write_all(code.as_bytes())
        .map_err(|error| format!("Pythonコードを渡せません: {error}"))?;
    drop(stdin);

    let stdout = child.0.stdout.take().ok_or("標準出力を取得できません")?;
    let stderr = child.0.stderr.take().ok_or("標準エラーを取得できません")?;
    let (stdout_tx, stdout_rx) = mpsc::sync_channel(1);
    let (stderr_tx, stderr_rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = stdout_tx.send(capture_tail(stdout));
    });
    std::thread::spawn(move || {
        let _ = stderr_tx.send(capture_tail(stderr));
    });

    let deadline = Instant::now() + Duration::from_secs(u64::from(seconds));
    let (state, exit_code) = loop {
        if let Some(status) = child.0.try_wait().map_err(|error| error.to_string())? {
            break (
                if status.success() { "passed" } else { "failed" }.to_owned(),
                status.code(),
            );
        }
        if Instant::now() >= deadline {
            break ("timeout".to_owned(), None);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    drop(child);
    let (stdout, out_cut) = stdout_rx.recv_timeout(Duration::from_millis(500))
        .unwrap_or_else(|_| ("（標準出力の取得を終了しました）".into(), true));
    let (stderr, err_cut) = stderr_rx.recv_timeout(Duration::from_millis(500))
        .unwrap_or_else(|_| ("（標準エラーの取得を終了しました）".into(), true));
    Ok(VerificationResult { state, exit_code, stdout, stderr, truncated: out_cut || err_cut })
}
