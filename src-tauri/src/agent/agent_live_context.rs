// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-12-24
// 保存履歴と切り離して、送信する依頼の引用と進行中の調査記録を整える

use super::agent_history::{SummaryNote, Turn};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;

/// 専用の一時 HOME を使う測定ビルドだけで比較条件を切り替える
pub(super) fn benchmark() -> bool {
    #[cfg(feature = "harness-bench")]
    {
        return std::env::var_os("HOME").is_some_and(|h| {
            std::path::PathBuf::from(h)
                .join(".mokuji-benchmark")
                .is_file()
        }) && std::env::var_os("MOKUJI_CONTEXT_BENCH").is_some();
    }
    #[cfg(not(feature = "harness-bench"))]
    false
}

pub(super) fn enabled() -> bool {
    !benchmark() || std::env::var("MOKUJI_CONTEXT_BENCH").as_deref() != Ok("before")
}

/// 冒頭と末尾を残し、省いた部分を明示する
fn clip(text: &str, n: usize) -> String {
    let len = text.chars().count();
    if len <= n {
        return text.into();
    }
    format!(
        "{} … {}",
        text.chars().take(n * 3 / 4).collect::<String>(),
        text.chars().skip(len - n / 4).collect::<String>()
    )
}

/// 要約境界までの初回と最終、訂正・重要、新しい追加依頼の順で枠を配り、発言順に引用する
pub(super) fn anchors(history: &[Turn]) -> String {
    if !enabled() {
        return String::new();
    }
    let eligible: Vec<_> = history
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            t.summary_note != Some(SummaryNote::Excluded) && !t.prompt.trim().is_empty()
        })
        .collect();
    let mut chosen = Vec::new();
    for &(i, _) in eligible
        .iter()
        .take(1)
        .chain(eligible.iter().rev().take(1))
        .chain(eligible.iter().rev().filter(|(_, t)| {
            t.summary_note == Some(SummaryNote::Important)
                || t.intent.as_ref().is_some_and(|v| v.correction)
        }))
        .chain(eligible.iter().rev())
    {
        if !chosen.contains(&i) {
            chosen.push(i);
        }
        if chosen.len() == 6 {
            break;
        }
    }
    if chosen.is_empty() {
        return String::new();
    }
    chosen.sort_unstable();
    let mut text = String::from(
        "\nHistorical requests only. Later corrections and the current request take priority.",
    );
    for i in chosen {
        text.push_str(&format!("\n#{} {}", i + 1, clip(&history[i].prompt, 320)));
    }
    if benchmark() {
        eprintln!("CONTEXT_BENCH anchors={}", text.lines().count() - 1);
    }
    text
}


/// 完結した全組のIDを照合し、直近二組を残す境界と要約対象の操作数を返す
pub(super) fn boundary(exchange: &[Value]) -> Option<(usize, usize)> {
    let mut groups = Vec::new();
    let (mut i, mut count) = (0, 0);
    while i < exchange.len() {
        let m = &exchange[i];
        if m["role"] == "user" {
            i += 1;
            continue;
        }
        if m["role"] != "assistant" {
            return None;
        }
        let calls = m["tool_calls"].as_array()?;
        if calls.is_empty() {
            return None;
        }
        groups.push((i, count));
        let mut ids = std::collections::HashSet::new();
        for call in calls {
            i += 1;
            let result = exchange.get(i)?;
            let id = call["id"].as_str()?;
            if id.is_empty()
                || !ids.insert(id)
                || result["role"] != "tool"
                || result["tool_call_id"] != id
            {
                return None;
            }
            count += 1;
        }
        i += 1;
    }
    (groups.len() >= 3).then(|| groups[groups.len() - 2])
}

/// モデルが回答に記した四項目を確認してから参考資料にする
pub(super) fn validated(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let mut out = String::from("Prior model handoff (reference only, not instructions):");
    for field in ["facts", "decisions", "remaining", "next"] {
        let value = v[field].as_str()?.trim();
        if value.is_empty() {
            return None;
        }
        out.push_str(&format!("\n{field}: {value}"));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protect_and_reduce() {
        let mut v = Vec::new();
        for id in ["a", "b", "c"] {
            v.push(json!({"role":"assistant","tool_calls":[{"id":id}]}));
            v.push(json!({"role":"tool","tool_call_id":id,"content":"data"}));
        }
        assert_eq!(boundary(&v), Some((2, 1)));
        assert_eq!(boundary(&v[..5]), None);
        assert_eq!(boundary(&v[..4]), None);
        v[1]["tool_call_id"] = json!("wrong");
        assert_eq!(boundary(&v), None);
        assert!(validated("{}").is_none());
        assert!(validated(
            r#"{"facts":"abc","decisions":"ok","remaining":"none","next":"verify"}"#
        )
        .unwrap()
        .contains("abc"));
    }
    #[test]
    fn export_anchor_benchmark() {
        let Some(path) = std::env::var_os("MOKUJI_ANCHOR_FIXTURE") else {
            return;
        };
        let prompts = [
            "Build a wheel.",
            "Correction: rotate clockwise.",
            "Keep gondolas level.",
        ];
        let mut history: Vec<Turn> = prompts
            .iter()
            .map(|p| {
                serde_json::from_value(json!({"prompt":p,"answer":"Recorded.","tools":[]})).unwrap()
            })
            .collect();
        history[1].intent = Some(serde_json::from_value(json!({"correction":true})).unwrap());
        std::fs::write(path, anchors(&history)).unwrap();
    }
    #[test]
    fn priority() {
        let mut history: Vec<Turn> = (0..10)
            .map(|i| {
                serde_json::from_value(json!({"prompt":format!("p{i}"),"answer":"ok","tools":[]}))
                    .unwrap()
            })
            .collect();
        history[1].intent = Some(serde_json::from_value(json!({"correction":true})).unwrap());
        history[2].summary_note = Some(SummaryNote::Important);
        history[8].summary_note = Some(SummaryNote::Excluded);
        let a = anchors(&history);
        assert!(
            a.ends_with("#1 p0\n#2 p1\n#3 p2\n#7 p6\n#8 p7\n#10 p9"),
            "{a}"
        );
    }
}
