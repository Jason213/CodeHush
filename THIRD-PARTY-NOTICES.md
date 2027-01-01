# 第三方素材与许可

## Lucide 图标

手机应用和 Mac 主窗口界面里的线条图标取自 [Lucide](https://lucide.dev)，线宽由 2 调为 1.8，文件在 `apps/mobile/assets/`：

| 本仓库的文件 | Lucide 的图标 |
| --- | --- |
| `agent.svg` | bot |
| `back.svg` | chevron-left |
| `bell.svg` | bell-ring |
| `check.svg` | check |
| `cloud.svg` | cloud |
| `expand.svg` | maximize-2 |
| `folder.svg` | folder |
| `gear.svg` | settings |
| `keyboard.svg` | keyboard |
| `laptop.svg` | laptop-minimal |
| `link.svg` | link |
| `mic.svg` | mic |
| `more.svg` | ellipsis |
| `plus.svg` | plus |
| `return.svg` | corner-down-left |
| `right.svg` | chevron-right |
| `scan.svg` | scan-line |
| `search.svg` | search |
| `terminal.svg` | terminal |
| `up.svg` | chevron-up |
| `wifi.svg` | wifi |
| `wifi-off.svg` | wifi-off |

“轻码会话”用同一套图标，`apps/desktop/assets/` 里的 SVG 除下面说明的以外都与上表同名文件相同。

Mac 主窗口用同一套图标，文件在 `apps/mac/assets/`：`gear.svg`、`laptop.svg`、`link.svg`、`mic.svg` 与上表相同，另有：

| 本仓库的文件 | Lucide 的图标 |
| --- | --- |
| `copy.svg` | copy |
| `globe.svg` | globe |
| `phone.svg` | smartphone |
| `refresh.svg` | refresh-cw |
| `terminal.svg` | square-terminal |

下面这些是本项目自己画的，不属于 Lucide：`apps/mobile/assets/` 和 `apps/mac/assets/` 下的 `devices.svg`；`apps/desktop/assets/` 下的 `laptop.svg`；`apps/mobile/assets/` 和 `apps/desktop/assets/` 下的四个方向键(`arrow-*.svg`)、`send.svg`；`apps/mobile/assets/` 下的 `listening.svg`；`apps/mac/assets/` 下的四个菜单栏图标(`menubar-*.svg`)。

Lucide 的许可原文：

```text
ISC License

Copyright (c) 2026 Lucide Icons and Contributors

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

---

The following Lucide icons are derived from the Feather project:

airplay, alert-circle, alert-octagon, alert-triangle, aperture, arrow-down-circle, arrow-down-left, arrow-down-right, arrow-down, arrow-left-circle, arrow-left, arrow-right-circle, arrow-right, arrow-up-circle, arrow-up-left, arrow-up-right, arrow-up, at-sign, calendar, cast, check, chevron-down, chevron-left, chevron-right, chevron-up, chevrons-down, chevrons-left, chevrons-right, chevrons-up, circle, clipboard, clock, code, columns, command, compass, corner-down-left, corner-down-right, corner-left-down, corner-left-up, corner-right-down, corner-right-up, corner-up-left, corner-up-right, crosshair, database, divide-circle, divide-square, dollar-sign, download, external-link, feather, frown, hash, headphones, help-circle, info, italic, key, layout, life-buoy, link-2, link, loader, lock, log-in, log-out, maximize, meh, minimize, minimize-2, minus-circle, minus-square, minus, monitor, moon, more-horizontal, more-vertical, move, music, navigation-2, navigation, octagon, pause-circle, percent, plus-circle, plus-square, plus, power, radio, rss, search, server, share, shopping-bag, sidebar, smartphone, smile, square, table-2, tablet, target, terminal, trash-2, trash, triangle, tv, type, upload, x-circle, x-octagon, x-square, x, zoom-in, zoom-out

The MIT License (MIT) (for the icons listed above)

Copyright (c) 2013-present Cole Bemis

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## 虚拟麦克风驱动

Mac 安装包里的 `CodeHushVirtualMic.driver` 是 [BlackHole](https://github.com/ExistentialAudio/BlackHole) 的修改版，版权归 Existential Audio Inc. 所有，按 GNU GPL 第 3 版授权，许可全文在驱动包的 `Contents/Resources/LICENSE`。它是独立的程序，轻码只通过 CoreAudio 使用它。

对应的源码是 BlackHole `v0.7.1`，提交 `e2b22aaaba4e507a097131704bf96dabc004d9cf`。修改都在构建参数和打包步骤里，没有改动源文件，构建脚本是 `scripts/build_driver.sh`：

- 设备名称改为“轻码”，只发布一个输入设备和一个隐藏的输出设备，双声道，固定 48 kHz。
- 更换了包标识、插件工厂的 UUID 和图标，可以与 BlackHole 同时安装。

运行 `scripts/build_driver.sh` 可以重新构建，需要 Xcode。

## Iosevka 字体

终端画面的字体 `IosevkaFixed-Regular.ttf`(在 `apps/mobile/assets/` 和 `apps/desktop/assets/`，两处相同)取自 [Iosevka](https://github.com/be5invis/Iosevka) `v34.10.0` 的 Iosevka Fixed，只保留了终端里用得到的字符，并把行的上下高度由 0.965 和 0.285 改成 1 和 0.25：总高度不变，但在常用字号下是整数，iOS 就不会给每行多加 1 点而让表格的竖线断开。另外清掉了标明“轮廓有重叠”的标记，浏览器的字体检查不接受它。字形没有改动。中文不在里面，由系统字体显示。用下面的命令可以从原字体重新生成，需要 Python 的 `fonttools`。

```sh
pyftsubset IosevkaFixed-Regular.ttf --layout-features='' --name-IDs='*' --no-hinting \
    --output-file=apps/mobile/assets/IosevkaFixed-Regular.ttf \
    --unicodes=U+0020-007E,U+00A0-024F,U+0370-03FF,U+0400-04FF,U+2000-206F,U+20A0-20BF,U+2100-214F,U+2190-21FF,U+2200-22FF,U+2300-23FF,U+2500-259F,U+25A0-25FF,U+2600-26FF,U+2700-27BF,U+2800-28FF,U+29C9,U+2B00-2BFF,U+E0A0-E0B3,U+FFFD
python3 - <<'EOF'
from fontTools.ttLib import TTFont
path = "apps/mobile/assets/IosevkaFixed-Regular.ttf"
font = TTFont(path)
em, hhea, os2 = font["head"].unitsPerEm, font["hhea"], font["OS/2"]
hhea.ascent = os2.sTypoAscender = em
hhea.descent = os2.sTypoDescender = -em // 4
hhea.lineGap = os2.sTypoLineGap = 0
font.save(path)
EOF
python3 scripts/fix_font.py apps/mobile/assets/IosevkaFixed-Regular.ttf apps/mobile/assets/IosevkaFixed-Regular.ttf
```

许可是 SIL Open Font License 1.1：

```text
Copyright (c) 2015-2026, Renzhi Li (aka. Belleve Invis, belleve@typeof.net)

This Font Software is licensed under the SIL Open Font License, Version 1.1.

This license is copied below, and is also available with a FAQ at:
http://scripts.sil.org/OFL

--------------------------


SIL Open Font License v1.1
====================================================


Preamble
----------

The goals of the Open Font License (OFL) are to stimulate worldwide
development of collaborative font projects, to support the font creation
efforts of academic and linguistic communities, and to provide a free and
open framework in which fonts may be shared and improved in partnership
with others.

The OFL allows the licensed fonts to be used, studied, modified and
redistributed freely as long as they are not sold by themselves. The
fonts, including any derivative works, can be bundled, embedded,
redistributed and/or sold with any software provided that any reserved
names are not used by derivative works. The fonts and derivatives,
however, cannot be released under any other type of license. The
requirement for fonts to remain under this license does not apply
to any document created using the fonts or their derivatives.


Definitions
-------------

`"Font Software"` refers to the set of files released by the Copyright
Holder(s) under this license and clearly marked as such. This may
include source files, build scripts and documentation.

`"Reserved Font Name"` refers to any names specified as such after the
copyright statement(s).

`"Original Version"` refers to the collection of Font Software components as
distributed by the Copyright Holder(s).

`"Modified Version"` refers to any derivative made by adding to, deleting,
or substituting -- in part or in whole -- any of the components of the
Original Version, by changing formats or by porting the Font Software to a
new environment.

`"Author"` refers to any designer, engineer, programmer, technical
writer or other person who contributed to the Font Software.


Permission & Conditions
------------------------

Permission is hereby granted, free of charge, to any person obtaining
a copy of the Font Software, to use, study, copy, merge, embed, modify,
redistribute, and sell modified and unmodified copies of the Font
Software, subject to the following conditions:

1. Neither the Font Software nor any of its individual components,
   in Original or Modified Versions, may be sold by itself.

2. Original or Modified Versions of the Font Software may be bundled,
   redistributed and/or sold with any software, provided that each copy
   contains the above copyright notice and this license. These can be
   included either as stand-alone text files, human-readable headers or
   in the appropriate machine-readable metadata fields within text or
   binary files as long as those fields can be easily viewed by the user.

3. No Modified Version of the Font Software may use the Reserved Font
   Name(s) unless explicit written permission is granted by the corresponding
   Copyright Holder. This restriction only applies to the primary font name as
   presented to the users.

4. The name(s) of the Copyright Holder(s) or the Author(s) of the Font
   Software shall not be used to promote, endorse or advertise any
   Modified Version, except to acknowledge the contribution(s) of the
   Copyright Holder(s) and the Author(s) or with their explicit written
   permission.

5. The Font Software, modified or unmodified, in part or in whole,
   must be distributed entirely under this license, and must not be
   distributed under any other license. The requirement for fonts to
   remain under this license does not apply to any document created
   using the Font Software.



Termination
-----------

This license becomes null and void if any of the above conditions are
not met.


    DISCLAIMER

    THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
    EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO ANY WARRANTIES OF
    MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT
    OF COPYRIGHT, PATENT, TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL THE
    COPYRIGHT HOLDER BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
    INCLUDING ANY GENERAL, SPECIAL, INDIRECT, INCIDENTAL, OR CONSEQUENTIAL
    DAMAGES, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
    FROM, OUT OF THE USE OR INABILITY TO USE THE FONT SOFTWARE OR FROM
    OTHER DEALINGS IN THE FONT SOFTWARE.
```

## 应用图标

`apps/mobile/icon.svg`、`apps/mobile/icon-foreground.svg`、`apps/mobile/icon-monochrome.svg`(以及由后两张导出的同名 PNG)和 `apps/mac/icon.svg`、`apps/desktop/icon.svg` 是本项目自己画的。

## Rust 依赖

各应用用到的 Rust 库，名称、版本和许可原文由 `scripts/licenses.py` 从依赖清单生成，随每次发布提供(`THIRD-PARTY-LICENSES.txt`)。

## 商标

Claude、Claude Code 是 Anthropic 的商标，Codex 是 OpenAI 的商标，Tailscale 是 Tailscale Inc. 的商标，cmux 属于它的作者。本项目只用这些名称说明与哪些软件配合使用，与它们没有关联，也没有得到它们的认可。
