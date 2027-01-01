// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-11-30
// 選択したllama-serverの起動・停止、準備確認、末尾ログを管理する

use crate::agent_profiles::{selected_profile, Profile};
use serde::Serialize;
use std::{
    collections::VecDeque,
    io::Read,
    net::TcpListener,
    process::{Child, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use tauri::Manager;

const LOG_BYTES: usize = 16 * 1024;
#[derive(Default)]
struct LogBuffer {
    bytes: VecDeque<u8>,
    received: u64,
}
type Log = Arc<Mutex<LogBuffer>>;

/// 生成前の位置を保存し、過去の要求のログを混ぜない
pub(crate) fn log_cursor(app: &tauri::AppHandle) -> Option<(u64, u64)> {
    let manager = app.try_state::<ServerManager>()?;
    let server = manager.0.lock().ok()?;
    server.child.as_ref()?;
    let offset = server.log.lock().ok()?.received;
    Some((server.generation, offset))
}

/// ログには利用者の入力も現れるため、スロットの数値と既知のイベントだけを取り出す
pub(crate) fn cache_events(
    app: &tauri::AppHandle,
    cursor: Option<(u64, u64)>,
) -> Option<serde_json::Value> {
    use serde_json::json;
    let (generation, offset) = cursor?;
    let manager = app.try_state::<ServerManager>()?;
    let server = manager.0.lock().ok()?;
    if generation != server.generation {
        return Some(json!({"server_restarted":true}));
    }
    let log = server.log.lock().ok()?;
    let length = log.received.saturating_sub(offset) as usize;
    let bytes: Vec<u8> = log
        .bytes
        .iter()
        .skip(log.bytes.len().saturating_sub(length))
        .copied()
        .collect();
    let truncated = length > log.bytes.len();
    drop(log);
    drop(server);
    Some(parse_cache_events(&bytes, generation, truncated))
}

fn parse_cache_events(bytes: &[u8], generation: u64, truncated: bool) -> serde_json::Value {
    use serde_json::json;
    let mut events = Vec::new();
    for line in String::from_utf8_lossy(bytes).lines() {
        let kind = [
            "forced full prompt re-processing",
            "cache miss",
            "cache hit",
            "cache reuse",
            "kv cache rm",
            "prompt processing progress",
            "new prompt",
            "prompt done",
            "context shift",
            "clearing cache",
            "failed to find a cache slot",
            "restored context checkpoint",
            "low similarity",
        ]
        .into_iter()
        .find(|key| line.contains(key));
        let Some(kind) = kind else { continue };
        let mut event = json!({"event":kind});
        for key in [
            "id ",
            "task ",
            "n_past = ",
            "n_tokens = ",
            "n_prompt_tokens = ",
            "n_cached = ",
        ] {
            if let Some((_, suffix)) = line.split_once(key) {
                let digits: String = suffix
                    .trim_start()
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                if let Ok(number) = digits.parse::<u64>() {
                    event[key.trim_end_matches(" = ").trim_end()] = json!(number);
                }
            }
        }
        if events.last() != Some(&event) && events.len() < 16 {
            events.push(event);
        }
    }
    json!({"generation":generation,"tail_truncated":truncated,"events":events})
}

#[derive(Default)]
pub struct ServerManager(Mutex<Server>);

#[derive(Default)]
struct Server {
    child: Option<Child>,
    health: Option<reqwest::Url>,
    profile: Option<Profile>,
    log: Log,
    error: Option<String>,
    generation: u64,
}

#[derive(Serialize)]
pub struct ServerStatus {
    state: &'static str,
    model: Option<String>,
    endpoint: Option<String>,
    error: Option<String>,
}

/// 標準出力と標準エラーを排出しながら、ウィンドウへ返す末尾だけを保持する
fn capture(mut stream: impl Read + Send + 'static, log: Log) {
    std::thread::spawn(move || {
        let mut bytes = [0; 4096];
        while let Ok(count @ 1..) = stream.read(&mut bytes) {
            let Ok(mut tail) = log.lock() else { break };
            tail.received += count as u64;
            tail.bytes.extend(&bytes[..count]);
            let excess = tail.bytes.len().saturating_sub(LOG_BYTES);
            tail.bytes.drain(..excess);
        }
    });
}

impl Server {
    /// 終了した子プロセスを回収し、終了理由を表示へ渡す
    fn reap(&mut self) -> Result<(), String> {
        if let Some(child) = &mut self.child {
            if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
                self.child = None;
                self.error = Some(format!("llama-server が終了しました（{status}）"));
            }
        }
        Ok(())
    }

    /// アプリ自身が起動したプロセスを停止し、子プロセスを回収する
    fn stop(&mut self) -> Result<(), String> {
        self.reap()?;
        if let Some(child) = &mut self.child {
            if let Err(error) = child.kill() {
                if child
                    .try_wait()
                    .map_err(|error| error.to_string())?
                    .is_none()
                {
                    return Err(error.to_string());
                }
            }
            child.wait().map_err(|error| error.to_string())?;
        }
        self.child = None;
        self.profile = None;
        self.health = None;
        self.error = None;
        Ok(())
    }
}

impl ServerManager {
    /// 保存済みの選択枠を起動し、ログと準備確認をこのプロセスに結び付ける
    fn start(&self, profile: Profile) -> Result<(), String> {
        if !profile.can_start_managed_server() {
            return Err(
                "MokujiCodeからの起動にはHTTPのlocalhostまたはループバックIPを指定してください"
                    .into(),
            );
        }
        let mut server = self.0.lock().map_err(|error| error.to_string())?;
        server.reap()?;
        if server.child.is_some() {
            return Err("llama-server は起動済みです".into());
        }
        let endpoint = profile.chat_url()?;
        let addresses = endpoint
            .socket_addrs(|| None)
            .map_err(|error| error.to_string())?;
        let listener = TcpListener::bind(addresses.as_slice())
            .map_err(|error| format!("接続先のポートを使えません: {error}"))?;
        let mut command = profile.launch_command()?;
        drop(listener);
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("llama-serverを起動できません: {error}"))?;
        server.log = Log::default();
        if let Some(stdout) = child.stdout.take() {
            capture(stdout, server.log.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            capture(stderr, server.log.clone());
        }
        server.health = Some(endpoint.join("/health").expect("absolute health path"));
        server.child = Some(child);
        server.profile = Some(profile);
        server.error = None;
        server.generation += 1;
        Ok(())
    }

    /// 保存済みの変更から独立して、稼働中のサーバーの接続先・別名・予算を返す
    fn running_profile(&self) -> Result<Option<Profile>, String> {
        let mut server = self.0.lock().map_err(|error| error.to_string())?;
        server.reap()?;
        Ok(server.profile.clone().filter(|_| server.child.is_some()))
    }

    /// モデル選択を変更できる停止状態か、終了済みの子プロセスも回収して確認する
    pub(crate) fn is_running(&self) -> Result<bool, String> {
        Ok(self.running_profile()?.is_some())
    }

    /// 選択枠が自動起動を有効にしているときだけ、アプリ起動時にサーバーを開始する
    pub fn start_automatically(&self, app: &tauri::AppHandle) {
        if let Ok(profile) = selected_profile(app) {
            if profile.auto_start() {
                if let Err(error) = self.start(profile) {
                    if let Ok(mut server) = self.0.lock() {
                        server.error = Some(error);
                    }
                }
            }
        }
    }

    /// アプリ終了後にサーバーを残さないようにする
    pub fn shutdown(&self) {
        if let Ok(mut server) = self.0.lock() {
            let _ = server.stop();
        }
    }
}

/// 管理中のプロセスへは起動時の設定を使い、停止後は保存済みの選択枠へ戻す
pub(crate) fn request_profile(app: &tauri::AppHandle) -> Result<Profile, String> {
    let manager = app.state::<ServerManager>();
    if let Some(profile) = manager.running_profile()? {
        Ok(profile)
    } else {
        selected_profile(app)
    }
}

/// 左パネルの起動操作から、永続化された選択枠を開始する
#[tauri::command]
pub fn agent_server_start(
    app: tauri::AppHandle,
    manager: tauri::State<'_, ServerManager>,
) -> Result<(), String> {
    manager.start(selected_profile(&app)?)
}

/// 外部で起動したサーバーではなく、アプリが所有する子プロセスを停止する
#[tauri::command]
pub fn agent_server_stop(manager: tauri::State<'_, ServerManager>) -> Result<(), String> {
    manager.0.lock().map_err(|error| error.to_string())?.stop()
}

/// HTTPの準備確認を行い、途中で別のプロセスに切り替わった応答を採用しない
#[tauri::command]
pub async fn agent_server_status(
    manager: tauri::State<'_, ServerManager>,
) -> Result<ServerStatus, String> {
    let (health, generation) = {
        let mut server = manager.0.lock().map_err(|error| error.to_string())?;
        server.reap()?;
        (
            server.health.clone().filter(|_| server.child.is_some()),
            server.generation,
        )
    };
    let mut ready = false;
    if let Some(url) = health {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_millis(800))
            .build()
            .map_err(|error| error.to_string())?;
        ready = client
            .get(url)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success());
    }
    let mut server = manager.0.lock().map_err(|error| error.to_string())?;
    server.reap()?;
    let state = if server.child.is_some() {
        if ready && server.generation == generation {
            "ready"
        } else {
            "loading"
        }
    } else if server.error.is_some() {
        "failed"
    } else {
        "stopped"
    };
    Ok(ServerStatus {
        state,
        model: server.profile.as_ref().map(|profile| profile.model.clone()),
        endpoint: server
            .health
            .as_ref()
            .map(|url| url.origin().ascii_serialization()),
        error: server.error.clone(),
    })
}

/// ログを開いた間だけ、メモリに保持した末尾を画面へ返す
#[tauri::command]
pub fn agent_server_log(manager: tauri::State<'_, ServerManager>) -> Result<String, String> {
    let server = manager.0.lock().map_err(|error| error.to_string())?;
    let tail = server.log.lock().map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&tail.bytes.iter().copied().collect::<Vec<_>>()).into_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn cache_diagnostics_keep_only_event_and_numbers() {
        let log = b"slot update_slots: id  2 | task 123 | new prompt, n_past = 0, n_tokens = 157
secret text
";
        let report = parse_cache_events(log, 3, false);
        assert_eq!(report["events"][0]["id"], 2);
        assert_eq!(report["events"][0]["task"], 123);
        assert_eq!(report["events"][0]["n_past"], 0);
        assert!(!report.to_string().contains("secret"));
    }

    // 本物のGGUFを読み込まず、指定した実行ファイルの起動と停止を確かめる
    #[test]
    fn starts_and_stops_an_owned_process() {
        let folder = tempfile::tempdir().unwrap();
        let executable = folder.path().join("fake llama-server");
        fs::write(&executable, "#!/bin/sh\nexec /bin/sleep 20\n").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(folder.path().join("model file.gguf"), b"test model").unwrap();
        let available = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}", available.local_addr().unwrap());
        drop(available);
        let profile = serde_json::from_value(serde_json::json!({
            "name":"test","model":"running-alias","endpoint":endpoint,
            "context_length":32768,"parallel_slots":1,"output_limit":8192,
            "launch":{"working_directory":folder.path(),"executable_path":"fake llama-server",
                      "model_path":"model file.gguf","multimodal":false}
        }))
        .unwrap();
        let manager = ServerManager::default();
        manager.start(profile).unwrap();
        assert_eq!(
            manager.running_profile().unwrap().unwrap().model,
            "running-alias"
        );
        manager.shutdown();
        assert!(manager.running_profile().unwrap().is_none());
        let server = manager.0.lock().unwrap();
        assert!(server.profile.is_none());
        assert!(server.health.is_none());
    }
}
