// 在开着的终端里启动 Codex：还没发过话时没有对话记录，进去也要有“对话”和“终端”；发一句话以后对话就出来。
//
// 准备和 demo.test.tsx 一样(运行 demo_host 示例，把配对文本填进 demo.params.ts，留空时跳过)，然后执行：
// nsh test fresh.test.tsx --headless   (或 --target ios)
import { expect, open, test } from "nsh/test";

import { dark, hasCamera, pairing } from "./demo.params";

test("刚启动、还没发过话的 Codex 也分“对话”和“终端”", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".");
  if (dark) await app.setColorScheme("dark");
  await app.waitFor("id:guide-away", { timeout: 20000 });
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[去配对]");
  await app.press(hasCamera ? "id:pairing-paste" : "role:button[扫码配对]");
  await app.waitFor("id:pairing-text", { timeout: 10000 });
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");
  const send = async (text: string) => {
    await app.paste("id:draft", { text });
    await app.press("role:button[发送]");
    await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
  };

  // 普通终端只有终端画面。
  await app.waitFor("id:session-S3", { timeout: 20000 });
  await app.press("id:session-S3");
  await app.waitFor("id:terminal-screen", { timeout: 10000 });
  await new Promise((resolve) => setTimeout(resolve, 1000));
  expect(app.shows("id:tab-conversation")).toBe(false);
  await app.press("role:button[返回]");

  await app.press("id:session-CTL");
  await app.waitFor("id:draft", { timeout: 10000 });
  await send("start-codex");
  await app.press("role:button[返回]");

  // 打开时看的是终端：对话里还没有内容。
  await app.waitFor("id:session-S3", { timeout: 10000 });
  await app.press("id:session-S3");
  await app.waitFor("id:tab-conversation", { timeout: 10000 });
  expect(app.shows("id:terminal-screen")).toBe(true);
  await app.press("id:tab-conversation");
  await app.waitFor("id:no-conversation");
  // 停在这里不会被带回终端。
  await new Promise((resolve) => setTimeout(resolve, 3000));
  expect(app.shows("id:no-conversation")).toBe(true);

  await send("看一下昨天的报错");
  await app.waitFor("text:看一下昨天的报错", { timeout: 10000 });
  expect(app.shows("id:no-conversation")).toBe(false);
  expect(app.shows("id:chat-screen")).toBe(true);
}, 120_000);
