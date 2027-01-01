// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 更新日: 2026-12-03
// 利用者が選んだPNGを検査し、モデルへ渡す画像データを組み立てる

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::path::Path;

const MAX_PNG_BYTES: usize = 5 * 1024 * 1024;
const MAX_PNG_PIXELS: u64 = 16 * 1024 * 1024;
const PNG_DATA_PREFIX: &str = "data:image/png;base64,";
const INVALID_PNG: &str = "有効なPNG画像を選んでください";

#[derive(Deserialize, Serialize)]
pub(crate) struct AgentImage {
    pub(crate) name: String,
    pub(crate) data_url: String,
}

/// PNGの先頭と寸法を確認し、読み込み上限に加えて展開後の画素数を制限する
fn validate_png(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 33 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return Err(INVALID_PNG.into());
    }
    let width = u64::from(u32::from_be_bytes(bytes[16..20].try_into().unwrap()));
    let height = u64::from(u32::from_be_bytes(bytes[20..24].try_into().unwrap()));
    if width == 0 || height == 0 || width * height > MAX_PNG_PIXELS {
        return Err("PNG画像は16,777,216画素以下にしてください".into());
    }
    Ok(())
}

impl AgentImage {
    /// WebViewから送信された添付がPNGの形式と容量に収まることを再確認する
    pub(crate) fn validate(&self) -> Result<(), String> {
        let base64 = self
            .data_url
            .strip_prefix(PNG_DATA_PREFIX)
            .ok_or(INVALID_PNG)?;
        if base64.len() > MAX_PNG_BYTES.div_ceil(3) * 4 {
            return Err("PNG画像の読み込み上限は5 MiBです".into());
        }
        let bytes = STANDARD.decode(base64).map_err(|_| INVALID_PNG)?;
        if bytes.len() > MAX_PNG_BYTES {
            return Err("PNG画像の読み込み上限は5 MiBです".into());
        }
        if self.name.trim().is_empty() || self.name.len() > 1024 {
            return Err(INVALID_PNG.into());
        }
        validate_png(&bytes)
    }
}

/// プレビューと送信に同じ画像を使うため、選んだファイルの内容をここで取り込む
#[tauri::command]
pub(crate) async fn agent_attach_png(path: String) -> Result<AgentImage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = Path::new(&path);
        if !path.is_absolute()
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        {
            return Err(INVALID_PNG.into());
        }
        let name = path
            .file_name()
            .ok_or(INVALID_PNG)?
            .to_string_lossy()
            .into_owned();
        let (bytes, _) = crate::read_bounded(path, MAX_PNG_BYTES as u64, "PNG画像", "5 MiB")?;
        validate_png(&bytes)?;
        Ok(AgentImage {
            name,
            data_url: format!("{PNG_DATA_PREFIX}{}", STANDARD.encode(bytes)),
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ファイルを選ぶ経路から、PNGの原本が同じバイト列でData URLになることを確かめる
    #[test]
    fn reads_original_png_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("screen.PNG");
        let encoded = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQrPhYBwAEEQH5SZCT2QAAAABJRU5ErkJggg==";
        std::fs::write(&path, STANDARD.decode(encoded).unwrap()).unwrap();
        let image =
            tauri::async_runtime::block_on(agent_attach_png(path.to_string_lossy().into_owned()))
                .unwrap();
        assert_eq!(image.name, "screen.PNG");
        assert_eq!(image.data_url, format!("{PNG_DATA_PREFIX}{encoded}"));
    }

    /// 入力サイズと展開時の画素数を独立して制限する
    #[test]
    fn limits_png_bytes_and_pixels() {
        let mut png =
            b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x10\0\0\0\x10\0\x08\x02\0\0\0\0\0\0\0".to_vec();
        assert!(validate_png(&png).is_ok());
        png[19] = 1;
        assert!(validate_png(&png).is_err());
        png[19] = 0;
        png.resize(MAX_PNG_BYTES + 1, 0);
        let oversized = AgentImage {
            name: "large.png".into(),
            data_url: format!("{PNG_DATA_PREFIX}{}", STANDARD.encode(png)),
        };
        assert!(oversized.validate().unwrap_err().contains("5 MiB"));
    }
}
