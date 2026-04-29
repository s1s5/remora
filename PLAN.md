# Remora — 開発計画 v2

## コアコンセプト

全体で最大3ワーカーのグローバルプールを持つジョブキュー型エージェントシステム。

```
                     ┌──────────────────────┐
                     │    Worker Pool        │
                     │  (最大3 並列, 全体)   │
                     │   ┌─ Worker 1 ──┐     │
                     │   │ project-a   │     │
                     │   │ codex       │     │
                     │   └─────────────┘     │
                     │   ┌─ Worker 2 ──┐     │
                     │   │ project-b   │     │
                     │   │ claude      │     │
                     │   └─────────────┘     │
                     │   ┌─ Worker 3 ──┐     │
                     │   │ (空き)      │     │
                     │   └─────────────┘     │
                     └──────────────────────┘
                               ↑
Discord → 計画作成 → ジョブキュー (SQLite) ───┘
          (すぐやる / 予約 / 後回し)
```

## ワークフロー

```
Step 1: /plan "ログイン機能のリファクタリング"
        → プランを作成 (Codexを使わず、Remoraがテンプレートを提示 or ユーザーが直接書く)

Step 2: プランを確認・編集
        → "Worker 1: ミドルウェア分割, 優先度:高"
        → "Worker 2: DBセッション化, 優先度:中"

Step 3: /enqueue または /schedule "02:00"
        → ジョブキューに追加

Step 4: スケジューラまたは手動で Worker Pool が処理
        → 全体で最大3ワーカーまで同時実行
        → プロバイダーごとのレート制限を尊重
        → 夜間はすべてのワーカーが稼働可能
```

## 新コンポーネント

### 1. `worker_pool.rs` — グローバルワーカープール（★核心）
- 全体で最大Nワーカー（デフォルト3、設定可能）
- プロバイダー別の最大並列数制限（Claude=3, Codex=2, DeepSeek=1）
- 時間帯による制限（夜間=制限緩和）
- 各ワーカーは1つのエージェントプロセス（tmuxセッション）

```rust
struct WorkerPool {
    max_workers: usize,           // 全体の上限 (デフォルト3)
    workers: Vec<Worker>,         // アクティブなワーカー
    provider_limits: HashMap<String, usize>, // プロバイダー別上限
}

struct Worker {
    id: usize,
    project: String,
    agent: String,               // codex / claude / opencode
    tmux_session: String,
    job_id: Uuid,
    started_at: DateTime<Utc>,
}
```

### 2. `job_queue.rs` — ジョブキュー
- SQLiteベースの永続キュー
- 優先度付き（high / normal / low）
- 予約実行（指定時刻に起動）
- 状態管理（pending / running / completed / failed）

```rust
struct Job {
    id: Uuid,
    project: String,       // configのproject名
    channel: String,       // DiscordチャンネルID
    plan: String,          // 実行する内容
    agent: String,         // codex / claude
    priority: Priority,    // high / normal / low
    status: JobStatus,
    scheduled_at: Option<DateTime<Utc>>,  // 予約時刻
    created_at: DateTime<Utc>,
    worker_id: Option<usize>,
}
```

### 3. `scheduler.rs` — スケジューラ
- 10秒ごとにキューをチェック
- 予約時刻が来たジョブを起動
- Worker Poolの空きを確認してデキュー
- 各チャンネルに進捗通知

### 4. `git.rs` — git操作
- worktree作成 / コミット / squash merge
- 各ジョブは独立したworktreeで作業

## 設定ファイル拡張

```toml
[discord]
token = "xxx"

[worker_pool]
max_workers = 3

[worker_pool.provider_limits]
codex = 2      # Codexは同時2つまで
claude = 3     # Claudeは同時3つまで

[worker_pool.time_restrictions]
# 夜間（22:00〜07:00）は制限を緩和
night_start = "22:00"
night_end = "07:00"
night_max_workers = 3

[[project]]
channel = "1234567890"
name = "project-a"
ssh_host = "vps.example.com"
ssh_user = "root"
ssh_key = "~/.ssh/id_ed25519"
workdir = "/home/user/project-a"
agent = "codex"
main_branch = "main"

[[project]]
channel = "9876543210"
name = "project-b"
ssh_host = "vps.example.com"
ssh_user = "root"
ssh_key = "~/.ssh/id_ed25519"
workdir = "/home/user/project-b"
agent = "claude"
main_branch = "main"
```

## スラッシュコマンド

| コマンド | 動作 |
|---|---|
| `/plan <内容>` | プランファイルを作成。ジョブのたたき台 |
| `/enqueue` | 現在のプランをキューに追加（すぐ実行） |
| `/schedule <時刻>` | 予約実行（例: `/schedule 02:00`） |
| `/priority <high/low>` | 優先度設定 |
| `/queue` | キュー状態を表示 |
| `/workers` | アクティブなワーカー一覧 |
| `/cancel <job_id>` | ジョブキャンセル |
| `/status` | プロジェクト状態表示 |

## 想定される稼働イメージ

```
日中 (09:00-18:00):
  Worker Pool: 最大2 (節約)
  project-a でコードレビュー中 (codex) — Worker 1
  project-b でバグ修正中 (claude) — Worker 2
  → 他のジョブはキュー待ち

夜間 (22:00-07:00):
  Worker Pool: 最大3 (フル稼働)
  キューに貯まったジョブを一気に処理
  朝起きたら完了している

週末:
  プロバイダーの制限を無視して頑張るモード
```

## ファイル構成

```
src/
├── main.rs              # エントリポイント
├── config.rs            # config.toml パース
├── node/
│   ├── mod.rs           # Node trait
│   └── ssh.rs           # SSH実装
├── agent/
│   ├── mod.rs           # Agent trait
│   ├── codex.rs         # Codex実装
│   └── claude.rs        # Claude実装
├── session.rs           # セッション管理
├── worker_pool.rs       # ★ グローバルワーカープール
├── job_queue.rs         # ★ ジョブキュー (SQLite)
├── scheduler.rs         # ★ スケジューラ
└── git.rs               # git操作
```

## マイルストーン

### Phase 1 (MVP) — ✅ 完了
プロンプト送信 → 結果返却。SSH + tmux + Codex の動作確認。

### Phase 2 — ジョブキュー + ワーカープール
- [ ] Worker Pool 実装（グローバル最大3制限）
- [ ] プロバイダー別制限
- [ ] 時間帯による制限切り替え
- [ ] SQLiteジョブキュー
- [ ] スケジューラ（10秒ポーリング）
- [ ] Slash commands: `/plan`, `/enqueue`, `/schedule`, `/queue`, `/workers`, `/cancel`

### Phase 3 — git連携
- [ ] git worktree作成
- [ ] 自動コミット
- [ ] squash merge
- [ ] コンフリクト時の通知

### Phase 4 — 堅牢化
- [ ] エラーリトライ
- [ ] SSH ControlMaster
- [ ] ジョブのWeb UI
- [ ] 通知カスタマイズ
