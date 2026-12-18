#!/bin/sh
# 安装 / 卸载 / 查看每天定时刷新的 launchd 用户代理（macOS）。
#
# 用法：
#   scripts/launchd.sh install [HH:MM]   安装并立即启动（默认每天 08:00；启动即刷新一帧）
#   scripts/launchd.sh uninstall         停止并移除
#   scripts/launchd.sh status            查看运行状态与最近日志
#   scripts/launchd.sh plist [HH:MM]     只打印将写入的 plist，不安装
#
# 可选环境变量：
#   CHINADAILY_DEVICE_TARGET   设备 IPv4 / 12 位设备 ID；省略则自动发现局域网内唯一设备
#   CHINADAILY_LAYOUT          standard（默认）| large
#
# 注意：daemon 运行期间独占设备连接，其他推屏程序连不上这台设备（见 README）。
set -eu

LABEL=com.chinadaily.ink
PROJECT="$(cd "$(dirname "$0")/.." && pwd)"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
DOMAIN="gui/$(id -u)"
BINARY="$PROJECT/target/release/chinadaily-ink"
LOG="$PROJECT/chinadaily-ink"

check_time() {
    case "$1" in
        [0-9]:[0-9][0-9] | [0-9][0-9]:[0-9][0-9]) ;;
        *) echo "时刻应为 HH:MM（24 小时制），收到：$1" >&2; exit 2 ;;
    esac
    hour="${1%%:*}"
    minute="${1##*:}"
    if [ "$((10#$hour))" -gt 23 ] || [ "$((10#$minute))" -gt 59 ]; then
        echo "时刻应为 HH:MM（24 小时制），收到：$1" >&2
        exit 2
    fi
}

generate() {
    extra=""
    if [ -n "${CHINADAILY_DEVICE_TARGET:-}" ]; then
        extra="$extra
        <string>--target</string>
        <string>$CHINADAILY_DEVICE_TARGET</string>"
    fi
    if [ -n "${CHINADAILY_LAYOUT:-}" ]; then
        extra="$extra
        <string>--layout</string>
        <string>$CHINADAILY_LAYOUT</string>"
    fi
    cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>$LABEL</string>
    <key>ProgramArguments</key>
    <array>
        <string>$BINARY</string>
        <string>--daemon</string>
        <string>--daily</string>
        <string>$1</string>$extra
    </array>
    <key>WorkingDirectory</key>
    <string>$PROJECT</string>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>$LOG.log</string>
    <key>StandardErrorPath</key>
    <string>$LOG.err.log</string>
</dict>
</plist>
EOF
}

case "${1:-}" in
    install)
        time="${2:-08:00}"
        check_time "$time"
        if [ ! -x "$BINARY" ]; then
            echo "找不到可执行文件 $BINARY，请先运行：cargo build --release" >&2
            exit 1
        fi
        mkdir -p "$(dirname "$PLIST")"
        generate "$time" > "$PLIST"
        launchctl bootout "$DOMAIN/$LABEL" 2>/dev/null || true
        launchctl bootstrap "$DOMAIN" "$PLIST"
        echo "已安装并启动 ${LABEL}：每天 $time 刷新。日志：$LOG.err.log"
        ;;
    uninstall)
        launchctl bootout "$DOMAIN/$LABEL" 2>/dev/null || true
        rm -f "$PLIST"
        echo "已停止并移除 ${LABEL}"
        ;;
    status)
        if launchctl print "$DOMAIN/$LABEL" >/dev/null 2>&1; then
            launchctl print "$DOMAIN/$LABEL" | grep -E "state =|pid =|last exit code" || true
        else
            echo "$LABEL 未加载"
        fi
        if [ -f "$LOG.err.log" ]; then
            echo "--- 最近日志（$LOG.err.log）---"
            tail -n 10 "$LOG.err.log"
        fi
        ;;
    plist)
        time="${2:-08:00}"
        check_time "$time"
        generate "$time"
        ;;
    *)
        echo "用法：$0 install [HH:MM] | uninstall | status | plist [HH:MM]" >&2
        exit 2
        ;;
esac
