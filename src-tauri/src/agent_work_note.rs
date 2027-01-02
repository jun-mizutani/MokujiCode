// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-12-22
// 変更候補に付随するモデルの公開判断を、ファイルの変更内容と分けて記録する
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct WorkNote {
    pub(crate) decision: String,
    #[serde(default)]
    pub(crate) checks: Vec<String>,
    reason: String,
    evidence: Vec<String>,
    pub(crate) remaining: Vec<String>,
    #[serde(default)]
    pub(crate) resolves: Vec<String>,
    pub(crate) verification: String,
}

impl WorkNote {
    /// 文の区切りを一行にまとめ、長い説明による次回入力の増加を抑える
    fn text(value: &Value, limit: usize) -> String {
        let Some(raw) = value.as_str() else {
            return String::new();
        };
        let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if normalized.chars().count() > limit {
            normalized.chars().take(limit - 1).chain(['…']).collect()
        } else {
            normalized
        }
    }

    /// 形式の合う項目だけを採用する。判断が空なら変更本体だけを検査する
    pub(crate) fn parse(value: &Value) -> Option<Self> {
        let decision = Self::text(&value["decision"], 240);
        if decision.is_empty() {
            return None;
        }
        let items = |key: &str| {
            value[key]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| Self::text(v, 160))
                .filter(|s| !s.is_empty())
                .take(3)
                .collect()
        };
        Some(Self {
            decision,
            reason: Self::text(&value["reason"], 320),
            evidence: items("evidence"),
            checks: items("checks"),
            remaining: items("remaining"),
            resolves: items("resolves"),
            verification: Self::text(&value["verification"], 240),
        })
    }

    /// アプリが記録した検証結果とは別に、モデルの判断と確認予定を表示する
    pub(crate) fn render(&self, english: bool) -> String {
        let labels = if english {
            [
                "Decision",
                "Reason",
                "Evidence",
                "Remaining",
                "Suggested check",
            ]
        } else {
            ["判断", "理由", "根拠", "残作業", "確認方法"]
        };
        let evidence = self.evidence.join(" / ");
        let remaining = self.remaining.join(" / ");
        labels
            .into_iter()
            .zip([
                &self.decision,
                &self.reason,
                &evidence,
                &remaining,
                &self.verification,
            ])
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| format!("{k} · {v}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// ファイル変更ツールの最上位にだけ追加する省略可能な引数
    pub(crate) fn schema(language: crate::agent_prompts::PromptLanguage) -> Value {
        let text = |ja: &'static str, en: &'static str| match language {
            crate::agent_prompts::PromptLanguage::Ja => ja,
            crate::agent_prompts::PromptLanguage::En => en,
        };
        json!({"type":"object","description":text("この候補に添える公開の設計メモ。指定時は decision が必須。", "Public design note for this proposal. Include decision if providing a note."),
            "properties":{
                "decision":{"type":"string","description":text("採用した判断（240文字まで）。", "Decision made, up to 240 characters.")},
                "reason":{"type":"string","description":text("採用理由（320文字まで）。", "Reason for the decision, up to 320 characters.")},
                "evidence":{"type":"array","items":{"type":"string"},"description":text("根拠となる箇所や観測事実（各160文字、3件まで）。", "Supporting locations or observations, up to 3 items of 160 characters each.")},
                "resolves":{"type":"array","items":{"type":"string"},"maxItems":3,"description":text("この変更で対応する過去の残作業ID。候補の完全なUUID:R1 の形式で指定。","Earlier remaining items addressed by this change. Use full proposal UUID:R1, UUID:R2 or UUID:R3.")},
                "remaining":{"type":"array","items":{"type":"string"},"description":text("未解決事項や残作業（各160文字、3件まで）。", "Open questions or remaining work, up to 3 items of 160 characters each.")},
                "checks":{"type":"array","items":{"type":"string","maxLength":160},"maxItems":3,"description":text("独立した検証項目","Independent acceptance checks")},
                "verification":{"type":"string","description":text("次に行う確認方法（240文字まで）。", "Suggested next check, up to 240 characters.")}
            },"required":["decision"],"additionalProperties":false})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_public_note() {
        assert!(WorkNote::parse(&json!({"decision":"  "})).is_none());
        assert!(WorkNote::parse(&json!("bad")).is_none());
        let n=WorkNote::parse(&json!({"decision":"a\nb","reason":"文".repeat(350),"remaining":[1,"A","B","C","D"],"verification":false})).unwrap();
        assert_eq!(n.decision, "a b");
        assert_eq!(n.reason.chars().count(), 320);
        assert_eq!(n.remaining, ["A", "B", "C"]);
        assert!(n.render(true).contains("Remaining · A / B / C"));
    }
}
