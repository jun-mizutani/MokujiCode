// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-01
// llama-serverの接続先・起動設定・生成条件をモデルの登録枠ごとに保存する

use crate::agent_changes::write_atomic;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
};
use tauri::Manager;

const DEFAULT_OUTPUT_TOKENS: u32 = 24 * 1024;
const DEFAULT_THINKING_TOKENS: i32 = 8 * 1024;
const SLOTS: usize = 8;
const MAX_SETTINGS_BYTES: u64 = 512 * 1024;
static PROFILE_WRITES: Mutex<()> = Mutex::new(());

#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    name: String,
    endpoint: String,
    pub model: String,
    context_length: u32,
    parallel_slots: u32,
    output_limit: u32,
    #[serde(default)]
    launch: LaunchOptions,
}

/// サーバーの起動条件を登録枠に保存する。既存の接続専用プロファイルには既定値を補う
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct LaunchOptions {
    working_directory: String,
    executable_path: String,
    model_path: String,
    mmproj_path: String,
    multimodal: bool,
    image_checkpoint: String,
    reasoning_enabled: bool,
    reasoning_budget: i32,
    temperature: f64,
    top_k: u32,
    top_p: f64,
    min_p: f64,
    cache_type_k: String,
    cache_type_v: String,
    jinja: bool,
    auto_start: bool,
    extra_args: Vec<String>,
    custom_command_enabled: bool,
    custom_command: Vec<String>,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            working_directory: String::new(),
            executable_path: String::new(),
            model_path: String::new(),
            mmproj_path: String::new(),
            multimodal: true,
            image_checkpoint: String::new(),
            reasoning_enabled: false,
            reasoning_budget: DEFAULT_THINKING_TOKENS,
            temperature: 0.6,
            top_k: 20,
            top_p: 0.95,
            min_p: 0.0,
            cache_type_k: "q8_0".into(),
            cache_type_v: "q8_0".into(),
            jinja: true,
            auto_start: false,
            extra_args: Vec::new(),
            custom_command_enabled: false,
            custom_command: Vec::new(),
        }
    }
}

impl LaunchOptions {
    /// パスは外部サーバーを利用する場合に備えて空欄を許し、保存する数値と引数の範囲を確認する
    fn validate(&self) -> Result<(), String> {
        let fields = [
            &self.working_directory,
            &self.executable_path,
            &self.model_path,
            &self.mmproj_path,
            &self.image_checkpoint,
            &self.cache_type_k,
            &self.cache_type_v,
        ];
        if fields
            .into_iter()
            .any(|value| value.len() > 4096 || value.contains('\0'))
            || self.cache_type_k.trim().is_empty()
            || self.cache_type_v.trim().is_empty()
            || self.reasoning_budget < -1
            || !self.temperature.is_finite()
            || self.temperature < 0.0
            || !(0.0..=1.0).contains(&self.top_p)
            || !(0.0..=1.0).contains(&self.min_p)
            || self.custom_command.len() > 256
            || self
                .custom_command
                .iter()
                .any(|arg| arg.len() > 16384 || arg.contains(['\0', '\n', '\r']))
            || (self.custom_command_enabled
                && self
                    .custom_command
                    .first()
                    .is_none_or(|arg| arg.trim().is_empty()))
            || self.extra_args.len() > 128
            || self
                .extra_args
                .iter()
                .any(|arg| arg.len() > 1024 || arg.contains(['\0', '\n', '\r']))
        {
            return Err("パス、生成パラメータ、KVキャッシュ型、追加引数を確認してください".into());
        }
        Ok(())
    }
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "ローカルモデル".into(),
            endpoint: "http://127.0.0.1:8080".into(),
            model: "local-coder".into(),
            context_length: 128 * 1024,
            parallel_slots: 1,
            output_limit: DEFAULT_OUTPUT_TOKENS,
            launch: LaunchOptions::default(),
        }
    }
}

impl Profile {
    pub(crate) fn review_sampling(&self) -> serde_json::Value {
        serde_json::json!({"temperature":self.launch.temperature,"top_p":self.launch.top_p,"top_k":self.launch.top_k,"min_p":self.launch.min_p})
    }
    /// HTTPまたはHTTPSの接続先を検証し、会話APIのURLを組み立てる
    pub fn chat_url(&self) -> Result<reqwest::Url, String> {
        let url = reqwest::Url::parse(&self.endpoint).map_err(|e| e.to_string())?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(
                "http://host:8080 または https://host:8080 の形式で接続先を指定してください".into(),
            );
        }
        url.join("/v1/chat/completions").map_err(|e| e.to_string())
    }

    /// HTTPのlocalhostまたはループバックIPを、アプリから起動できる接続先として判定する
    pub(crate) fn can_start_managed_server(&self) -> bool {
        let Ok(url) = self.chat_url() else {
            return false;
        };
        if url.scheme() != "http" {
            return false;
        }
        let Some(host) = url.host_str() else {
            return false;
        };
        let host = host.trim_matches(['[', ']']).trim_end_matches('.');
        host.parse::<std::net::IpAddr>()
            .map(|address| address.is_loopback())
            .unwrap_or_else(|_| {
                host.eq_ignore_ascii_case("localhost")
                    || host.to_ascii_lowercase().ends_with(".localhost")
            })
    }

    /// 選択枠の起動時設定を、シェルを介さず実行するコマンドに変換する
    pub(crate) fn launch_command(&self) -> Result<Command, String> {
        if !self.can_start_managed_server() {
            return Err(
                "MokujiCodeから起動する接続先にはHTTPのlocalhostまたはループバックIPを指定してください".into(),
            );
        }
        let url = self.chat_url()?;
        let launch = &self.launch;
        let cwd = if launch.working_directory.is_empty() {
            std::env::current_dir().map_err(|error| error.to_string())?
        } else {
            fs::canonicalize(&launch.working_directory)
                .map_err(|error| format!("作業フォルダー: {error}"))?
        };
        let file = |value: &str, label: &str| -> Result<PathBuf, String> {
            if value.trim().is_empty() {
                return Err(format!("{label}のファイルを選択してください"));
            }
            let path =
                fs::canonicalize(cwd.join(value)).map_err(|error| format!("{label}: {error}"))?;
            if !path.is_file() {
                return Err(format!("{label}にファイルを指定してください"));
            }
            Ok(path)
        };
        // 完全指定では先頭行を実行ファイル、残りを引数としてそのまま渡す
        if launch.custom_command_enabled {
            let (program, args) = launch
                .custom_command
                .split_first()
                .ok_or("カスタムコマンドを入力してください")?;
            let program_path = Path::new(program);
            let executable = if program_path.is_absolute()
                || program_path.components().count() > 1
                || program.starts_with('.')
            {
                file(program, "実行ファイル")?
            } else {
                program_path.to_path_buf()
            };
            let mut command = Command::new(executable);
            command.current_dir(cwd).args(args);
            return Ok(command);
        }
        let executable = file(&launch.executable_path, "llama-server")?;
        let model = file(&launch.model_path, "モデル")?;
        let host = url
            .host_str()
            .unwrap_or("127.0.0.1")
            .trim_matches(['[', ']']);
        let port = url
            .port_or_known_default()
            .ok_or("接続ポートがありません")?;
        let mut command = Command::new(executable);
        command.current_dir(cwd.clone()).arg("-m").arg(model).args([
            "-c",
            &self.context_length.to_string(),
            "-np",
            &self.parallel_slots.to_string(),
            "--host",
            host,
            "--port",
            &port.to_string(),
            "--alias",
            &self.model,
        ]);
        if launch.multimodal && !launch.mmproj_path.is_empty() {
            command
                .arg("--mmproj")
                .arg(file(&launch.mmproj_path, "画像プロジェクター")?);
        }
        command
            .arg(if launch.jinja {
                "--jinja"
            } else {
                "--no-jinja"
            })
            .args([
                "--temp",
                &launch.temperature.to_string(),
                "--top-k",
                &launch.top_k.to_string(),
                "--top-p",
                &launch.top_p.to_string(),
                "--min-p",
                &launch.min_p.to_string(),
                "--cache-type-k",
                &launch.cache_type_k,
                "--cache-type-v",
                &launch.cache_type_v,
            ]);
        if launch.reasoning_enabled {
            command.args(["--reasoning-budget", &launch.reasoning_budget.to_string()]);
        }
        for arg in &launch.extra_args {
            let option = arg.split('=').next().unwrap_or_default();
            if matches!(
                option,
                "--host"
                    | "--port"
                    | "--alias"
                    | "-m"
                    | "--model"
                    | "-c"
                    | "--ctx-size"
                    | "-np"
                    | "--parallel"
                    | "--mmproj"
                    | "-mm"
                    | "--mmproj-url"
                    | "-mmu"
                    | "--reasoning-budget"
            ) {
                return Err(format!("専用欄で指定する起動引数です: {option}"));
            }
        }
        command.args(&launch.extra_args);
        if !launch.multimodal {
            command.arg("--no-mmproj");
        }
        Ok(command)
    }

    /// アプリ起動時に選択枠を起動する設定を返す
    pub(crate) fn auto_start(&self) -> bool {
        self.launch.auto_start && self.can_start_managed_server()
    }

    /// 1スロットのコンテキスト長と設定値から、出力枠と入力上限を求める
    pub fn token_budget(&self) -> Result<(u32, u32), String> {
        if self.parallel_slots == 0
            || self.context_length < 256
            || !(128..=65_536).contains(&self.output_limit)
        {
            return Err("コンテキスト長、並列数、回答出力上限を確認してください".into());
        }
        let window = self.context_length / self.parallel_slots;
        let output = self.output_limit.min((window / 4).max(128));
        let margin = (window / 16).clamp(64, 256);
        if window <= output + margin {
            return Err("コンテキストに入力と回答の余裕を確保してください".into());
        }
        Ok((output, window - output - margin))
    }

    /// 要約の出力枠を、設定値、16,384トークン、1スロットの8分の1を基に求める
    pub fn summary_tokens(&self) -> u32 {
        self.output_limit
            .min(16_384)
            .min(((self.context_length / self.parallel_slots) / 8).max(128))
    }

    /// 登録するモデル名と生成条件を検査する
    fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty()
            || self.name.len() > 128
            || self.model.trim().is_empty()
            || self.model.len() > 256
            || self.model.contains('\0')
            || self.endpoint.len() > 512
        {
            return Err("登録名、モデル名、接続先を確認してください".into());
        }
        self.chat_url()?;
        self.token_budget()?;
        self.launch.validate()?;
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
pub struct Profiles {
    profiles: [Option<Profile>; SLOTS],
    selected: usize,
}

impl Default for Profiles {
    fn default() -> Self {
        let mut profiles = std::array::from_fn(|_| None);
        profiles[0] = Some(Profile::default());
        Self {
            profiles,
            selected: 0,
        }
    }
}

/// OSごとのアプリデータに、対話履歴とは別の設定ファイルを置く
fn settings_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("server-profiles.json"))
        .map_err(|e| e.to_string())
}

/// 既存の登録枠を読み、初回だけ既定値を返す
#[tauri::command]
pub fn agent_profiles(app: tauri::AppHandle) -> Result<Profiles, String> {
    load(&app)
}

/// ネイティブのAIメニューに表示する登録名と現在選択中の枠を返す
pub fn menu_entries(app: &tauri::AppHandle) -> Result<Vec<(usize, String, bool)>, String> {
    let settings = load(app)?;
    Ok(settings
        .profiles
        .iter()
        .enumerate()
        .filter_map(|(slot, profile)| {
            profile
                .as_ref()
                .map(|profile| (slot, profile.name.clone(), slot == settings.selected))
        })
        .collect())
}

fn load(app: &tauri::AppHandle) -> Result<Profiles, String> {
    load_from_path(&settings_path(app)?)
}

/// 同じ保存形式から全登録枠と選択枠を読み戻す
fn load_from_path(path: &Path) -> Result<Profiles, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Profiles::default())
        }
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return Err("サーバー設定が大きすぎます".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("サーバー設定を読み込めません: {e}"))
}

/// 次の送信が使う登録枠を読み、実行中の要求とは別に保持する
pub fn selected_profile(app: &tauri::AppHandle) -> Result<Profile, String> {
    let mut settings = load(app)?;
    let profile = settings
        .profiles
        .get_mut(settings.selected)
        .and_then(Option::take)
        .ok_or("サーバーの登録枠を選択してください")?;
    profile.validate()?;
    Ok(profile)
}

/// 検査した設定を一時ファイルから置き換えて保存する
fn save(path: &Path, settings: &Profiles) -> Result<(), String> {
    let bytes = serde_json::to_vec(settings).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return Err("サーバー設定が大きすぎます".into());
    }
    fs::create_dir_all(path.parent().ok_or("設定の保存先を確認してください")?)
        .map_err(|e| e.to_string())?;
    write_atomic(path, &bytes, true, None, || Ok(()))
}

/// 入力を検査し、指定枠へ保存して次回の送信先として選ぶ
#[tauri::command]
pub fn agent_save_profile(
    app: tauri::AppHandle,
    slot: usize,
    profile: Profile,
) -> Result<Profiles, String> {
    profile.validate()?;
    let _locked = PROFILE_WRITES.lock().map_err(|error| error.to_string())?;
    let path = settings_path(&app)?;
    let mut settings = load_from_path(&path)?;
    let running = app
        .state::<crate::agent_server::ServerManager>()
        .is_running()?;
    *settings
        .profiles
        .get_mut(slot)
        .ok_or("登録枠を確認してください")? = Some(profile);
    // 稼働中に別の枠を保存しても、起動中のモデルの選択は維持する
    if !running {
        settings.selected = slot;
    }
    save(&path, &settings)?;
    let _ = crate::app_menu::refresh_menu(&app);
    Ok(settings)
}

/// 登録済みの枠を選択し、次回起動時にも引き継ぐ
#[tauri::command]
pub fn agent_choose_profile(app: tauri::AppHandle, slot: usize) -> Result<Profiles, String> {
    let _locked = PROFILE_WRITES.lock().map_err(|error| error.to_string())?;
    if app
        .state::<crate::agent_server::ServerManager>()
        .is_running()?
    {
        return Err("モデルを切り替えるにはサーバーを停止してください。".into());
    }
    let path = settings_path(&app)?;
    let mut settings = load_from_path(&path)?;
    settings
        .profiles
        .get(slot)
        .and_then(Option::as_ref)
        .ok_or("登録済みの枠を選択してください")?
        .validate()?;
    settings.selected = slot;
    save(&path, &settings)?;
    let _ = crate::app_menu::refresh_menu(&app);
    Ok(settings)
}

/// 保存済みの登録枠を別の枠へ複製する。選択中の枠は維持する
#[tauri::command]
pub fn agent_copy_profile(
    app: tauri::AppHandle,
    source: usize,
    destination: usize,
) -> Result<Profiles, String> {
    if source == destination {
        return Err("異なる登録枠を選択してください".into());
    }
    let _locked = PROFILE_WRITES.lock().map_err(|error| error.to_string())?;
    let path = settings_path(&app)?;
    let mut settings = load_from_path(&path)?;
    let profile = settings
        .profiles
        .get(source)
        .and_then(Option::as_ref)
        .ok_or("登録済みの枠を選択してください")?
        .clone();
    profile.validate()?;
    *settings
        .profiles
        .get_mut(destination)
        .ok_or("コピー先の登録枠を確認してください")? = Some(profile);
    save(&path, &settings)?;
    let _ = crate::app_menu::refresh_menu(&app);
    Ok(settings)
}

/// 選択した登録枠だけを削除し、必要なら別の登録済み枠を選ぶ
#[tauri::command]
pub fn agent_delete_profile(app: tauri::AppHandle, slot: usize) -> Result<Profiles, String> {
    let _locked = PROFILE_WRITES.lock().map_err(|error| error.to_string())?;
    let path = settings_path(&app)?;
    let mut settings = load_from_path(&path)?;
    if settings.selected == slot
        && app
            .state::<crate::agent_server::ServerManager>()
            .is_running()?
    {
        return Err("使用中の登録枠を消去するにはサーバーを停止してください。".into());
    }
    let entry = settings
        .profiles
        .get_mut(slot)
        .ok_or("登録枠を確認してください")?;
    if entry.take().is_none() {
        return Err("登録済みの枠を選択してください".into());
    }
    if settings.selected == slot {
        settings.selected = settings
            .profiles
            .iter()
            .position(Option::is_some)
            .unwrap_or(0);
    }
    save(&path, &settings)?;
    let _ = crate::app_menu::refresh_menu(&app);
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_command_uses_only_explicit_arguments() {
        let mut profile = Profile::default();
        profile.launch.custom_command_enabled = true;
        profile.launch.custom_command = vec![
            "llama-server".into(),
            "--model".into(),
            "a model.gguf".into(),
            "--port=8080".into(),
        ];
        profile.validate().unwrap();
        let command = profile.launch_command().unwrap();
        assert_eq!(command.get_program(), "llama-server");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["--model", "a model.gguf", "--port=8080"]
        );
        profile.launch.custom_command.clear();
        assert!(profile.validate().is_err());
    }

    #[test]
    fn default_context_is_128_ki_tokens() {
        assert_eq!(Profile::default().context_length, 131_072);
    }

    // 全項目を異なる値で保存し、別名と設定が同じ枠へ戻ることと起動引数への反映を確認する
    #[test]
    fn all_profile_fields_round_trip_and_feed_launch_arguments() {
        let folder = tempfile::tempdir().unwrap();
        for file in ["server binary", "model file.gguf", "projector.gguf"] {
            fs::write(folder.path().join(file), b"fixture").unwrap();
        }
        let stored = serde_json::json!({
            "name": "UI name", "endpoint": "http://[::1]:9012", "model": "model-alias",
            "context_length": 65536, "parallel_slots": 2, "output_limit": 4096,
            "launch": {
                "working_directory": folder.path(), "executable_path": "server binary",
                "model_path": "model file.gguf", "mmproj_path": "projector.gguf",
                "multimodal": true, "image_checkpoint": "example.safetensors",
                "reasoning_enabled": true, "reasoning_budget": 768,
                "temperature": 0.7, "top_k": 31, "top_p": 0.82, "min_p": 0.04,
                "cache_type_k": "f16", "cache_type_v": "q4_0", "jinja": false,
                "auto_start": true, "extra_args": ["--threads", "3", "  one value  "],
                "custom_command_enabled": false, "custom_command": []
            }
        });
        let profile: Profile = serde_json::from_value(stored.clone()).unwrap();
        profile.validate().unwrap();
        let mut slots = Profiles::default();
        slots.profiles[6] = Some(profile);
        slots.selected = 6;
        let path = folder.path().join("settings/server-profiles.json");
        save(&path, &slots).unwrap();
        let loaded = load_from_path(&path).unwrap();
        assert_eq!(loaded.selected, 6);
        let profile = loaded.profiles[6].as_ref().unwrap();
        assert_eq!(serde_json::to_value(profile).unwrap(), stored);
        assert!(profile.auto_start());
        assert_eq!(profile.token_budget().unwrap().0, 4096);
        let launch = profile.launch_command().unwrap();
        let args: Vec<_> = launch.get_args().map(|arg| arg.to_string_lossy()).collect();
        for (option, expected) in [
            ("--alias", "model-alias"),
            ("--host", "::1"),
            ("--port", "9012"),
            ("-c", "65536"),
            ("-np", "2"),
            ("--reasoning-budget", "768"),
            ("--temp", "0.7"),
            ("--top-k", "31"),
            ("--top-p", "0.82"),
            ("--min-p", "0.04"),
            ("--cache-type-k", "f16"),
            ("--cache-type-v", "q4_0"),
            ("--threads", "3"),
        ] {
            assert!(
                args.windows(2).any(|pair| pair == [option, expected]),
                "{option}"
            );
        }
        for option in ["--mmproj", "--no-jinja", "  one value  "] {
            assert!(args.iter().any(|arg| arg == option), "{option}");
        }
        let mut off = profile.clone();
        off.launch.multimodal = false;
        off.launch.reasoning_enabled = false;
        let command = off.launch_command().unwrap();
        assert!(command.get_args().any(|arg| arg == "--no-mmproj"));
        assert!(command
            .get_args()
            .all(|arg| arg != "--reasoning-budget" && arg != "--mmproj"));
        assert_eq!(off.launch.mmproj_path, "projector.gguf");
        assert_eq!(off.launch.reasoning_budget, 768);
    }
}
