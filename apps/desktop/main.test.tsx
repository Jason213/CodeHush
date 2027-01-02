// 配对、会话列表、对话和发送。
//
// 准备：运行 crates/ch-host 的 demo_host 示例，把它打印的两份配对文本填进同目录的 demo.params.ts(留空时本测试跳过)。
// 然后执行：nsh test main.test.tsx --headless   (或 --target macos)
import { expect, open, test } from "nsh/test";

import { dark, pairing, pairingAgain } from "./demo.params";

test("配对以后从左边选会话，在右边看对话、发文字", async () => {
  if (!pairing || !pairingAgain) return; // 没有填参数：跳过
  const app = await open(".", { platform: "macos" });
  const shot = async (path: string) => {
    try {
      await app.screenshot(path);
    } catch (error) {
      if (!String(error).includes("real platform")) throw error;
    }
  };
  const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  if (dark) await app.setColorScheme("dark");

  // 还没有配对：整个窗口就是配对页。文字不对时说明原因。
  await app.waitFor("id:pairing-text", { timeout: 20000 });
  expect(app.enabled("id:pair")).toBe(false);
  await shot("out/demo/01-pairing.png");
  await app.paste("id:pairing-text", { text: "不是配对文本" });
  await app.press("id:pair");
  await app.waitFor("id:pairing-failure", { timeout: 10000 });
  await app.clear("id:pairing-text");
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("id:pair");

  // 左边是全部会话，右边还没有选。
  await app.waitFor("id:session-S1", { timeout: 20000 });
  expect(app.shows("id:nothing-selected")).toBe(true);
  expect(app.texts("id:sidebar").join("\n")).toContain("演示 Mac");
  await shot("out/demo/02-sessions.png");

  // 有对话的会话先显示对话。
  await app.press("id:session-S1");
  await app.waitFor("id:chat-screen", { timeout: 10000 });
  await app.waitFor("id:tab-conversation");
  await app.waitUntil(() => !app.shows("id:no-conversation"), { timeout: 10000 });
  await shot("out/demo/03-chat.png");

  // 点开图片。
  await app.press("id:view-picture");
  await app.waitFor("id:picture", { timeout: 10000 });
  // 再点一下全屏看，按 Esc 或点图片回到对话。
  await app.press("id:picture");
  await app.waitFor("id:picture-full", { timeout: 5000 });
  const [full, whole] = [app.layout("id:picture-full")!, app.layout("id:picture-screen")!];
  expect(Math.abs(full.width - whole.width) < 1 || Math.abs(full.height - whole.height) < 1).toBe(true);
  expect(Math.abs(full.x + full.width / 2 - whole.x - whole.width / 2)).toBeLessThan(2);
  await shot("out/demo/03a-picture-full.png");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("id:picture-full"));
  await app.press("id:picture");
  await app.waitFor("id:picture-full", { timeout: 5000 });
  await app.press("id:picture-full");
  await app.waitUntil(() => !app.shows("id:picture-full"));
  // 全屏看着图片时用菜单切到终端，再切回来：图片不会自己又弹出来。
  await app.press("id:picture");
  await app.waitFor("id:picture-full", { timeout: 5000 });
  await app.keyboard.press("mod+2");
  await app.waitFor("id:terminal-screen", { timeout: 5000 });
  await app.keyboard.press("mod+1");
  await app.waitFor("id:picture", { timeout: 5000 });
  expect(app.shows("id:picture-full")).toBe(false);
  // 全屏看着图片时换会话也一样，换回来是这个会话的对话。
  await app.press("id:picture");
  await app.waitFor("id:picture-full", { timeout: 5000 });
  await app.keyboard.press("alt+mod+down");
  await app.waitUntil(() => !app.texts("id:session-title").join("").startsWith("Claude Code"));
  expect(app.shows("id:picture-full")).toBe(false);
  await app.keyboard.press("alt+mod+up");
  await app.waitFor("text:第 300 条早先的话", { timeout: 10000 });
  expect(app.shows("id:picture-full")).toBe(false);
  // 往上滚，自己加载更早的内容，正在看的那一句还在眼前。真实的窗口里还不支持用测试接口滚滚轮。
  const real = await app.wheel("id:sidebar", { y: 1 }).then(() => false, (error) => String(error).includes("unsupported"));
  if (!real) {
    const area = app.layout("id:chat-screen")!;
    const at = (n: number) => app.layout(`text:第 ${n} 条早先的话`);
    const oldest = () => [...app.texts("id:chat-screen").join("\n").matchAll(/第 (\d+) 条早先的话/g)].map((found) => Number(found[1]))[0]!;
    const before = oldest();
    await app.wheel("id:chat-screen", { y: at(before)!.y - area.y - 60 });
    await app.waitUntil(() => oldest() < before, { timeout: 10000 });
    await pause(500);
    expect(at(before)!.y).toBeGreaterThan(area.y);
    expect(at(before)!.y).toBeLessThan(area.y + area.height);
  }

  // 普通终端只有终端画面。
  await app.press("id:session-S3");
  await app.waitFor("id:terminal-screen", { timeout: 10000 });
  await pause(1000);
  expect(app.shows("id:tab-conversation")).toBe(false);
  await shot("out/demo/04-terminal.png");

  // 没写完就去看别的会话，回来还在。
  await app.type("id:draft", "看一下昨");
  await app.press("id:session-S2");
  await app.waitFor("id:chat-screen", { timeout: 10000 });
  expect(app.value("id:draft")).toBe("");

  // 选字时的回车归输入法，不发送。
  await app.compose("id:draft", "ce shi");
  await app.keyboard.press("enter");
  await pause(800);
  await app.compose("id:draft", "");
  await app.clear("id:draft");
  expect(app.shows("text:ce shi")).toBe(false);
  // Shift+回车换行，回车发送；多行的也一次发出去，焦点还在输入框里。
  await app.paste("id:draft", { text: "先跑一遍测试" });
  await app.keyboard.press("shift+enter");
  await app.waitUntil(() => app.value("id:draft") === "先跑一遍测试\n");
  await app.paste("id:draft", { text: "再提交" });
  await shot("out/demo/05-draft.png");
  await app.keyboard.press("enter");
  // 发出去、还没有应答就换到别的会话，回来时已经发出去的文字不该还在。
  await app.press("id:session-S3");
  await app.waitFor("id:terminal-screen", { timeout: 10000 });
  expect(app.value("id:draft")).toBe("看一下昨");
  await pause(1500);
  await app.press("id:session-S2");
  await app.waitFor("text:先跑一遍测试\n再提交", { timeout: 10000 });
  expect(app.value("id:draft")).toBe("");

  // 用快捷键在会话之间走。
  const title = () => app.texts("id:session-title").join("");
  await app.keyboard.press("alt+mod+down");
  await app.waitUntil(() => title() === "终端");
  await app.keyboard.press("alt+mod+up");
  await app.waitUntil(() => title().startsWith("把导出接口"));

  // 那台 Mac 没有允许输入：说明去哪里打开，写好的字留着，发不出去。
  await app.press("id:session-CTL");
  await app.waitUntil(() => title() === "演示控制");
  await app.paste("id:draft", { text: "input-off" });
  await app.keyboard.press("enter");
  await app.waitUntil(() => app.texts("id:session-problem").join("").includes("允许手机输入和答复"), { timeout: 10000 });
  expect(app.enabled("id:submit")).toBe(false);
  expect(app.enabled("id:new-session")).toBe(false);
  await shot("out/demo/05b-input-off.png");
  await app.waitUntil(() => app.enabled("id:submit"), { timeout: 15000 });

  // 只输入到会话里、没有提交的，要说明还差一次回车；没等到应答就换到别的会话，回来也看得到。
  const problem = () => app.texts("id:session-problem").join("");
  const screen = () => app.texts("id:terminal-screen").join("");
  const switchTo = async (session: string, name: string) => {
    await app.press(`id:session-${session}`);
    await app.waitUntil(() => title() === name);
  };
  const send = async (words: string) => {
    await app.paste("id:draft", { text: words });
    await app.keyboard.press("enter");
  };
  await send("slow-send");
  await app.waitUntil(() => screen().includes("收输入多花 9 秒"), { timeout: 10000 });
  await send("no-submit");
  await app.waitUntil(() => screen().includes("收文字不提交"), { timeout: 15000 });
  await send("只输入的话");
  await switchTo("S3", "终端");
  expect(problem()).toBe("");
  await switchTo("CTL", "演示控制");
  expect(app.value("id:draft")).toBe("只输入的话");
  await app.waitUntil(() => problem().includes("没有提交"), { timeout: 15000 });
  expect(app.value("id:draft")).toBe("");
  // 接着写了下一段：回车只提交前一段，后写的留着。没等到应答就换走，办成以后也不再要一次回车。
  await send("下一段话");
  await switchTo("S3", "终端");
  await switchTo("CTL", "演示控制");
  expect(problem()).toContain("没有提交");
  expect(app.enabled("id:submit")).toBe(false);
  // 还没有应答，再按一次也不会多发。
  await app.submit("id:draft");
  await app.waitUntil(() => problem() === "", { timeout: 15000 });
  expect(app.value("id:draft")).toBe("下一段话");
  await app.waitUntil(() => screen().includes("enter"), { timeout: 10000 });
  expect(screen().split("enter").length).toBe(2);
  expect(screen()).not.toContain("下一段话");
  await app.clear("id:draft");

  // 还没有提交时弹出了确认框：看对话的时候按回车，只转到终端，不能把看不到的选项答复了。
  await app.press("id:session-S1");
  await app.waitUntil(() => title() !== "演示控制");
  await send("先输入的话");
  await switchTo("CTL", "演示控制");
  await send("wait");
  await app.press("id:session-S1");
  await app.waitUntil(() => title() !== "演示控制");
  await app.press("id:tab-terminal");
  await app.waitUntil(() => screen().includes("Do you want to proceed?"), { timeout: 30000 });
  await app.waitUntil(() => problem() === "", { timeout: 10000 });
  await app.press("id:tab-conversation");
  // 接着写了字：和平时一样发不出去，写的留着。
  await app.paste("id:draft", { text: "接着写的话" });
  await app.waitFor("role:button[发送]");
  await app.keyboard.press("enter");
  await app.waitUntil(() => problem().includes("请先处理"), { timeout: 10000 });
  expect(app.value("id:draft")).toBe("接着写的话");
  await app.clear("id:draft");
  await app.submit("id:draft");
  await app.waitUntil(() => screen().includes("Do you want to proceed?"), { timeout: 10000 });
  await pause(2500);
  expect(screen()).toContain("Do you want to proceed?");
  // 看得到选项了，回车就是答复；答复完上一段仍然没有提交，再按一次才是提交它。
  await app.submit("id:draft");
  await app.waitUntil(() => screen().includes("已经推送到远程"), { timeout: 20000 });
  await app.waitUntil(() => problem().includes("没有提交"), { timeout: 10000 });
  expect(screen()).not.toContain("又收到一次回车");
  await app.submit("id:draft");
  await app.waitUntil(() => problem() === "", { timeout: 20000 });
  await app.waitUntil(() => screen().includes("又收到一次回车"), { timeout: 10000 });

  // 换 Mac：没配成时原来的还在。
  const change = async (text: string) => {
    await app.press("id:connection");
    await app.chooseMenuItem("更换 Mac…");
    await app.waitFor("text:更换 Mac");
    await app.paste("id:pairing-text", { text });
    await app.press("id:pair");
  };
  await change(pairing);
  await app.waitFor("text:配对文本已过期或已被使用，请在 Mac 上重新生成", { timeout: 20000 });
  await shot("out/demo/06-change-mac.png");
  await app.press("role:button[取消]");
  await app.waitUntil(() => !app.shows("id:pairing-text"));
  expect(app.shows("id:session-S2")).toBe(true);
  await change(pairingAgain);
  await app.waitUntil(() => app.texts("id:sidebar").join("\n").includes("书房的 Mac"), { timeout: 20000 });
  expect(app.shows("id:nothing-selected")).toBe(true);
}, 240_000);
