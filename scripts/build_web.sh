#!/bin/bash

# 生成网页版：把手机应用打成网页，放进 Mac 应用的资源里，由 Mac 上的轻码提供给浏览器。

set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MOBILE_DIR="$PROJECT_DIR/apps/mobile"
OUTPUT="$PROJECT_DIR/apps/mac/web"
TOOLS="$PROJECT_DIR/target/web-tools"
# 要和 apps/mobile/Cargo.toml 里的 wasm-bindgen 一致，否则打不出来。
BINDGEN_VERSION="0.2.129"

usage() {
    cat <<EOF
用法：scripts/build_web.sh

把手机应用打成网页，放到 apps/mac/web(不进仓库)。打包 Mac 应用时会先运行它。

需要：
  rustup target add wasm32-unknown-unknown
  brew install llvm
第一次运行会在 target/web-tools 里编译 wasm-bindgen 命令行工具 $BINDGEN_VERSION，不影响你装的其他版本。
EOF
}

# 用花括号包住，bash 会先读完再执行：运行期间脚本被改动(例如更新代码)也不受影响。
{
    case "${1:-}" in
        "") ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac

    # 苹果自带的 clang 编不出 wasm，要用 Homebrew 的。
    LLVM="$(brew --prefix llvm 2>/dev/null || true)/bin"
    if [[ ! -x "$LLVM/clang" ]]; then
        echo "缺少编译网页用的 clang，请先运行：brew install llvm" >&2
        exit 1
    fi
    if [[ ! -d "$(rustc --print sysroot)/lib/rustlib/wasm32-unknown-unknown" ]]; then
        echo "缺少网页的编译目标，请先运行：rustup target add wasm32-unknown-unknown" >&2
        exit 1
    fi

    # PATH 里可能有同名的 cc，编译本机工具固定用系统的。
    export CC=/usr/bin/cc CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER=/usr/bin/cc CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER=/usr/bin/cc
    export CC_wasm32_unknown_unknown="$LLVM/clang" AR_wasm32_unknown_unknown="$LLVM/llvm-ar"
    export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

    if [[ "$("$TOOLS/bin/wasm-bindgen" --version 2>/dev/null || true)" != "wasm-bindgen $BINDGEN_VERSION" ]]; then
        echo "正在编译 wasm-bindgen 命令行工具(只有第一次需要)…"
        cargo install wasm-bindgen-cli --version "$BINDGEN_VERSION" --locked --root "$TOOLS"
    fi
    export NSH_WASM_BINDGEN="$TOOLS/bin/wasm-bindgen"

    WORK_DIR="$(mktemp -d)"
    trap 'rm -rf "$WORK_DIR"' EXIT
    (cd "$MOBILE_DIR" && nice -n 15 nsh package --target web --out "$WORK_DIR")

    SITE="$(find "$WORK_DIR" -name index.html -maxdepth 2 -exec dirname {} \;)"
    if [[ -z "$SITE" ]]; then
        echo "没有生成网页" >&2
        exit 1
    fi
    # 页面是中文的，读屏和浏览器的翻译提示据此判断；改过的页面不能再用原来压缩好的那份。
    sed -i '' 's/<html lang="en">/<html lang="zh-Hans">/' "$SITE/index.html"
    rm -f "$SITE/index.html.br"
    cp "$MOBILE_DIR/web/sw.js" "$SITE/"
    # 支持网页版的浏览器都收 Brotli，不带 gzip 那份，安装包小几 MB。
    find "$SITE" -name '*.gz' -delete
    rm -rf "$OUTPUT"
    mv "$SITE" "$OUTPUT"
    echo "已生成：$OUTPUT ($(du -sh "$OUTPUT" | cut -f1))"
    exit
}
