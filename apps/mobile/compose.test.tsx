// 会话页的输入区：键盘按钮浮在输入框里，发送按钮只留图标；写到三行可以全屏编辑，收起后接着写，或直接发送。
//
// 准备和 demo.test.tsx 一样(运行 demo_host 示例，把配对文本填进 demo.params.ts，留空时跳过)，然后执行：
// nsh test compose.test.tsx --headless(或 --target ios)
import { expect, open, test } from "nsh/test";

import { dark, pairing } from "./demo.params";

test("输入区不占地方，多行内容可以全屏编辑", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".");
  // 无界面引擎截不了图。
  const shot = async (name: string) => {
    await new Promise((resolve) => setTimeout(resolve, 800));
    try {
      await app.screenshot(`out/demo/compose-${name}${dark ? "-dark" : ""}.png`);
    } catch (error) {
      if (!String(error).includes("real platform")) throw error;
    }
  };
  if (dark) await app.setColorScheme("dark");
  await app.waitFor("id:guide-away", { timeout: 20000 });
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[去配对]");
  await app.press("role:button[扫码配对]");
  await app.waitFor("id:pairing-text", { timeout: 10000 });
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");
  await app.waitFor("id:session-CTL", { timeout: 20000 });
  await app.press("id:session-CTL");
  await app.waitFor("id:draft", { timeout: 10000 });

  const box = (selector: string) => app.layout(selector) ?? { x: -1, y: -1, width: 0, height: 0 };
  const inside = (selector: string) => {
    const [part, whole] = [box(selector), box("id:composer")];
    return (
      part.width > 0 &&
      part.x >= whole.x &&
      part.y >= whole.y &&
      part.x + part.width <= whole.x + whole.width + 1 &&
      part.y + part.height <= whole.y + whole.height + 1
    );
  };
  expect(inside("id:toggle-keys")).toBe(true);
  expect(box("id:submit").width).toBeLessThan(45);
  await shot("1-empty");

  // 放得下上下两个按钮，也就是写到三行，才有“全屏编辑”。
  await app.paste("id:draft", { text: "第一行\n第二行" });
  await app.waitFor("role:button[发送]");
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(app.shows("id:expand-draft")).toBe(false);
  await app.paste("id:draft", { text: "\n第三行" });
  await app.waitFor("role:button[全屏编辑]");
  expect(inside("id:expand-draft")).toBe(true);
  expect(inside("id:toggle-keys")).toBe(true);
  expect(box("id:expand-draft").y + box("id:expand-draft").height).toBeLessThan(
    box("id:toggle-keys").y + 1,
  );
  await shot("2-lines");

  // 全屏里接着写，收起后还是同一份内容。
  await app.press("role:button[全屏编辑]");
  await app.waitFor("id:full-draft");
  expect(app.value("id:full-draft")).toBe("第一行\n第二行\n第三行");
  await app.paste("id:full-draft", { text: "\n全屏里写的第四行" });
  const written = "第一行\n第二行\n第三行\n全屏里写的第四行";
  await shot("3-full");
  await app.press("role:button[收起]");
  await app.waitUntil(() => !app.shows("id:full-draft"));
  expect(app.value("id:draft")).toBe(written);

  // 拼音还没选定就展开：那几个字母留着，不会丢。
  await app.compose("id:draft", "wei");
  await app.press("role:button[全屏编辑]");
  await app.waitFor("id:full-draft");
  await app.waitUntil(() => app.value("id:full-draft") === `${written}wei`);
  await app.press("role:button[收起]");
  await app.waitUntil(() => !app.shows("id:full-draft"));

  // 清空以后全屏里不能发送：空着发出去等于按一次回车。
  await app.press("role:button[全屏编辑]");
  await app.waitFor("id:full-draft");
  expect(app.enabled("id:full-submit")).toBe(true);
  await app.clear("id:full-draft");
  await app.waitUntil(() => !app.enabled("id:full-submit"));
  await app.paste("id:full-draft", { text: written });

  // 发送后回到会话，整段原样送到。
  await app.press("id:full-submit");
  await app.waitUntil(() => !app.shows("id:full-draft"));
  await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
  await app.waitUntil(() => app.texts("id:terminal").join("").includes(written), { timeout: 10000 });
  expect(app.shows("id:expand-draft")).toBe(false);
  await shot("4-sent");

  // 正写着，会话在 Mac 上关掉了：先收起全屏，露出原因，再回到列表。
  await app.paste("id:draft", { text: "close" });
  await app.press("role:button[发送]");
  await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
  await app.press("role:button[返回]");
  await app.press("id:session-S3");
  await app.waitFor("id:draft", { timeout: 10000 });
  await app.paste("id:draft", { text: "还没写完\n第二行\n第三行" });
  await app.press("role:button[全屏编辑]");
  await app.waitFor("id:full-draft");
  await app.waitFor("text:会话已关闭", { timeout: 30000 });
  expect(app.shows("id:full-draft")).toBe(false);
  await app.waitFor("text:全部会话", { timeout: 10000 });
}, 120_000);
