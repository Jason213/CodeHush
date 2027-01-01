#!/bin/bash

# 从固定版本的 BlackHole 源码构建轻码的虚拟麦克风驱动，只构建，不安装。
# 源码按 GPL-3.0 授权，构建时才下载，不放进本仓库。

set -euo pipefail

if [[ $# -ne 2 || "$1" == -* ]]; then
    cat >&2 <<EOF
用法：scripts/build_driver.sh <图标.icns> <输出目录>

在输出目录生成 CodeHushVirtualMic.driver，用临时签名。需要 Xcode。
EOF
    exit 2
fi

TAG="v0.7.1"
COMMIT="e2b22aaaba4e507a097131704bf96dabc004d9cf"
NAME="CodeHushVirtualMic"
ID="com.codehush.virtual-mic-driver"
UPSTREAM_FACTORY="e395c745-4eea-4d94-bb92-46224221047c"
FACTORY="26f9c682-8997-4bce-9400-d98463139e70"

ICON="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
mkdir -p "$2"
OUT="$(cd "$2" && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

git -c advice.detachedHead=false clone --quiet --depth 1 --branch "$TAG" \
    https://github.com/ExistentialAudio/BlackHole.git "$WORK_DIR/src"
if [[ "$(git -C "$WORK_DIR/src" rev-parse HEAD)" != "$COMMIT" ]]; then
    echo "错误：BlackHole $TAG 的提交和固定的不一致，已停止" >&2
    exit 1
fi

# 采样率固定为 48 kHz，免得读取声音的应用把它改掉。
xcodebuild -quiet -project "$WORK_DIR/src/BlackHole.xcodeproj" -target BlackHole -configuration Release \
    CONFIGURATION_BUILD_DIR="$WORK_DIR/products" PRODUCT_NAME="$NAME" PRODUCT_BUNDLE_IDENTIFIER="$ID" \
    MACOSX_DEPLOYMENT_TARGET=12.3 ONLY_ACTIVE_ARCH=NO CODE_SIGNING_ALLOWED=NO \
    GCC_PREPROCESSOR_DEFINITIONS="\$GCC_PREPROCESSOR_DEFINITIONS
    kDriver_Name=\\\"$NAME\\\" kPlugIn_BundleID=\\\"$ID\\\" kPlugIn_Icon=\\\"$NAME.icns\\\"
    kManufacturer_Name=\\\"CodeHush\\\" kHas_Driver_Name_Format=false kDevice_Name=\\\"轻码\\\"
    kDevice_HasInput=true kDevice_HasOutput=false kDevice2_HasInput=false kDevice2_HasOutput=true
    kNumber_Of_Channels=2 kSampleRates=48000"

DRIVER="$WORK_DIR/products/$NAME.driver"
# 工厂标识不换，就不能和 BlackHole 同时安装。
sed -i '' "s/$UPSTREAM_FACTORY/$FACTORY/g" "$DRIVER/Contents/Info.plist"
grep -q "$FACTORY" "$DRIVER/Contents/Info.plist"
# 修改版不能用 BlackHole 的图标。
rm -f "$DRIVER/Contents/Resources/BlackHole.icns"
cp "$ICON" "$DRIVER/Contents/Resources/$NAME.icns"
[[ -s "$DRIVER/Contents/Resources/LICENSE" ]] || cp "$WORK_DIR/src/LICENSE" "$DRIVER/Contents/Resources/"
codesign --force --sign - "$DRIVER"
codesign --verify --strict "$DRIVER"
rm -rf "${OUT:?}/$NAME.driver"
mv "$DRIVER" "$OUT/"
echo "已生成：$OUT/$NAME.driver"
