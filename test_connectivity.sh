#!/bin/bash
# Remora connectivity test — Discord不要でSSH/tmux/gitを個別確認
set -e

CONFIG="${REMORA_CONFIG:-config.toml}"

if [ ! -f "$CONFIG" ]; then
    echo "❌ config.toml が見つかりません"
    echo "   config.example.toml をコピーして編集してください:"
    echo "   cp config.example.toml config.toml"
    exit 1
fi

# config.toml から値を抽出する関数
get_config() {
    grep "^$1" "$CONFIG" | sed 's/.*= *"//;s/".*//' | head -1
}

HOST=$(get_config "ssh_host")
USER=$(get_config "ssh_user")
KEY=$(get_config "ssh_key")
WORKDIR=$(get_config "workdir")
AGENT=$(get_config "agent")

echo "🔍 Remora 接続テスト"
echo "========================"
echo "設定: $CONFIG"
echo "ホスト: $USER@$HOST"
echo "鍵: $KEY"
echo "作業ディレクトリ: $WORKDIR"
echo "エージェント: $AGENT"
echo ""

# Test 1: SSH接続
echo "--- Test 1: SSH接続 ---"
if ssh -o StrictHostKeyChecking=accept-new -o BatchMode=yes -i "$KEY" "$USER@$HOST" "echo 'pong'" 2>/dev/null; then
    echo "✅ SSH接続 OK"
else
    echo "❌ SSH接続失敗"
    echo "   以下を確認:"
    echo "   - ssh $USER@$HOST -i $KEY で直接ログインできるか"
    echo "   - authorized_keys に公開鍵が登録されているか"
    echo "   - 鍵ファイルのパーミッション (chmod 600)"
    exit 1
fi
echo ""

# Test 2: tmux
echo "--- Test 2: tmux 基本操作 ---"
TEST_SESSION="remora-test-$$"

# 作成
ssh -i "$KEY" "$USER@$HOST" "tmux new-session -d -s $TEST_SESSION 'echo hello'" && echo "✅ tmux セッション作成 OK" || { echo "❌ tmux セッション作成失敗"; exit 1; }

# 少し待つ
sleep 1

# 出力取得
OUTPUT=$(ssh -i "$KEY" "$USER@$HOST" "tmux capture-pane -t $TEST_SESSION -p -S -" 2>/dev/null)
if echo "$OUTPUT" | grep -q "hello"; then
    echo "✅ tmux 出力取得 OK (内容: $OUTPUT)"
else
    echo "⚠️  tmux 出力が期待と違う: $OUTPUT"
fi

# キー送信
ssh -i "$KEY" "$USER@$HOST" "tmux send-keys -t $TEST_SESSION 'echo world' Enter" && echo "✅ tmux キー送信 OK" || { echo "❌ tmux キー送信失敗"; exit 1; }
sleep 1

# 存在確認
ssh -i "$KEY" "$USER@$HOST" "tmux has-session -t $TEST_SESSION" && echo "✅ tmux 存在確認 OK" || echo "⚠️  tmux セッションが消えている"

# 削除
ssh -i "$KEY" "$USER@$HOST" "tmux kill-session -t $TEST_SESSION" && echo "✅ tmux 削除 OK"
echo ""

# Test 3: Codex/Claude の存在確認
echo "--- Test 3: エージェント確認 ---"
AGENT_CMD="$AGENT"
if ssh -i "$KEY" "$USER@$HOST" "which $AGENT_CMD" 2>/dev/null; then
    AGENT_PATH=$(ssh -i "$KEY" "$USER@$HOST" "which $AGENT_CMD")
    echo "✅ $AGENT_CMD が見つかりました: $AGENT_PATH"
    AGENT_VER=$(ssh -i "$KEY" "$USER@$HOST" "$AGENT_CMD --version 2>/dev/null || echo 'version info unavailable'")
    echo "   バージョン: $AGENT_VER"
else
    echo "⚠️  $AGENT_CMD が見つかりません"
    echo "   VPS上にインストールしてください: npm install -g @openai/codex"
fi
echo ""

# Test 4: 作業ディレクトリ
echo "--- Test 4: 作業ディレクトリ確認 ---"
if ssh -i "$KEY" "$USER@$HOST" "[ -d $WORKDIR ]"; then
    echo "✅ 作業ディレクトリ $WORKDIR は存在します"
    ssh -i "$KEY" "$USER@$HOST" "cd $WORKDIR && git status --short 2>/dev/null && echo '(git repository)' || echo '(not a git repo)'"
else
    echo "❌ 作業ディレクトリ $WORKDIR が存在しません"
    echo "   VPS上に作成してください: ssh $USER@$HOST 'mkdir -p $WORKDIR'"
fi
echo ""

# Test 5: git worktree
echo "--- Test 5: git worktree 確認 ---"
GIT_AVAILABLE=$(ssh -i "$KEY" "$USER@$HOST" "which git" 2>/dev/null && echo "yes" || echo "no")
if [ "$GIT_AVAILABLE" = "yes" ]; then
    echo "✅ git が利用可能です"
    GIT_VER=$(ssh -i "$KEY" "$USER@$HOST" "git --version")
    echo "   バージョン: $GIT_VER"
    
    # worktreeが使えるか確認
    WT_SUPPORT=$(ssh -i "$KEY" "$USER@$HOST" "cd $WORKDIR && git worktree list 2>/dev/null && echo 'yes' || echo 'no'")
    if [ "$WT_SUPPORT" = "yes" ]; then
        echo "✅ git worktree が利用可能です"
    else
        echo "⚠️  git worktree が利用できないか、gitリポジトリではありません"
    fi
else
    echo "⚠️  git がインストールされていません"
fi
echo ""

echo "========================"
echo "✅ 全テスト完了"
echo ""
echo "次のステップ:"
echo "  REMORA_CONFIG=config.toml ./target/release/remora"
echo "  (Discord Botトークンが設定されていれば起動します)"
echo ""
echo "Discordなしでジョブキューの動作を確認するには:"
echo "  cargo test"
