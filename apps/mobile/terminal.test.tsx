// 电脑上 142 列的一屏在手机上怎么排：默认折行、表格单独左右滑，点“原样”以后整屏左右滑。
//
// 准备和 demo.test.tsx 一样(运行 demo_host 示例，把配对文本填进 demo.params.ts，留空时跳过)，然后执行：
// nsh test terminal.test.tsx --headless   (或 --target ios)
import { expect, open, test } from "nsh/test";

import { dark, hasCamera, pairing } from "./demo.params";


test("宽的终端画面在手机上读得清，表格不乱", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".");
  const shot = async (path: string) => {
    try {
      await app.screenshot(path);
    } catch (error) {
      if (!String(error).includes("real platform")) throw error;
    }
  };
  if (dark) await app.setColorScheme("dark");
  await app.waitFor("id:guide-away", { timeout: 20000 });
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[去配对]");
  await app.press(hasCamera ? "id:pairing-paste" : "role:button[扫码配对]");
  await app.waitFor("id:pairing-text", { timeout: 10000 });
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");

  // 让演示主机换上那一屏。
  await app.waitFor("id:session-CTL", { timeout: 20000 });
  await app.press("id:session-CTL");
  await app.waitFor("id:draft", { timeout: 10000 });
  await app.paste("id:draft", { text: "wide" });
  await app.press("role:button[发送]");
  await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
  await app.press("role:button[返回]");
  await app.waitFor("id:session-S1", { timeout: 10000 });
  await app.press("id:session-S1");
  await app.waitFor("id:tab-terminal", { timeout: 10000 });
  await app.press("id:tab-terminal");
  const log = () => app.texts("id:terminal").join("\n");
  await app.waitUntil(() => log().includes("正式环境还不能用"), { timeout: 10000 });
  await new Promise((resolve) => setTimeout(resolve, 1500));
  await shot("out/demo/wide-01-fitted.png");

  // 除了表格，什么都不超出屏幕；表格比屏幕宽，在自己那一块里左右滑。
  const screen = app.layout("id:terminal-screen")!;
  const content = app.layout("id:terminal")!;
  expect(content.width <= screen.width + 1).toBe(true);
  const table = app.layout("id:terminal-table")!;
  expect(table.width <= screen.width + 1).toBe(true);
  // 一行一格 15 高，7 行；折了行就会更高。
  expect(Math.abs(table.height - 7 * 15) < 3).toBe(true);
  await app.drag("id:terminal-table", { x: -240, y: 0 });
  await shot("out/demo/wide-02-table-slid.png");

  // 原样：不折行，整屏的宽度就是 142 列的宽度，仍然停在最下面。
  await app.press("id:terminal-layout");
  await app.waitFor("id:terminal-wide", { timeout: 5000 });
  expect(app.shows("id:terminal-table")).toBe(false);
  expect(log().includes("\u2500".repeat(142))).toBe(true);
  await new Promise((resolve) => setTimeout(resolve, 800));
  await shot("out/demo/wide-03-as-on-mac.png");
  await app.drag("id:terminal-wide", { x: -240, y: 0 });
  await shot("out/demo/wide-04-as-on-mac-slid.png");

  // 双指捏到一半：字小一半，画面跟着变矮。真实平台上测试框架模拟不了多根手指，跳过。
  const before = app.layout("id:terminal")!.height;
  let pinched = true;
  try {
    await app.touch([
      {
        id: 1,
        actions: [
          { type: "down", target: "id:terminal-wide", position: { x: 40, y: 40 } },
          { type: "move", position: { x: 90, y: 40 } },
          { type: "move", position: { x: 140, y: 40 } },
          { type: "up" },
        ],
      },
      {
        id: 2,
        actions: [
          { type: "down", target: "id:terminal-wide", position: { x: 340, y: 40 } },
          { type: "move", position: { x: 315, y: 40 } },
          { type: "move", position: { x: 290, y: 40 } },
          { type: "up" },
        ],
      },
    ]);
  } catch (error) {
    if (!String(error).includes("unsupported")) throw error;
    pinched = false;
  }
  if (pinched) {
    await app.waitUntil(() => app.layout("id:terminal")!.height < before * 0.7, { timeout: 5000 });
  }

  // 再点一下回到折行。
  await app.press("id:terminal-layout");
  await app.waitFor("id:terminal-table", { timeout: 5000 });
  expect(app.shows("id:terminal-wide")).toBe(false);
  await shot("out/demo/wide-05-fitted-again.png");
}, 300_000);
