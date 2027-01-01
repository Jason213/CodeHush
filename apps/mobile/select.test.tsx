// 在终端里选着文字往上滑：内容不能换掉，一换选区就没了；放掉以后再往上滑，才加载更早的行。
//
// 手指拖动是滚动、选不了文字，所以按桌面打开、用鼠标选，只在无界面引擎上跑。
// 准备和 demo.test.tsx 一样(运行 demo_host 示例，把配对文本填进 demo.params.ts，留空时跳过)，然后执行：
// nsh test select.test.tsx --headless
import { expect, open, test } from "nsh/test";

import { pairing } from "./demo.params";

test("终端里选着文字往上滑，放掉以后才加载更早的行", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".", { platform: "macos" });
  await app.waitFor("id:guide-away", { timeout: 20000 });
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[去配对]");
  await app.press("role:button[扫码配对]");
  await app.waitFor("id:pairing-text", { timeout: 10000 });
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");
  await app.waitFor("id:session-S3", { timeout: 20000 });
  await app.press("id:session-S3");
  const log = () => app.texts("id:terminal").join("");
  await app.waitUntil(() => log().includes("第 500 行"), { timeout: 10000 });

  await app.drag("id:terminal", { x: 40, y: 30 });
  const selected = log();
  await app.wheel("id:terminal-screen", { y: -1000 });
  await app.wheel("id:terminal-screen", { y: -1200 });
  await new Promise((resolve) => setTimeout(resolve, 5000));
  expect(log() === selected).toBe(true);

  // 在选区外面按下鼠标，选区就放掉了。
  await app.drag("id:draft", { x: 20, y: 0 });
  await app.wheel("id:terminal-screen", { y: -100 });
  await app.waitUntil(() => log().includes("第 100 行"), { timeout: 10000 });
}, 120_000);
