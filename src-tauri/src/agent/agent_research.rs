// MokujiCode
// Copyright (C) 2026 Jun Mizutani
// 2026-12-22
// 保存から次の保存までの調査往復と時間を、ターン全体の実行上限とは別に扱う

use serde::Serialize;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    #[default]
    Explore,
    Suggest,
    Focus,
    Report,
}

#[derive(Default)]
pub(super) struct Research {
    pub rounds: u32,
    pub extra: u32,
    pub suggested: bool,
    pub since_ms: u64,
}

impl Research {
    /// 分類が遅れて実装へ移った場合も、その前に使った往復と時間を含める
    pub fn phase(&self, implementation: bool, now_ms: u64) -> Phase {
        if !implementation {
            Phase::Explore
        } else if self.extra >= 2 {
            Phase::Report
        } else if self.rounds >= 8 || now_ms.saturating_sub(self.since_ms) >= 300_000 {
            Phase::Focus
        } else if self.rounds >= 4 {
            Phase::Suggest
        } else {
            Phase::Explore
        }
    }

    /// 一つの応答の実行対象がすべて読取系なら、件数によらず一往復と数える
    pub fn record(&mut self, phase: Phase, tools: &[super::agent_metrics::Tool]) {
        let mut reads = tools.iter().filter(|tool| !tool.deferred).peekable();
        if reads.peek().is_some()
            && reads.all(|tool| {
                matches!(
                    tool.name.as_str(),
                    "read_file"
                        | "file_info"
                        | "search_files"
                        | "list_files"
                        | "restore_history"
                        | "search_history"
                        | "git_status"
                        | "git_diff"
                        | "git_show"
                        | "git_log"
                        | "git_branches"
                )
            })
        {
            self.rounds += 1;
            if phase == Phase::Focus {
                self.extra += 1;
            }
        }
    }

    /// 保存した時点を次の工程の起点とし、未保存の候補や単なる計画は起点にしない
    pub fn saved(&mut self, now_ms: u64) {
        *self = Self {
            since_ms: now_ms,
            ..Self::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::super::agent_metrics::Tool;
    use super::*;

    #[test]
    fn counts_batches_and_resets_at_save() {
        let mut r = Research::default();
        let tool = |name: &str| Tool {
            name: name.into(),
            success: true,
            elapsed_ms: 0,
            reused: false,
            deferred: false,
            ..Default::default()
        };
        r.record(Phase::Explore, &[tool("plan_artifacts"), tool("read_file")]);
        assert_eq!(r.rounds, 0);
        for _ in 0..4 {
            r.record(Phase::Explore, &[tool("read_file"), tool("file_info")]);
        }
        assert_eq!(r.rounds, 4);
        assert_eq!(r.phase(false, 400_000), Phase::Explore);
        assert_eq!(r.phase(true, 299_999), Phase::Suggest);
        assert_eq!(r.phase(true, 300_000), Phase::Focus);
        for _ in 0..2 {
            r.record(Phase::Focus, &[tool("read_file")]);
        }
        assert_eq!(r.phase(true, 301_000), Phase::Report);
        r.saved(310_000);
        assert_eq!(r.phase(true, 609_999), Phase::Explore);
        assert_eq!(r.phase(true, 610_000), Phase::Focus);
    }
}
