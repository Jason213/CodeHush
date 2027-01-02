#!/bin/bash

# 按当前代码编译，装到这台 Mac 或连着的手机上。给开发者自己用，发布的安装包由 package.sh 打。

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LOCAL_ENV="$ROOT/scripts/local.env"

usage() {
    cat <<EOF
用法：scripts/install.sh <mac|desktop|android|iphone>

  mac      轻码：替换“应用程序”里的那一份并重新打开。不安装虚拟麦克风驱动，第一次请用 package.sh 打的安装包
  desktop  “轻码会话”：同上，没有驱动
  android  连着的 Android 手机，用数据线或无线调试都可以
  iphone   连着的 iPhone，要有自己的开发证书和描述文件

覆盖安装会保留配对和设置。编译缓存攒得太多时，装好以后会清理，见 scripts/clean.sh --help。

本机的设置写在 scripts/local.env 里，它不入库，package.sh 也不读它：
  CH_SIGN_IDENTITY   签名证书的名称或指纹，可用的见 security find-identity -v -p codesigning。
                     不设置时 Mac 应用用临时签名，每次装完都要重新允许“辅助功能”
  CH_IOS_PROFILE     iPhone 用的描述文件(.mobileprovision)的路径，要登记过这台手机
  ANDROID_HOME       Android SDK 的目录
EOF
}

fail() {
    echo "错误：$1" >&2
    exit 1
}

# 可执行文件在 <应用包> 里的进程号。语言环境不是 UTF-8 时 ps 会把中文路径转义，所以在这里固定。
running() {
    LC_ALL=en_US.UTF-8 ps -axo pid=,comm= | awk -v dir="$1/Contents/MacOS/" \
        '{ pid = $1; sub(/^ *[0-9]+ +/, ""); if (index($0, dir) == 1) print pid }'
}

# 请 <应用包> 退出并等它结束：新旧两份同时运行会争用同一份数据和端口。
quit() {
    local pids _
    pids="$(running "$1")"
    [[ -n "$pids" ]] || return 0
    # shellcheck disable=SC2086
    kill $pids
    for _ in {1..50}; do
        [[ -n "$(running "$1")" ]] || return 0
        sleep 0.2
    done
    fail "$1 没有退出，请手动退出后再运行"
}

# 确认只连着一台手机：<设备清单，每行一台> <怎么称呼>。
only_one() {
    [[ -n "$1" ]] || fail "没有找到 $2。请用数据线或无线调试连接、解锁，并允许这台电脑调试"
    [[ "$1" != *$'\n'* ]] || fail "连着不止一台 $2，请只留下要安装的那台"
}

# 编译并替换一个 Mac 应用：<应用目录>。编译成功之后才动正在运行的那一份。
install_mac_app() {
    local name target as=""
    name="$(jq -r .name "$ROOT/apps/$1/nsh.json")"
    target="/Applications/$name.app"
    [[ -n "${CH_SIGN_IDENTITY:-}" ]] ||
        echo "没有设置 CH_SIGN_IDENTITY，用临时签名，装好后要重新允许“辅助功能”"

    [[ "$1" != mac ]] || "$ROOT/scripts/build_web.sh"
    (cd "$ROOT/apps/$1" && nsh package --target macos --sign "${CH_SIGN_IDENTITY:--}" --out "$WORK_DIR/out")
    if [[ -e "$target" && ! -w "$target" ]]; then
        echo "现在的 $target 是用安装包装的，替换它要输入这台 Mac 的登录密码"
        sudo -v
        as=sudo
    fi
    rm -rf "$target.new"
    ditto "$WORK_DIR/out/$name.app" "$target.new"
    $as rm -rf "$target.old"
    quit "$target"
    # 旧的先挪到一边：新的换不上或打不开时放回去，不会两份都没有。
    [[ ! -e "$target" ]] || $as mv "$target" "$target.old"
    if ! mv "$target.new" "$target" || ! open "$target"; then
        rm -rf "$target"
        [[ -e "$target.old" ]] || fail "新版打不开，已经删掉"
        $as mv "$target.old" "$target"
        open "$target"
        fail "新版打不开，已经换回原来的"
    fi
    $as rm -rf "$target.old"
    echo "已安装并打开：$target"
}

# 连着的 Android 手机，每台一行，输出连接的名称：<adb 的路径>。
# 同一台手机可以有几条连接(数据线加无线，或无线调试自动连了两次)，按手机的序列号只留一条；
# 读不到序列号的连接各算一台，宁可停下也不装错手机。
android_phones() {
    local link serial
    # 按制表符分列：无线调试的连接名里可能有空格，例如 adb-… (2)._adb-tls-connect._tcp。
    "$1" devices | awk -F '\t' '$2 == "device" && $1 !~ /^emulator-/ { print $1 }' |
        while IFS= read -r link; do
            # adb shell 会读走标准输入，不隔开的话后面几条连接就读不到了。
            serial="$("$1" -s "$link" shell getprop ro.serialno </dev/null)" || serial=""
            printf '%s\t%s\n' "${serial:-$link}" "$link"
        done | awk -F '\t' '!seen[$1]++ { print $2 }'
}

install_android() {
    local adb phone
    adb="${ANDROID_HOME:?没有设置 Android SDK 的目录}/platform-tools/adb"
    phone="$(android_phones "$adb")"
    only_one "$phone" "Android 手机"
    "$ROOT/scripts/package.sh" android
    "$adb" -s "$phone" install -r \
        "$ROOT/dist/CodeHush-$(jq -r .version "$ROOT/apps/mobile/nsh.json")-android-arm64.apk"
}

install_iphone() {
    local phone
    [[ -n "${CH_SIGN_IDENTITY:-}" && -f "${CH_IOS_PROFILE:-}" ]] ||
        fail "iPhone 上的应用必须签名，请先在 scripts/local.env 里设置 CH_SIGN_IDENTITY 和 CH_IOS_PROFILE"
    xcrun devicectl list devices --json-output "$WORK_DIR/devices.json" >/dev/null
    phone="$(jq -r '.result.devices[]
        | select(.hardwareProperties | .platform == "iOS" and .reality == "physical")
        | select(.connectionProperties.tunnelState != "unavailable")
        | .hardwareProperties.udid' "$WORK_DIR/devices.json")"
    only_one "$phone" "iPhone"
    (cd "$ROOT/apps/mobile" && nsh package --target ios \
        --sign "$CH_SIGN_IDENTITY" --profile "$CH_IOS_PROFILE" --out "$WORK_DIR/out")
    unzip -q "$WORK_DIR"/out/*.ipa -d "$WORK_DIR/unpacked"
    xcrun devicectl device install app --device "$phone" "$WORK_DIR"/unpacked/Payload/*.app
}

# 用花括号包住，bash 会先读完再执行：运行期间脚本被改动(例如更新代码)也不受影响。
{
    case "${1:-}" in
        mac | desktop) ACTION=(install_mac_app "$1") ;;
        android | iphone) ACTION=("install_$1") ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac

    if [[ -f "$LOCAL_ENV" ]]; then
        set -a
        # shellcheck source=/dev/null
        source "$LOCAL_ENV"
        set +a
    fi
    WORK_DIR="$(mktemp -d)"
    trap 'rm -rf "$WORK_DIR"' EXIT
    "${ACTION[@]}"
    # 顺手清一清编译缓存，免得越攒越多。应用已经装好了，没清成也不算安装失败。
    "$ROOT/scripts/clean.sh" --auto || true
    exit
}
