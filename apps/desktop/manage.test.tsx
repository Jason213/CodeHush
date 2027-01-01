// 给会话和工作区改名、关闭会话，以及 cmux 没有允许连接时的说明。
//
// 准备和运行方法同 main.test.tsx。
import { expect, open, test } from "nsh/test";

import { dark, pairing } from "./demo.params";

test("从菜单里改名和关闭会话", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".", { platform: "macos" });
  const shot = async (name: string) => {
    try {
      await app.screenshot(`out/demo/manage-${name}${dark ? "-dark" : ""}.png`);
    } catch (error) {
      if (!String(error).includes("real platform")) throw error;
    }
  };
  if (dark) await app.setColorScheme("dark");
  await app.waitFor("id:pairing-text", { timeout: 20000 });
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("id:pair");
  await app.waitFor("id:session-S1", { timeout: 20000 });

  // 标题栏的按钮打开菜单。没有改过时不能保存，取消不改。
  await app.press("id:session-S1");
  await app.waitFor("id:manage-session", { timeout: 10000 });
  await app.press("id:manage-session");
  expect(app.menu()?.map((entry) => entry.label).join("、")).toBe("改名…、关闭会话…");
  await app.chooseMenuItem("改名…");
  await app.waitFor("id:session-name");
  expect(app.value("id:session-name")).toBe("Claude Code");
  expect(app.value("id:workspace-name")).toBe("接口限流改造");
  expect(app.enabled("id:rename-save")).toBe(false);
  await shot("01-rename");
  await app.press("role:button[取消]");
  await app.waitUntil(() => !app.shows("id:session-name"));

  // 右键也能打开；两个名称一起改，标题和侧栏跟着变。
  await app.rightClick("id:session-S1");
  await app.chooseMenuItem("改名…");
  await app.waitFor("id:session-name");
  await app.clear("id:session-name");
  await app.paste("id:session-name", { text: " 限流方案 " });
  await app.clear("id:workspace-name");
  await app.paste("id:workspace-name", { text: "限流二期" });
  await app.press("id:rename-save");
  await app.waitUntil(() => !app.shows("id:session-name"), { timeout: 10000 });
  await app.waitUntil(() => app.texts("id:session-title").join("") === "限流方案", { timeout: 10000 });
  await app.waitUntil(() => app.texts("id:sidebar").join("\n").includes("限流二期"), { timeout: 10000 });

  // 关闭前要确认；取消时什么都不变，确认后右边不再显示它。
  const asked: string[] = [];
  let answer = "取消";
  app.onDialog((dialog) => {
    asked.push(`${dialog.title}${dialog.message ?? ""}`);
    return answer;
  });
  // 真实的窗口里菜单收起以后才弹确认框，等它出现，再走一步让上面的函数来答复。
  const close = async (count: number) => {
    await app.chooseMenuItem("关闭会话…");
    await app.waitUntil(() => app.dialogs().length === count);
    await app.hover("id:sidebar");
    await app.waitUntil(() => asked.length === count);
  };
  await app.rightClick("id:session-S1");
  await close(1);
  expect(asked[0]).toContain("关闭“限流方案”？");
  expect(asked[0]).not.toContain("工作区会一起关闭");
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(app.shows("id:session-S1")).toBe(true);
  answer = "关闭会话";
  await app.press("id:manage-session");
  await close(2);
  await app.waitFor("id:nothing-selected", { timeout: 10000 });
  await app.waitUntil(() => !app.shows("id:session-S1"), { timeout: 10000 });

  // 工作区里只剩它一个时，说明工作区会一起关闭。
  await app.rightClick("id:session-S2");
  await close(3);
  await app.waitUntil(() => !app.texts("id:sidebar").join("\n").includes("限流二期"), { timeout: 10000 });
  expect(asked[2]).toContain("工作区会一起关闭");

  // cmux 拒绝连接时写明原因，恢复后列表自己回来。
  await app.press("id:session-CTL");
  await app.waitFor("id:draft");
  await app.paste("id:draft", { text: "refuse" });
  await app.press("role:button[发送]");
  await app.waitFor("text:那台 Mac 上的 cmux 没有允许轻码连接，请在那边打开轻码处理", { timeout: 10000 });
  await shot("02-refused");
  await app.waitFor("id:session-CTL", { timeout: 20000 });
}, 120_000);
