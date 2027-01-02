#!/bin/bash

# 打各端的安装包，放到 dist 目录。GitHub 上的发布构建和本机打包用的是同一个脚本。

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST="$ROOT/dist"

usage() {
    cat <<EOF
用法：scripts/package.sh <mac|desktop|android|ios>

  mac      轻码的 pkg，带网页版和虚拟麦克风驱动
  desktop  “轻码会话”的 pkg
  android  arm64 的 apk
  ios      没有签名的 ipa，要自己签名后才能安装

需要 nsh 0.11.0、jq 和 Rust；各端还要的东西见 README.md 的“自己编译”。

不需要任何证书。可以用环境变量换成自己的：
  CH_SIGN_IDENTITY         Mac 应用的签名证书，缺省用临时签名
  CH_KEYSTORE              apk 的签名密钥库，缺省用本机的调试密钥
  CH_KEYSTORE_ALIAS        密钥库里的密钥名称
  NSH_KEYSTORE_PASSWORD    密钥库的密码
EOF
}

fail() {
    echo "错误：$1" >&2
    exit 1
}

# 读取应用配置里的一项：<应用目录> <名称>。
config() {
    jq -r ".$2" "$ROOT/apps/$1/nsh.json"
}

# 编译 Mac 应用(两种处理器)，把应用包的路径放进 BUILT：<应用目录>。
build_mac_app() {
    (cd "$ROOT/apps/$1" && nsh package --target macos --arch universal \
        --sign "${CH_SIGN_IDENTITY:--}" --out "$WORK_DIR/out")
    BUILT="$WORK_DIR/out/$(config "$1" name).app"
    [[ -d "$BUILT" ]] || fail "打包没有产出应用"
    # 许可说明必须随应用一起发出去。
    [[ -n "$(find "$BUILT" -name THIRD-PARTY-NOTICES.md -size +0)" ]] || fail "应用里没有第三方许可"
}

package_mac() {
    local pkg="$ROOT/deploy/mac/pkg" icon
    "$ROOT/scripts/build_web.sh"
    build_mac_app mac
    [[ -f "$BUILT/Contents/Resources/nsh/assets/web/index.html" ]] || fail "应用里没有网页版"
    icon="$BUILT/Contents/Resources/AppIcon.icns"
    "$ROOT/scripts/build_driver.sh" "$icon" "$WORK_DIR/driver"

    # 安装器窗口左下角的应用图标：按 2 倍屏输出，四周留白，不贴着窗口边。
    cp -R "$pkg/resources" "$WORK_DIR/resources"
    sips -s format png -z 224 224 "$icon" --out "$WORK_DIR/icon.png" >/dev/null
    sips -p 260 260 -s dpiWidth 144 -s dpiHeight 144 "$WORK_DIR/icon.png" \
        --out "$WORK_DIR/resources/background.png" >/dev/null

    # 用 --component 而不是 --root：后者会把“应用程序”等系统目录的权限也写进安装包。
    mkdir "$WORK_DIR/packages"
    pkgbuild --quiet --component "$WORK_DIR/driver/CodeHushVirtualMic.driver" \
        --install-location /Library/Audio/Plug-Ins/HAL "$WORK_DIR/packages/driver.pkg"
    pkgbuild --quiet --component "$BUILT" --install-location /Applications --scripts "$pkg/scripts" \
        "$WORK_DIR/packages/app.pkg"
    OUTPUT="$DIST/CodeHush-$VERSION-macos.pkg"
    productbuild --quiet --distribution "$pkg/distribution.xml" --resources "$WORK_DIR/resources" \
        --package-path "$WORK_DIR/packages" "$OUTPUT"
}

package_desktop() {
    build_mac_app desktop
    mkdir "$WORK_DIR/root"
    mv "$BUILT" "$WORK_DIR/root/"
    # 固定装到“应用程序”：默认会去更新别处同标识的应用，比如编译目录里的那一份。
    pkgbuild --quiet --analyze --root "$WORK_DIR/root" "$WORK_DIR/component.plist"
    plutil -replace 0.BundleIsRelocatable -bool false "$WORK_DIR/component.plist"
    OUTPUT="$DIST/CodeHush-Sessions-$VERSION-macos.pkg"
    pkgbuild --quiet --root "$WORK_DIR/root" --component-plist "$WORK_DIR/component.plist" \
        --identifier "$(config desktop id)" --version "$VERSION" \
        --install-location /Applications --scripts "$ROOT/deploy/desktop/scripts" "$OUTPUT"
}

package_android() {
    local signing=()
    [[ -d "${ANDROID_HOME:-}" ]] || fail "要设置 ANDROID_HOME，指向 Android SDK 的目录"
    if [[ -n "${CH_KEYSTORE:-}" ]]; then
        signing=(--keystore "$CH_KEYSTORE" --key-alias "${CH_KEYSTORE_ALIAS:?没有给出密钥名称}")
    else
        echo "没有给出签名密钥，用本机的调试密钥：换一台电脑打的包不能覆盖安装"
    fi
    (cd "$ROOT/apps/mobile" && nsh package --target android --abi arm64-v8a \
        ${signing[@]+"${signing[@]}"} --out "$WORK_DIR/out")
    OUTPUT="$DIST/CodeHush-$VERSION-android-arm64.apk"
    mv "$WORK_DIR"/out/*.apk "$OUTPUT"
}

package_ios() {
    (cd "$ROOT/apps/mobile" && nsh package --target ios --out "$WORK_DIR/out")
    mkdir "$WORK_DIR/Payload"
    mv "$WORK_DIR"/out/*.app "$WORK_DIR/Payload/"
    OUTPUT="$DIST/CodeHush-$VERSION-ios-unsigned.ipa"
    rm -f "$OUTPUT"
    (cd "$WORK_DIR" && zip -qry "$OUTPUT" Payload)
}

# 用花括号包住，bash 会先读完再执行：运行期间脚本被改动(例如更新代码)也不受影响。
{
    case "${1:-}" in
        mac | desktop) APP="$1" ;;
        android | ios) APP="mobile" ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac

    for tool in nsh jq cargo; do
        command -v "$tool" >/dev/null || fail "没有安装 $tool"
    done
    VERSION="$(config "$APP" version)"
    WORK_DIR="$(mktemp -d)"
    trap 'rm -rf "$WORK_DIR"' EXIT
    mkdir -p "$DIST"
    "package_$1"
    echo "已生成：$OUTPUT ($(du -h "$OUTPUT" | cut -f1))"
    # 顺手清一清编译缓存，免得越攒越多。安装包已经打好了，没清成也不算失败。
    "$ROOT/scripts/clean.sh" --auto || true
    exit
}
