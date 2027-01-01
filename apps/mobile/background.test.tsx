// Android 上验证“后台接收”：打开开关后把应用切到后台，连接应当一直保持。
//
// 准备同 demo.test.tsx。执行：nsh test background.test.tsx --target android
// 测试打印 RECEIVING-ON 之后会原地等 150 秒；这段时间里由外部把应用切到后台
// (adb shell input keyevent KEYCODE_HOME)，并观察演示用 Mac 端打印的“在线手机”。
import { expect, open, test } from "nsh/test";

import { pairing } from "./demo.params";

test("打开后台接收后切到后台，连接保持", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".");

  await app.waitFor("id:guide-away", { timeout: 20000 });
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[去配对]");
  await app.waitFor("text:连接你的 Mac");
  // 平时扫码，粘贴的输入框要点一下才出来。
  await app.press("id:pairing-paste");
  await app.waitFor("id:pairing-text");
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");
  await app.waitFor("text:全部会话", { timeout: 20000 });

  await app.press("id:open-settings");
  await app.waitFor("id:toggle-receive");
  expect(app.texts("id:receive-state").join("")).toBe("未开启后台接收");
  await app.screenshot("out/android/01-settings.png");
  await app.press("id:toggle-receive");
  await app.waitUntil(() => app.texts("id:receive-state").join("") === "已开启后台接收", { timeout: 5000 });
  await app.screenshot("out/android/02-receiving-on.png");
  console.log("RECEIVING-ON");

  await new Promise((resolve) => setTimeout(resolve, 150_000));
}, 240_000);
