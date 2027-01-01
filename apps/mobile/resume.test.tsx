// Android 上测量：不开“后台接收”，应用切到后台一分钟再回到前台，多久重新连上。
//
// 准备同 demo.test.tsx。执行：nsh test resume.test.tsx --target android
// 测试打印 PAIRED-ONLY 之后原地等 150 秒；这段时间里由外部把应用切到后台再拉回前台，
// 并从演示用 Mac 端打印的“在线手机”看重新连上的时间。
import { open, test } from "nsh/test";

import { pairing } from "./demo.params";

test("不开后台接收：切到后台再回来", async () => {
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
  console.log("PAIRED-ONLY");

  await new Promise((resolve) => setTimeout(resolve, 150_000));
}, 240_000);
