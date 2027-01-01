// 给会话和工作区改名、关闭会话，以及 cmux 没有允许连接时的说明。
//
// 准备和运行方法同 demo.test.tsx。
import { expect, open, test } from "nsh/test";

import { dark, pairing } from "./demo.params";

test("在手机上改名和关闭会话", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".");
  // 无界面引擎截不了图。
  const shot = async (name: string) => {
    await new Promise((resolve) => setTimeout(resolve, 800));
    try {
      await app.screenshot(`out/demo/manage-${name}${dark ? "-dark" : ""}.png`);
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

  // 从会话页打开。没有改过时不能保存。
  await app.press("id:session-S1");
  await app.waitFor("id:manage-session", { timeout: 10000 });
  await shot("01-session");
  await app.press("id:manage-session");
  await app.waitFor("id:session-name");
  expect(app.value("id:session-name")).toBe("Claude Code");
  expect(app.value("id:workspace-name")).toBe("接口限流改造");
  expect(app.enabled("role:button[保存]")).toBe(false);
  await shot("02-manage");

  // 两个名称一起改，保存后回到会话页，标题跟着变。
  await app.clear("id:session-name");
  await app.paste("id:session-name", { text: " 限流方案 " });
  await app.clear("id:workspace-name");
  await app.paste("id:workspace-name", { text: "限流二期" });
  await app.press("role:button[保存]");
  await app.waitUntil(() => !app.shows("id:session-name"), { timeout: 10000 });
  await app.waitFor("text:限流方案");
  await app.waitUntil(() => app.texts("id:session-workspace").join("") === "限流二期");

  // 关闭前要确认；取消时什么都不变。
  const asked: string[] = [];
  let answer = "取消";
  app.onDialog((dialog) => {
    asked.push(`${dialog.title}${dialog.message ?? ""}`);
    return answer;
  });
  const close = async (count: number) => {
    await app.press("id:close-session");
    await app.waitUntil(() => asked.length === count);
  };
  await app.press("id:manage-session");
  await app.waitFor("id:close-session");
  await close(1);
  expect(asked[0]).toContain("关闭“限流方案”？");
  expect(asked[0]).not.toContain("工作区会一起关闭");
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(app.shows("id:close-session")).toBe(true);

  // 确认后直接回到列表，不会多退一页。
  answer = "关闭会话";
  await close(2);
  await app.waitFor("text:全部会话", { timeout: 10000 });
  await app.waitUntil(() => !app.shows("id:session-S1"), { timeout: 10000 });
  await new Promise((resolve) => setTimeout(resolve, 2000));
  expect(app.shows("text:全部会话")).toBe(true);
  expect(app.shows("id:session-S2")).toBe(true);

  // 在列表里长按也能打开。工作区里只剩它一个时，说明工作区会一起关闭。
  await app.longPress("id:session-S2");
  await app.waitFor("id:close-session", { timeout: 10000 });
  await close(3);
  await app.waitFor("text:全部会话", { timeout: 10000 });
  await app.waitUntil(() => !app.shows("text:限流二期"), { timeout: 10000 });
  expect(asked[2]).toContain("工作区会一起关闭");

  // 名称清空后换回自动取的。
  await app.longPress("id:session-S3");
  await app.waitFor("id:session-name", { timeout: 10000 });
  await app.clear("id:session-name");
  await app.press("role:button[保存]");
  await app.waitUntil(() => !app.shows("id:session-name"), { timeout: 10000 });
  await app.waitFor("text:Terminal");

  // cmux 拒绝连接时写明原因，恢复后列表自己回来。
  await app.press("id:session-CTL");
  await app.waitFor("id:draft");
  await app.paste("id:draft", { text: "refuse" });
  await app.press("role:button[发送]");
  await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
  await app.press("id:terminal-screen", { position: { x: 5, y: 200 } });
  await new Promise((resolve) => setTimeout(resolve, 300));
  await app.press("role:button[返回]");
  await app.waitFor("text:cmux 没有允许轻码连接，请在 Mac 上打开轻码处理", { timeout: 10000 });
  await shot("03-refused");
  await app.waitFor("id:session-CTL", { timeout: 20000 });
}, 120_000);
