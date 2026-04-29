# Remora 🐟

**Discord → SSH/tmux → Codex/Claude コーディングブリッジ**

Discordのチャンネルごとに異なるプロジェクトを割り当て、SSH先のVPSでCodexやClaude Codeを透過的に操作するRust製ボット。

```
あなた (Discord)
    │  /plan "ログイン機能をリファクタリング"
    ▼
Remora ─── SSH ─── VPS
                       ├─ tmux + Codex (project-a)
                       ├─ tmux + Claude (project-b)
                       └─ 最大3並列ワーカー
```

---

## 特徴

- **チャンネルごとに別プロジェクト** — DiscordチャンネルIDとVPS上の作業ディレクトリを設定ファイルでマッピング
- **SSH透過実行** — コード作業は全部VPS上で実行。ローカルマシンは軽量なまま
- **プラン承認ワークフロー** — `/plan` → Codexが自動プラン生成 → `/approve` or ✅リアクション → git worktreeで実装 → squash merge
- **ジョブキュー + 3並列ワーカー** — 全体で最大3ワーカー。プロバイダー別制限（Codex:2, Claude:3）と夜間モード対応
- **複数エージェント対応** — Codex / Claude Code / OpenCode をプロジェクトごとに選択可能
- **即時実行も可能** — 従来のOpenClawライクな「プロンプト送って結果を返す」モードも併存

---

## インストール

### 前提条件

- Rust 1.75+ (ビルド用)
- VPS (SSH接続可能なLinuxサーバー)
- VPS上に tmux と codex (または claude) がインストールされていること
- Discord Bot トークン

### ビルド

```bash
git clone <your-repo-url> remora
cd remora
cargo build --release
```

バイナリは `target/release/remora` に生成される。

---

## 設定

`config.toml` をプロジェクトルートに作成する:

```toml
[discord]
token = "YOUR_DISCORD_BOT_TOKEN"

[worker_pool]
max_workers = 3
codex_max = 2
claude_max = 3

[worker_pool.time_restrictions]
night_start = "22:00"
night_end = "07:00"
night_max_workers = 3

[[project]]
channel = "1234567890"            # DiscordチャンネルID
name = "my-app"                   # プロジェクト名
ssh_host = "vps.example.com"      # VPSのホスト
ssh_user = "root"                 # SSHユーザー
ssh_key = "~/.ssh/id_ed25519"     # SSH秘密鍵
workdir = "/home/user/my-app"     # VPS上の作業ディレクトリ
agent = "codex"                   # codex / claude / opencode
main_branch = "main"              # マージ先ブランチ

[[project]]
channel = "9876543210"
name = "another-project"
ssh_host = "vps.example.com"
ssh_user = "root"
ssh_key = "~/.ssh/id_ed25519"
workdir = "/home/user/another-project"
agent = "claude"
main_branch = "main"
```

### チャンネルIDの調べ方

1. Discordの設定 → 詳細設定 → 開発者モードをON
2. 対象チャンネルを右クリック → 「IDをコピー」

---

## 起動

```bash
REMORA_CONFIG=config.toml ./target/release/remora
```

または環境変数 `REMORA_CONFIG` を設定しておけば、引数なしでもOK。

---

## 使い方

### クイックスタート（即時実行）

従来のOpenClawライクな使い方。チャンネルにメッセージを送るだけでCodexが実行される:

```
あなた: "このディレクトリのREADMEを作成して"
Remora: 🔄 Processing...
        ```markdown
        # Project ...
        ```
```

### プランベースのワークフロー（推奨）

```
Step 1: /plan "ログイン機能のリファクタリング"
  → 📋 Plan created (draft). ID: `abc12345`

Step 2: /view abc12345 で内容確認
  → プランの詳細を表示

Step 3: /approve abc12345（またはメッセージに✅リアクション）
  → ✅ Plan approved! キューに投入

Step 4: ワーカーが自動実行（全体で最大3並列）
  → git worktree作成 → Codex実行 → コミット → squash merge

Step 5: /result abc12345 で結果確認
```

### Codexにプランを自動生成させる

```
/plan-auto "バリデーションロジックを別モジュールに分割"
  → 🤖 Codexが実行計画を自動生成
  → 確認して /approve  or ✅
```

### ジョブ管理

```
/enqueue "緊急バグ修正"    → 高優先度でキューに追加
/schedule 22:00 "夜間バッチ" → 22:00に予約実行
/queue                       → キュー状態を表示
/workers                     → アクティブワーカー一覧
/cancel abc12345             → ジョブキャンセル
```

---

## コマンド一覧

| カテゴリ | コマンド | 説明 |
|---|---|---|
| **基本** | `/help` | ヘルプ表示 |
| | `/status` | プロジェクト・ワーカー・キューの状態 |
| | `/new` または `/reset` | セッションリセット |
| **プラン** | `/plan <タスク>` | プランをdraftで作成 |
| | `/plan-auto <タスク>` | Codexにプランを自動生成させる |
| | `/view <id>` | プラン詳細を表示 |
| | `/approve <id>` | プランを承認してキュー投入 |
| | `/list-plans` | このチャンネルの全プラン一覧 |
| | ✅ リアクション | プランメッセージに✅で承認 |
| **キュー** | `/enqueue <タスク>` | 高優先度でキュー投入（即時実行） |
| | `/schedule <HH:MM> <タスク>` | 指定時刻に予約実行 |
| | `/queue` | キュー状態表示 |
| | `/workers` | アクティブワーカー表示 |
| | `/cancel <id>` | ジョブキャンセル |
| | `/result <id>` | 実行結果表示 |

---

## アーキテクチャ

```
                   ┌──────────────────────┐
                   │   Worker Pool (max3)  │
                   │  ┌─ W1: project-a ─┐  │
                   │  │  tmux + Codex   │  │
                   │  └─────────────────┘  │
                   │  ┌─ W2: project-b ─┐  │
                   │  │  tmux + Claude  │  │
                   │  └─────────────────┘  │
                   │  ┌─ W3: (空き) ────┐  │
                   │  └─────────────────┘  │
                   └──────────┬───────────┘
                              │
Discord ←→ Remora ─── SSH ───┼─── VPS
                              │
                   ┌──────────┴───────────┐
                   │   Job Queue (SQLite)  │
                   │   Plan Manager        │
                   │   (plan_manifest.json)│
                   └──────────────────────┘
```

### コンポーネント

| ファイル | 役割 |
|---|---|
| `config.rs` | config.toml パース |
| `node/` | Node trait — SSH/Docker/Local の抽象化 |
| `agent/` | Agent trait — Codex/Claude/OpenCode の抽象化 |
| `job_queue.rs` | SQLiteベース永続ジョブキュー（優先度・予約対応） |
| `worker_pool.rs` | グローバル3ワーカープール（プロバイダー別制限） |
| `scheduler.rs` | 10秒間隔でキュー消化 → ワーカー割当 |
| `plan.rs` | プランライフサイクル管理（draft→approved→running→completed） |
| `git.rs` | git worktree作成 / commit / squash merge |
| `session.rs` | セッション管理 |
| `main.rs` | Discordイベントハンドラ + 全コマンド |

---

## 開発

### 必要なもの

```bash
rustup install stable
cargo build
cargo test
```

### テスト実行

```bash
cargo test            # ユニットテスト (4件)
cargo build --release # リリースビルド
```

### プロジェクト構造

```
src/
├── main.rs           # エントリポイント + Discordハンドラ
├── config.rs         # 設定パース
├── node/
│   ├── mod.rs        # Node trait
│   └── ssh.rs        # SSH実装
├── agent/
│   ├── mod.rs        # Agent trait
│   ├── codex.rs      # Codex実装
│   └── claude.rs     # Claude実装
├── job_queue.rs      # ジョブキュー (SQLite)
├── worker_pool.rs    # ワーカープール
├── scheduler.rs      # スケジューラ
├── plan.rs           # プラン管理
├── git.rs            # git操作
└── session.rs        # セッション管理
```

---

## ライセンス

MIT
