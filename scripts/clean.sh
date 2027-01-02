#!/bin/bash

# 清理编译缓存。Cargo 不会删掉旧的：改一次依赖、换一次分支就多留一份，几天就能攒到上百 GB。

set -euo pipefail

# 要真实路径：lsof 给出的目录不含软链接。
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"

# 编译缓存一共超过多少 GB，安装和打包以后就自动清理。
LIMIT=40

usage() {
    cat <<EOF
用法：scripts/clean.sh [--all | --auto]

  不带参数  清掉开发和测试用的缓存。安装和打包用的是另一份，留着，下次安装不会变慢
  --all     全部清掉，下次安装和打包要从头编译
  --auto    缓存一共超过 $LIMIT GB 才清：先清开发和测试用的，还超过就全部清掉。install.sh 和 package.sh 做完以后会这样运行

核心和三个应用的缓存是分开的，这里一起清。有 cargo 或 nsh 正在这个项目里运行时不清，免得弄坏正在进行的编译。
EOF
}

# 各处缓存一共占多少，单位 KB。还没有编译过的目录不存在，du 会算失败，不理会。
used() {
    { du -skc "$ROOT"/target "$ROOT"/apps/*/target 2>/dev/null || true; } | awk 'END { print $1 }'
}

# 有没有 cargo 或 nsh 正在这个项目里运行：看它们的当前目录。`cargo clean` 自己不会等别的编译结束。
# 两个命令只找到一个时 lsof 也算失败，所以只看它的输出。
busy() {
    { lsof -a -d cwd -c cargo -c nsh -Fn 2>/dev/null || true; } |
        awk -v root="n$ROOT" '$0 == root || index($0, root "/") == 1 { found = 1 } END { exit !found }'
}

# 用花括号包住，bash 会先读完再执行：运行期间脚本被改动(例如更新代码)也不受影响。
{
    # 匹配不到的通配符不留下来。
    shopt -s nullglob
    case "${1:-}" in
        "" | --all | --auto) ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac

    BEFORE="$(used)"
    [[ "${1:-}" != --auto ]] || ((BEFORE > LIMIT * 1048576)) || exit 0
    if busy; then
        echo "编译缓存有 $((BEFORE / 1048576)) GB。有 cargo 或 nsh 正在这个项目里运行，这次不清，等它结束后运行 scripts/clean.sh" >&2
        exit 1
    fi
    rm -rf "$ROOT"/target/debug "$ROOT"/apps/*/target/debug "$ROOT"/apps/*/target/*/debug
    AFTER="$(used)"
    if [[ "${1:-}" == --all ]] ||
        { [[ "${1:-}" == --auto ]] && ((AFTER > LIMIT * 1048576)); }; then
        for app in "" apps/mac apps/mobile apps/desktop; do
            (cd "$ROOT/$app" && cargo clean --quiet)
        done
        AFTER="$(used)"
    fi
    echo "已清理编译缓存：$((BEFORE / 1048576)) GB → $((AFTER / 1048576)) GB"
    exit
}
