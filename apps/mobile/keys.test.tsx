// 快捷键盘的按键跟着光标走：光标在输入框里就改输入框里的文字，不在时发给会话；有确认框时方向键仍用来选选项。
//
// 准备和执行的方法见 demo.test.tsx。
import { expect, open, test } from "nsh/test";

import { dark, pairing } from "./demo.params";

test("快捷键盘的按键跟着光标走", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".");
  const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  // 无界面引擎截不了图。
  const shot = async (name: string) => {
    await pause(800);
    try {
      await app.screenshot(`out/demo/keys-${name}${dark ? "-dark" : ""}.png`);
    } catch (error) {
      if (!String(error).includes("real platform")) throw error;
    }
  };
  if (dark) await app.setColorScheme("dark");
  await app.waitFor("id:guide-away", { timeout: 20000 });
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[去配对]");
  await app.press("role:button[扫码配对]"); // 模拟器和无界面引擎没有相机，直接到粘贴页
  await app.waitFor("id:pairing-text", { timeout: 10000 });
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");
  await app.waitFor("id:session-CTL", { timeout: 20000 });

  const terminal = () => app.texts("id:terminal").join("");
  const draft = () => app.value("id:draft");
  const keys = async (...names: string[]) => {
    for (const name of names) await app.press(`id:key-${name}`);
  };
  await app.press("id:session-CTL");
  await app.waitFor("id:draft", { timeout: 10000 });
  await app.press("role:button[展开快捷键]");

  // 刚进来，光标不在输入框里：都发给会话。
  await keys("up", "backspace");
  await app.waitUntil(() => terminal().includes("按键：up backspace"), { timeout: 10000 });

  // 光标在输入框里：改的是输入框里的文字，一个表情算一个字。
  await app.paste("id:draft", { text: "第一行👨‍👩‍👧" });
  await keys("backspace");
  await app.waitUntil(() => draft() === "第一行");
  await keys("newline");
  await app.waitUntil(() => draft() === "第一行\n");
  await keys("backspace", "left", "backspace");
  await app.waitUntil(() => draft() === "第行");
  await keys("right", "newline", "up", "backspace");
  await app.waitUntil(() => draft() === "第行\n");
  await shot("1-in-draft");
  await pause(2500);
  expect(terminal().includes("按键：up backspace")).toBe(true);
  expect(terminal().includes("shift+enter")).toBe(false);

  // 点一下会话的画面，光标离开输入框：又发给会话，写了一半的文字不动。
  await app.press("id:terminal");
  await keys("backspace");
  await app.waitUntil(() => terminal().includes("按键：up backspace backspace"), { timeout: 10000 });
  expect(draft()).toBe("第行\n");
  await shot("2-in-terminal");

  // 有确认框、输入框又空着：只有方向键还用来选选项，换行和退格仍然改输入框里的文字。
  await app.clear("id:draft");
  await app.paste("id:draft", { text: "wait" });
  await app.press("role:button[发送]");
  await app.waitUntil(() => draft() === "", { timeout: 10000 });
  await app.press("role:button[返回]");
  await app.press("id:session-S1");
  await app.waitFor("id:tab-terminal", { timeout: 10000 });
  await app.press("id:tab-terminal");
  await app.waitUntil(() => terminal().includes("Do you want to proceed?"), { timeout: 10000 });
  await app.waitFor("id:key-newline");
  await app.paste("id:draft", { text: "字" });
  await keys("backspace");
  await app.waitUntil(() => draft() === "");
  await keys("newline");
  await app.waitUntil(() => draft() === "\n");
  await keys("backspace");
  await app.waitUntil(() => draft() === "");
}, 90_000);
