# Remora — 開発計画

## 概要

Discordのチャンネルごとに異なるプロジェクトを割り当て、SSH先のVPSでCodex/Claude Code等のコーディングエージェントを起動・制御するRust製ブリッジ。

## アーキテクチャ

```
Discord ←→ Remora ←→ SSH ←→ VPS (tmux + codex)
```

## コンポーネント

### 1. `config.rs` — 設定管理 (TOML)
チャンネルID → プロジェクト設定のマッピングを `config.toml` から読み込む。

### 2. `channel.rs` — Discord連携 (serenity)
メッセージ受信 → Routerにルーティング → 応答を投稿。コードブロックで整形して返す。

### 3. `router.rs` — ルーティング
チャンネルIDからプロジェクト設定を解決。設定のバリデーション。

### 4. `node.rs` — SSH接続管理
**ここが鍵。** 2つの選択肢がある。
- **案A: プロセス経由 (`std::process::Command`)** — `ssh user@host tmux ...` を直接叩く。シンプル。依存crate不要。接続のたびにsshプロセス起動。
- **案B: russh (pure Rust SSHライブラリ)** — 永続接続をrust内で管理。高速だけど依存が増える。

**おすすめ: 最初は案A (プロセス経由) で作って、必要なら後で案Bに変える。**

### 5. `agent.rs` — コーディングエージェント制御
tmux操作のラッパー。
- `tmux new-session -d -s <name>` — セッション作成
- `tmux send-keys -t <name> '<prompt>' Enter` — プロンプト送信
- `tmux capture-pane -t <name> -p` — 出力取得
- `tmux kill-session -t <name>` — 強制終了

### 6. `session.rs` — セッション管理
チャンネルごとにアクティブなtmuxセッションを追跡。`/new` でリセット。

### 7. `main.rs` — エントリポイント
tokioランタイム起動、設定読み込み、Discordクライアント開始。

## 設定ファイル (`config.toml`)

```toml
[discord]
token = "DISCORD_BOT_TOKEN"

[[project]]
channel = "1234567890"  # DiscordチャンネルID
name = "project-a"
ssh_host = "vps.example.com"
ssh_user = "root"
ssh_key = "~/.ssh/id_ed25519"
workdir = "/home/user/project-a"
agent = "codex"          # codex | claude | opencode

[[project]]
channel = "9876543210"
name = "project-b"
ssh_host = "vps.example.com"
ssh_user = "root"
ssh_key = "~/.ssh/id_ed25519"
workdir = "/home/user/project-b"
agent = "codex"
```

## ファイル構成

```
src/
├── main.rs       # エントリポイント、tokio起動
├── config.rs     # config.toml パース
├── channel.rs    # serenity Discordクライアント
├── router.rs     # チャンネルID → プロジェクト解決
├── node.rs       # SSH + tmux 操作
├── agent.rs      # Codex制御
└── session.rs    # セッション管理
```

## マイルストーン

### Phase 1 (MVP) — 今日
- [x] プロジェクト初期化
- [ ] config.toml のパース
- [ ] Discordメッセージ受信だけ（echo）
- [ ] SSH経由でtmuxにコマンド送信 + 出力取得
- [ ] Codex起動 → プロンプト送信 → 結果をDiscordに返す
- [ ] チャンネルごとに別プロジェクト

### Phase 2 — 後日
- [ ] `/new` でセッションリセット
- [ ] 長時間タスクのバックグラウンド実行
- [ ] 出力のストリーミング（逐次表示）
- [ ] エラー時のリトライ
- [ ] ControlMasterでSSH接続を使い回す

### Phase 3 — ゆくゆく
- [ ] 複数エージェント対応 (codex/claude/opencode)
- [ ] メモリ/会話履歴の保存
- [ ] Docker/local実行バックエンド
- [ ] マルチVPS対応
