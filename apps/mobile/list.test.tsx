// 会话列表：工作区名、各种会话的类型和状态，以及已经列出来的终端里启动和退出 agent 时的变化。
//
// 准备和运行方法同 demo.test.tsx。
import { expect, open, test } from "nsh/test";

import { dark, pairing } from "./demo.params";

test("会话列表写明每个会话跑的是什么、在做什么", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".");
  // 无界面引擎截不了图。
  const shot = async (name: string) => {
    await new Promise((resolve) => setTimeout(resolve, 800));
    try {
      await app.screenshot(`out/demo/list-${name}${dark ? "-dark" : ""}.png`);
    } catch (error) {
      if (!String(error).includes("real platform")) throw error;
    }
  };
  if (dark) await app.setColorScheme("dark");
  await app.waitFor("text:你现在怎么用？", { timeout: 20000 });
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[去配对]");
  await app.press("id:pairing-paste");
  await app.waitFor("id:pairing-text");
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");
  await app.waitFor("text:全部会话", { timeout: 20000 });

  // 读屏念得出标题、类型和状态；普通终端没有状态。
  await app.waitFor("role:button[Claude Code，Claude Code，空闲]");
  await app.waitFor("role:button[把导出接口改成分批读取，并给每一批加上进度提示和失败重试，Codex，空闲]");
  await app.waitFor("role:button[终端，终端]");
  await app.waitFor("role:button[整理发布说明，Agent，运行中]");
  // 只有一个会话的工作区和有几个会话的写法一样：工作区名在上面，会话在下面，同名时也各写一遍。
  await app.waitFor("role:button[修复导出超时并补上失败重试，Claude Code，运行中]");
  expect(app.texts("text:修复导出超时并补上失败重试").length).toBe(2);
  await app.waitFor("role:button[演示控制，终端]");
  expect(app.shows("text:演示")).toBe(true);
  expect(app.texts("text:1 个会话").length).toBe(2);
  expect(app.texts("text:2 个会话").length).toBe(2);
  await shot("01-kinds");

  const control = async (word: string) => {
    await app.press("id:session-CTL");
    await app.waitFor("id:draft");
    await app.paste("id:draft", { text: word });
    await app.press("role:button[发送]");
    await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
    await app.press("id:terminal-screen", { position: { x: 5, y: 200 } });
    await new Promise((resolve) => setTimeout(resolve, 300));
    await app.press("role:button[返回]");
    await app.waitFor("text:全部会话");
  };
  await control("wait");
  await control("ask");
  await app.waitFor("id:pending-S1", { timeout: 10000 });
  await app.waitFor("id:pending-S2", { timeout: 10000 });
  await app.waitFor("role:button[接口限流改造，Claude Code，Claude Code，等待确认]");
  // 标题里没有写是哪种 agent，卡片上也看得到。
  expect(app.texts("id:pending-S2").join("")).toContain("Codex");
  await shot("02-pending");
}, 120_000);
