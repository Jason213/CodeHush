// 手机横过来时能并排的都并排，把高度留给内容；来回转动时写着的文字、按住的说话按钮都不受影响。
//
// 准备和 demo.test.tsx 一样(运行 demo_host 示例，把配对文本填进 demo.params.ts，留空时跳过)，然后执行：
// nsh test landscape.test.tsx --headless(或 --target macos --headless，能截图)。
// 手机和模拟器的屏幕转不动，要先自己把它横过来，这时只核对横屏的部分。
import { expect, open, test } from "nsh/test";

import { dark, pairing } from "./demo.params";

test("横屏时把高度留给内容", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".");
  const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  const unless = (reason: string) => (error: unknown) => {
    if (!`${(error as { code?: string }).code} ${error}`.toLowerCase().includes(reason)) throw error;
  };
  // 无界面引擎截不了图。
  const shot = async (name: string) => {
    await pause(500);
    await app.screenshot(`out/demo/land-${name}${dark ? "-dark" : ""}.png`).catch(unless("real platform"));
  };
  const box = (selector: string) => app.layout(selector) ?? { x: -1, y: -1, width: 0, height: 0 };
  const bottom = (selector: string) => box(selector).y + box(selector).height;
  const right = (selector: string) => box(selector).x + box(selector).width;

  if (dark) await app.setColorScheme("dark");
  await app.waitFor("id:guide-away", { timeout: 20000 });
  let turns = true;
  const turn = async (width: number, height: number) => {
    if (!turns) return;
    try {
      await app.setViewport(width, height);
      await pause(300);
    } catch (error) {
      unless("screen keeps its")(error);
      turns = false;
    }
  };
  await turn(844, 390);

  // 引导：两种用法并排，不用滑动就能选。
  expect(box("id:guide-beside").y).toBe(box("id:guide-away").y);
  await shot("00-guide");
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await shot("01-guide-steps");
  await app.press("role:button[去配对]");
  await app.waitFor("text:连接你的 Mac");
  await shot("02-pairing");
  await app.press("id:pairing-paste");
  await app.waitFor("id:pairing-text");
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");
  await app.waitFor("id:session-S1", { timeout: 20000 });

  // 首页顶部只有一行：模式切换和设置在同一行，下面就是列表。
  const middle = (selector: string) => box(selector).y + box(selector).height / 2;
  const oneRow = () => Math.abs(middle("id:mode-mic") - middle("id:open-settings")) < 2;
  expect(oneRow()).toBe(true);
  expect(box("text:全部会话").y - bottom("id:open-settings")).toBeLessThan(40);
  await shot("03-sessions");

  // 麦克风：左边是状态和设置，右边是快捷操作和说话按钮，同时看得到。
  await app.press("id:mode-mic");
  await app.waitFor("text:麦克风待命", { timeout: 10000 });
  expect(box("id:talk").x).toBeGreaterThan(right("id:mic-hold"));
  expect(box("id:mic-key-return").x).toBe(box("id:talk").x);
  expect(box("id:talk").height).toBeGreaterThan(71);
  await shot("04-mic");
  // 按住说话时转动手机：还在收音，松开照样结束。只有无界面引擎和模拟器能逐指触摸。
  if (turns) {
    const held = await app.touch([{ id: 1, actions: [{ type: "down", target: "id:talk" }] }]).then(
      () => true,
      (error: unknown) => {
        unless("unsupported")(error);
        return false;
      },
    );
    if (held) {
      await app.waitFor("text:正在收音", { timeout: 10000 });
      await turn(390, 844);
      expect(box("id:talk").y).toBeGreaterThan(bottom("id:mic-hold"));
      await pause(500);
      expect(app.shows("text:松开结束")).toBe(true);
      await app.touch([{ id: 1, actions: [{ type: "up" }] }]);
      await app.waitFor("text:麦克风待命", { timeout: 10000 });
      await turn(844, 390);
    }
  }
  await app.press("id:mic-continuous");
  await app.waitFor("id:talk-toggle");
  await shot("05-mic-continuous");
  await app.press("id:mic-hold");
  await app.press("id:mode-sessions");

  // 新建：两组选项并排，说明和按钮在同一行。
  await app.press("id:new-session");
  await app.waitFor("id:place-existing", { timeout: 10000 });
  expect(box("id:launch-claude").y).toBe(box("id:place-existing").y);
  expect(box("id:create-missing").y).toBeGreaterThan(box("role:button[新建]").y);
  await shot("06-create");
  await app.back();
  await app.press("id:open-settings");
  await app.waitFor("id:change-mac");
  await shot("07-settings");
  await app.back();

  // 会话页：快捷键和输入框在同一行，展开后不多占高度；写得再长，输入框也只露三行。
  await app.press("id:session-S1");
  await app.waitFor("text:把限流阈值改成按账号配置", { timeout: 10000 });
  const tall = box("id:chat-screen").height;
  await shot("08-conversation");
  await app.press("role:button[展开快捷键]");
  await app.waitFor("id:key-esc");
  expect(box("id:chat-screen").height).toBe(tall);
  expect(right("id:key-right")).toBeLessThan(box("id:composer").x);
  expect(bottom("id:key-right")).toBe(bottom("id:composer"));
  await shot("09-keys");
  const text = "很长的一段话".repeat(60);
  await app.paste("id:draft", { text });
  await app.waitFor("role:button[全屏编辑]");
  await pause(300);
  expect(box("id:draft").height).toBeLessThan(97);
  expect(bottom("id:key-right")).toBe(bottom("id:composer"));
  expect(right("id:expand-draft")).toBeLessThan(box("id:toggle-keys").x + 1);
  await shot("10-long-draft");
  // 手机上这时弹着键盘，顶部栏让开了：上面还看得到一条对话，点一下就收起键盘、露出顶部栏。
  expect(box("id:chat-screen").height).toBeGreaterThan(30);
  await app.press("id:chat-screen", { position: { x: 5, y: 20 } });
  await pause(800);
  await shot("10b-after-typing");
  await app.press("id:tab-terminal");
  await app.waitUntil(() => app.texts("id:terminal").join("").includes("测试通过"), { timeout: 10000 });
  await shot("11-terminal");

  // 转回竖屏：写着的文字还在，快捷键回到输入框上面。
  if (turns) {
    await turn(390, 844);
    expect(app.value("id:draft")).toBe(text);
    expect(bottom("id:key-right")).toBeLessThan(box("id:composer").y);
    await shot("14-portrait");
    await turn(667, 375);
    await shot("15-small");
  }
  await app.press("id:manage-session");
  await app.waitFor("id:session-name");
  expect(box("id:session-name").y).toBe(box("id:workspace-name").y);
  await shot("16-manage");
  await app.back();
  await app.press("role:button[返回]");
  await app.waitFor("text:全部会话");
  await shot("17-small-sessions");
  await app.press("id:mode-mic");
  await shot("18-small-mic");
  await app.press("id:mode-sessions");
  if (turns) {
    await turn(390, 844);
    expect(oneRow()).toBe(false);
  }
}, 180_000);
