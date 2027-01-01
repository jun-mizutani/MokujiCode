// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-11-30
// Windows Sandbox内で承認済みPythonコードを実行し、共有領域から結果を受け取る

use super::VerificationResult;
use serde::Serialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::{Duration, Instant},
};

const PYTHON_GUEST: &str = r"C:\MokujiSandbox\python";
const PROJECT_GUEST: &str = r"C:\MokujiSandbox\project";
const JOB_GUEST: &str = r"C:\MokujiSandbox\job";

#[derive(Clone)]
struct PythonInstallation {
    host_prefix: PathBuf,
}

#[derive(Serialize)]
struct PythonJob {
    executable: String,
    source: String,
    working_directory: String,
    result: String,
    timeout_seconds: u16,
}

/// Windows PATHから候補の実行ファイルを選び、通常のPython配布先を優先する
fn python_candidate() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = env::var_os("PATH") {
        env::split_paths(&path)
            .flat_map(|directory| [directory.join("python.exe"), directory.join("python3.exe")])
            .for_each(|path| candidates.push(path));
    }
    for variable in ["LOCALAPPDATA", "ProgramFiles"] {
        let Some(parent) = env::var_os(variable).map(PathBuf::from) else {
            continue;
        };
        let install_root = if variable == "LOCALAPPDATA" {
            parent.join("Programs").join("Python")
        } else {
            parent
        };
        if let Ok(entries) = fs::read_dir(install_root) {
            candidates.extend(
                entries
                    .flatten()
                    .map(|entry| entry.path().join("python.exe")),
            );
        }
    }
    candidates
        .into_iter()
        .filter(|path| path.is_file())
        .filter(|path| {
            !path
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains("\\windowsapps\\")
                && path
                    .parent()
                    .is_some_and(|folder| folder.join("Lib").is_dir())
        })
        .find_map(|path| fs::canonicalize(path).ok())
}

/// Windows SandboxのOS提供CLIだけをPATHから選ぶ
fn sandbox_cli() -> Option<PathBuf> {
    let system = env::var_os("SystemRoot")?;
    let trusted = [
        PathBuf::from(&system).join("System32").join("wsb.exe"),
        env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("Microsoft")
            .join("WindowsApps")
            .join("wsb.exe"),
    ];
    trusted
        .into_iter()
        .find(|path| path.is_file())
        .and_then(|path| fs::canonicalize(path).ok())
}

/// 隔離内から読み込める標準Pythonの実体を一度だけ確認する
fn python_installation() -> Option<PythonInstallation> {
    static PYTHON: OnceLock<Option<PythonInstallation>> = OnceLock::new();
    PYTHON
        .get_or_init(|| {
            let executable = python_candidate()?;
            let host_prefix = executable.parent()?.to_path_buf();
            Some(PythonInstallation { host_prefix })
        })
        .clone()
}

/// Windows Sandboxが利用可能かCLIの一覧操作で確認する
fn sandbox_usable() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let Some(cli) = sandbox_cli() else {
            return false;
        };
        Command::new(cli)
            .arg("list")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

/// Windows Sandbox CLIとホストPythonが利用できる場合だけ実行ツールを提示する
pub fn python_available() -> bool {
    sandbox_usable() && python_installation().is_some()
}

/// XML設定へ埋め込むホストパスを安全にエスケープする
fn xml_escape(path: &Path) -> Result<String, String> {
    let value = path.to_str().ok_or("Windowsパスを文字列にできません")?;
    let value = if let Some(unc) = value.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        value.strip_prefix(r"\\?\").unwrap_or(value).to_owned()
    };
    if value.chars().any(char::is_control) {
        return Err("Windowsパスに制御文字があります".into());
    }
    Ok(value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;"))
}

/// 作業完了後や中断時に、該当するWindows Sandboxを閉じる
struct SandboxGuard {
    cli: PathBuf,
    id: String,
}

impl SandboxGuard {
    fn stop(&self) {
        let _ = Command::new(&self.cli)
            .args(["stop", "--id", &self.id])
            .output();
    }
}

impl Drop for SandboxGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

/// PythonコードをWindows Sandboxで実行し、制限付きの結果だけをホストへ戻す
pub async fn run_python(
    root: &Path,
    cwd: &Path,
    code: &str,
    timeout_seconds: u16,
) -> Result<VerificationResult, String> {
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let cwd = cwd.canonicalize().map_err(|error| error.to_string())?;
    let relative_cwd = cwd
        .strip_prefix(&root)
        .map_err(|_| "作業場所はプロジェクト内のフォルダーを指定してください")?;
    let installation = python_installation().ok_or("隔離内から使えるPython 3を確認できません")?;
    let cli = sandbox_cli().ok_or("Windows Sandbox CLI（wsb.exe）が見つかりません")?;
    let job = tempfile::tempdir().map_err(|error| error.to_string())?;
    let job = job
        .path()
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let source_path = job.join("source.py");
    let config_path = job.join("job.json");
    let result_path = job.join("result.json");
    fs::write(&source_path, code.as_bytes()).map_err(|error| error.to_string())?;

    let guest_python = format!(r"{PYTHON_GUEST}\python.exe");
    let guest_source = format!(r"{JOB_GUEST}\source.py");
    let guest_result = format!(r"{JOB_GUEST}\result.json");
    let guest_cwd = if relative_cwd.as_os_str().is_empty() {
        PROJECT_GUEST.to_owned()
    } else {
        format!(
            r"{PROJECT_GUEST}\{}",
            relative_cwd.to_string_lossy().replace('/', "\\")
        )
    };
    let job_config = PythonJob {
        executable: guest_python.clone(),
        source: guest_source,
        working_directory: guest_cwd,
        result: guest_result,
        timeout_seconds,
    };
    fs::write(
        &config_path,
        serde_json::to_vec(&job_config).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;

    // Python実行の標準出力を末尾16 KiBに抑え、結果を共有一時フォルダーへ返す
    let runner = r#"import json, os, subprocess, threading
cfg = json.load(open(r'C:\MokujiSandbox\job\job.json', encoding='utf-8'))
def tail(stream):
    data = bytearray()
    truncated = False
    while True:
        chunk = stream.read(4096)
        if not chunk:
            break
        data.extend(chunk)
        if len(data) > 16384:
            del data[:-16384]
            truncated = True
    return bytes(data).decode('utf-8', errors='replace'), truncated
env = {
    'SystemRoot': os.environ.get('SystemRoot', r'C:\Windows'),
    'WINDIR': os.environ.get('WINDIR', r'C:\Windows'),
    'PATH': r'C:\Windows\System32;C:\MokujiSandbox\python',
    'HOME': r'C:\MokujiSandbox\job',
    'USERPROFILE': r'C:\MokujiSandbox\job',
    'TEMP': r'C:\MokujiSandbox\job',
    'TMP': r'C:\MokujiSandbox\job',
    'PYTHONDONTWRITEBYTECODE': '1',
    'PYTHONNOUSERSITE': '1',
}
proc = subprocess.Popen([cfg['executable'], '-I', '-B', cfg['source']], cwd=cfg['working_directory'],
                        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                        env=env, creationflags=subprocess.CREATE_NEW_PROCESS_GROUP)
out, err = [], []
t1 = threading.Thread(target=lambda: out.append(tail(proc.stdout)), daemon=True)
t2 = threading.Thread(target=lambda: err.append(tail(proc.stderr)), daemon=True)
t1.start(); t2.start()
try:
    proc.wait(timeout=cfg['timeout_seconds'])
    state = 'passed' if proc.returncode == 0 else 'failed'
except subprocess.TimeoutExpired:
    subprocess.run(['taskkill', '/PID', str(proc.pid), '/T', '/F'], stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, check=False)
    proc.kill(); proc.wait(); state = 'timeout'
t1.join(2); t2.join(2)
result = {'state': state, 'exit_code': proc.returncode, 'stdout': out[0][0] if out else '',
          'stderr': err[0][0] if err else '',
          'truncated': not out or not err or out[0][1] or err[0][1]}
tmp = cfg['result'] + '.tmp'
with open(tmp, 'w', encoding='utf-8') as f:
    json.dump(result, f, ensure_ascii=False)
os.replace(tmp, cfg['result'])
"#;
    fs::write(job.join("runner.py"), runner).map_err(|error| error.to_string())?;
    fs::write(
        job.join("launch.cmd"),
        format!("@echo off\r\n\"{guest_python}\" -I -B \"{JOB_GUEST}\\runner.py\"\r\n"),
    )
    .map_err(|error| error.to_string())?;

    let project_host = xml_escape(&root)?;
    let python_host = xml_escape(&installation.host_prefix)?;
    let job_host = xml_escape(&job)?;
    let config = format!(
        "<Configuration><Networking>Disabled</Networking><MemoryInMB>2048</MemoryInMB><AudioInput>Disabled</AudioInput><VideoInput>Disabled</VideoInput><ClipboardRedirection>Disabled</ClipboardRedirection><PrinterRedirection>Disabled</PrinterRedirection><MappedFolders><MappedFolder><HostFolder>{project_host}</HostFolder><SandboxFolder>{PROJECT_GUEST}</SandboxFolder><ReadOnly>false</ReadOnly></MappedFolder><MappedFolder><HostFolder>{python_host}</HostFolder><SandboxFolder>{PYTHON_GUEST}</SandboxFolder><ReadOnly>true</ReadOnly></MappedFolder><MappedFolder><HostFolder>{job_host}</HostFolder><SandboxFolder>{JOB_GUEST}</SandboxFolder><ReadOnly>false</ReadOnly></MappedFolder></MappedFolders><LogonCommand><Command>C:\\Windows\\System32\\cmd.exe /d /c {JOB_GUEST}\\launch.cmd</Command></LogonCommand></Configuration>"
    );
    let id = uuid::Uuid::new_v4().to_string();
    let started = Command::new(&cli)
        .args(["start", "--id", &id, "--config", &config])
        .output()
        .map_err(|error| format!("Windows Sandboxを起動できません: {error}"))?;
    if !started.status.success() {
        let details = String::from_utf8_lossy(&started.stderr);
        return Err(format!("Windows Sandboxを起動できません: {details}"));
    }
    let sandbox = SandboxGuard { cli, id };

    // Sandboxの起動時間を見込み、実行上限に余裕を加えて結果ファイルを待つ
    let deadline = Instant::now() + Duration::from_secs(u64::from(timeout_seconds) + 120);
    let mut result = None;
    while Instant::now() < deadline {
        if result_path.is_file() {
            let bytes = fs::read(&result_path).map_err(|error| error.to_string())?;
            result = Some(
                serde_json::from_slice::<VerificationResult>(&bytes)
                    .map_err(|error| format!("Python実行結果を読めません: {error}"))?,
            );
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    result.ok_or_else(|| {
        "Windows Sandboxから実行結果が届きませんでした。Windows Sandboxの機能とPythonの共有先を確認してください".into()
    })
}
