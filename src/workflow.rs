use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use tokio::sync::Mutex;

/// ワークフローのフェーズ
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Phase {
    /// 何もしてない
    Idle,
    /// 計画中 (Codexがプランを作成中)
    Planning,
    /// 計画完了、承認待ち
    PlanReady,
    /// 実装中 (ワーカーが動作中)
    Implementing,
    /// マージ中
    Merging,
}

/// 1つの作業単位
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerTask {
    /// ワーカー番号 (0..2)
    pub id: usize,
    /// サブタスクの説明
    pub description: String,
    /// git worktreeのブランチ名
    pub branch: String,
    /// tmuxセッション名
    pub tmux_session: String,
    /// ステータス
    pub status: WorkerStatus,
    /// 出力ログ
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum WorkerStatus {
    Pending,
    Running,
    Completed,
    Failed(String),
}

/// チャンネルごとのワークフロー状態
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowState {
    /// チャンネルID
    pub channel: String,
    /// 現在のフェーズ
    pub phase: Phase,
    /// プラン内容 (Markdown)
    pub plan: String,
    /// 承認済みか
    pub approved: bool,
    /// タスクの説明（ユーザー入力）
    pub task_description: String,
    /// ワーカータスク
    pub workers: Vec<WorkerTask>,
    /// ベースブランチ
    pub main_branch: String,
    /// 作業ディレクトリ
    pub workdir: String,
}

impl WorkflowState {
    pub fn new(channel: &str, workdir: &str, main_branch: &str) -> Self {
        Self {
            channel: channel.to_string(),
            phase: Phase::Idle,
            plan: String::new(),
            approved: false,
            task_description: String::new(),
            workers: Vec::new(),
            main_branch: main_branch.to_string(),
            workdir: workdir.to_string(),
        }
    }
}

/// ワークフローマネージャー
pub struct WorkflowManager {
    /// チャンネルID → ワークフロー状態
    states: Mutex<HashMap<String, WorkflowState>>,
    /// 状態の保存先ディレクトリ
    data_dir: PathBuf,
}

impl WorkflowManager {
    pub fn new(data_dir: PathBuf) -> Self {
        std::fs::create_dir_all(&data_dir).ok();
        Self {
            states: Mutex::new(HashMap::new()),
            data_dir,
        }
    }

    /// 状態を取得（なければ新規作成）
    pub async fn get_or_create(
        &self,
        channel: &str,
        workdir: &str,
        main_branch: &str,
    ) -> WorkflowState {
        let mut states = self.states.lock().await;
        states
            .entry(channel.to_string())
            .or_insert_with(|| WorkflowState::new(channel, workdir, main_branch))
            .clone()
    }

    /// 状態を更新
    pub async fn update(&self, state: WorkflowState) {
        let channel = state.channel.clone();
        let mut states = self.states.lock().await;
        states.insert(channel, state.clone());
        // ファイルに保存
        let path = self.data_dir.join(format!("{}.json", state.channel));
        if let Ok(json) = serde_json::to_string_pretty(&state) {
            let _ = std::fs::write(&path, json);
        }
    }
}
