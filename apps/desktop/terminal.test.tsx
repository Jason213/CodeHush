// 终端：按键去哪里、确认框怎么答复、往上看更早的内容、选着文字时不换内容，以及新建会话和刚启动的 agent。
//
// 准备和执行的方法见 main.test.tsx。
import { expect, open, test } from "nsh/test";

import { dark, pairing } from "./demo.params";

const start = async () => {
  // 无界面引擎只在模拟 Linux 桌面时把按键送给输入框以外的地方；真实的 macOS 窗口(--target macos)上照常送到，但没有滚轮。
  const app = await open(".", { platform: "linux" });
  const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  const shot = async (path: string) => {
    try {
      await app.screenshot(path);
    } catch (error) {
      if (!String(error).includes("real platform")) throw error;
    }
  };
  if (dark) await app.setColorScheme("dark");
  // 几个测试共用一份数据：第一个配对过，后面的直接就是会话列表。
  await app.waitUntil(() => app.shows("id:pairing-text") || app.shows("id:session-S1"), { timeout: 20000 });
  if (app.shows("id:pairing-text")) {
    await app.paste("id:pairing-text", { text: pairing });
    await app.press("id:pair");
  }
  await app.waitFor("id:session-S1", { timeout: 20000 });

  // 是不是真实的窗口：那里还不支持用测试接口滚滚轮。
  const real = await app.wheel("id:sidebar", { y: 1 }).then(() => false, (error) => String(error).includes("unsupported"));

  const screen = () => app.texts("id:terminal").join("\n");
  const shows = (text: string) => app.waitUntil(() => screen().includes(text), { timeout: 10000 });
  const enter = async (session: string) => {
    await app.press(`id:session-${session}`);
    await app.waitFor("id:tab-terminal", { timeout: 10000 });
    await app.press("id:tab-terminal");
    await app.waitFor("id:terminal-screen");
  };
  // 向“演示控制”发一个词，改变假会话的状态。
  const control = async (word: string) => {
    await app.press("id:session-CTL");
    await app.waitUntil(() => app.texts("id:session-title").join("") === "演示控制", { timeout: 10000 });
    await app.paste("id:draft", { text: word });
    await app.keyboard.press("enter");
    await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
    await pause(800);
  };
  // 在输入框里点一下。
  const focusDraft = () => app.drag("id:draft", { x: 2, y: 0 });
  return { app, real, pause, shot, screen, shows, enter, control, focusDraft };
};

test("按键送到终端，确认框用键盘答复", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const { app, real, pause, shot, screen, shows, control, focusDraft } = await start();
  const hint = () => app.texts("id:waiting-hint").join("");

  // 输入框下面的按键跟着光标走。光标在输入框里：改里面的文字，一个表情算一个字；Esc 总是发给会话。
  const keys = async (...names: string[]) => {
    for (const name of names) await app.press(`id:key-${name}`);
  };
  const draft = () => app.value("id:draft");
  await app.press("id:session-CTL");
  await app.waitFor("id:terminal-screen", { timeout: 10000 });
  await focusDraft();
  await app.paste("id:draft", { text: "第一行👨‍👩‍👧" });
  await keys("backspace");
  await app.waitUntil(() => draft() === "第一行");
  await keys("newline");
  await app.waitUntil(() => draft() === "第一行\n");
  await keys("backspace", "left", "backspace");
  await app.waitUntil(() => draft() === "第行");
  await keys("right", "newline", "up", "backspace");
  await app.waitUntil(() => draft() === "第行\n");
  await shot("out/demo/09-keys-in-draft.png");
  await app.clear("id:draft");
  await keys("escape");
  await shows("按键：escape");

  // 点一下终端：都发给会话，按完光标还在终端里。空着时回车也是一个键。
  await app.press("id:terminal-pane");
  await keys("newline", "backspace", "left", "up", "down", "right");
  await app.keyboard.press("enter");
  await shows("按键：escape shift+enter backspace left up down right enter");
  expect(draft()).toBe("");

  // 点过标题栏上的按钮以后，键盘仍然能用。
  await app.press("id:terminal-layout");
  await app.keyboard.press("enter");
  await shows("按键：escape shift+enter backspace left up down right enter enter");
  await app.press("id:terminal-layout");
  // 点一下终端，键盘上的键直接送过去；直接打字进的是输入框。
  await app.press("id:terminal-pane");
  await app.waitUntil(() => hint().includes("直接发给会话"));
  await shot("out/demo/10-terminal-focused.png");
  for (const key of ["down", "enter", "escape", "backspace", "shift+enter"]) await app.keyboard.press(key);
  await shows("按键：escape shift+enter backspace left up down right enter enter down enter escape backspace shift+enter");

  // 无界面引擎没有实现“打字转进输入框”。
  if (real) {
    await app.keyboard.press("a");
    await app.waitUntil(() => app.value("id:draft") === "a");
    await app.clear("id:draft");
  }

  // 带修饰键的不归终端：用快捷键换会话时，不能顺带把方向键发过去。
  const pressed = () => app.texts("id:terminal").join("").trim();
  const sent = pressed();
  await app.press("id:terminal-pane");
  await app.keyboard.press("alt+mod+up");
  await app.waitUntil(() => app.texts("id:session-title").join("") !== "演示控制");
  await app.press("id:session-CTL");
  await shows("按键");
  await pause(2500);
  expect(pressed()).toBe(sent);

  // 写到第三行才有“展开”，展开后能看到更多；发送以后收起。
  const height = () => app.layout("id:draft")!.height;
  await focusDraft();
  await app.paste("id:draft", { text: "一\n二" });
  await pause(300);
  expect(app.shows("id:expand-draft")).toBe(false);
  await keys("newline");
  await app.waitFor("id:expand-draft", { timeout: 5000 });
  await keys("backspace");
  await app.waitUntil(() => !app.shows("id:expand-draft"));
  await app.paste("id:draft", { text: Array.from({ length: 40 }, (_, i) => `第 ${i + 1} 行`).join("\n") });
  await app.waitFor("id:expand-draft", { timeout: 5000 });
  const folded = height();
  await app.press("id:expand-draft");
  await app.waitUntil(() => height() > folded + 100);
  await shot("out/demo/09-expanded.png");
  await app.press("id:expand-draft");
  await app.waitUntil(() => height() === folded);
  await app.press("id:expand-draft");
  await app.press("id:submit");
  await app.waitUntil(() => draft() === "", { timeout: 10000 });
  await app.waitUntil(() => height() < folded);

  // 弹出确认框，读画面很慢：选项还没显示出来，按几次回车都不能替用户答复。
  await control("slow-screen");
  await control("wait");
  await app.waitFor("id:pending-S1", { timeout: 20000 });
  await app.keyboard.press("mod+j");
  await app.keyboard.press("enter");
  await app.press("id:submit");
  await app.press("id:terminal-pane");
  await app.keyboard.press("enter");
  await shows("Do you want to proceed?");
  await pause(8000);
  expect(app.shows("id:pending-S1")).toBe(true);
  // 看到选项以后按一次回车，应答来得慢：这期间再按几次，都不能算作下一次答复。
  await app.keyboard.press("enter");
  for (let i = 0; i < 3; i++) {
    await pause(500);
    await app.keyboard.press("enter");
  }
  await app.waitUntil(() => screen().includes("已经推送到远程"), { timeout: 20000 });
  await pause(6000);
  expect(screen().includes("又收到一次回车")).toBe(false);
  await control("quick-screen");
  await control("wait");

  // 置顶，点进去直接是终端，说明用什么键。
  await app.waitFor("id:pending-S1", { timeout: 10000 });
  await app.keyboard.press("mod+j");
  await shows("Do you want to proceed?");
  await app.waitUntil(() => hint().includes("用上下键选好"));
  await shot("out/demo/11-confirm.png");
  // “对话”里有一条提示，点了回到终端。
  await app.press("id:tab-conversation");
  await app.waitFor("id:go-terminal", { timeout: 10000 });
  await shot("out/demo/12-confirm-chat.png");
  // 点过标签以后键盘仍然能用；这里看不到选项，按回车先回到终端，不替用户答复。
  await app.keyboard.press("enter");
  await shows("Do you want to proceed?");
  await app.press("id:tab-conversation");
  await app.press("id:go-terminal");
  await shows("Do you want to proceed?");
  // 有字时回车是发送，发不进去，字留着。
  await focusDraft();
  await app.paste("id:draft", { text: "这句话不该发出去" });
  await app.waitUntil(() => hint().includes("先清空输入框"));
  await app.keyboard.press("enter");
  await app.waitFor("text:该会话正在等待确认，请先处理", { timeout: 10000 });
  expect(app.value("id:draft")).toBe("这句话不该发出去");
  await shot("out/demo/13-confirm-blocked.png");
  // 清空以后，不用离开输入框就能选。
  await app.clear("id:draft");
  await focusDraft();
  await app.keyboard.press("down");
  await app.waitUntil(() => !app.shows("text:该会话正在等待确认，请先处理"), { timeout: 10000 });
  // 选项显示出来半秒以后，回车才算答复。
  await pause(600);
  await app.keyboard.press("enter");
  await app.waitUntil(() => !app.shows("id:pending-S1"), { timeout: 10000 });
  await shows("已经推送到远程");
}, 180_000);

test("往上看更早的内容，再回到最新", async () => {
  if (!pairing) return;
  const { app, real, pause, shot, screen, shows, enter, control } = await start();
  const box = (id: string) => app.layout(id)!;
  const above = () => box("id:terminal-screen").y - box("id:terminal").y;
  const below = () => {
    const [content, area] = [box("id:terminal"), box("id:terminal-screen")];
    return content.y + content.height - area.y - area.height;
  };
  // 滚轮滚到最上面，再接着往上滚，请 agent 翻一页。没有滚轮的引擎上点按钮。
  const pull = async () => {
    if (real) return app.press("id:page-up");
    if (above() > 0) await app.wheel("id:terminal-screen", { y: -above() - 40 }).catch(() => undefined);
    await pause(300);
    for (let i = 0; i < 4; i++) await app.wheel("id:terminal-screen", { y: -20 }).catch(() => undefined);
  };
  const latest = "改好了，每页 200 条";

  // Codex：一屏一屏翻，接起来不重不漏，眼前的内容不动。
  await enter("S2");
  await shows(latest);
  await pull();
  await shows("第 150 条更早的输出");
  await pause(600);
  expect(screen().includes(latest)).toBe(true);
  expect(screen().includes("先把以前的输出逐条列出来")).toBe(false);
  await app.waitFor("id:back-to-latest");
  await shot("out/demo/14-paged-up.png");
  // 点“回到最新”。
  await app.press("id:back-to-latest");
  await app.waitUntil(() => !app.shows("id:back-to-latest"), { timeout: 10000 });
  expect(screen().includes(latest)).toBe(true);
  expect(screen().includes("条更早的输出")).toBe(false);
  // 键盘上的翻页键也一样，翻到底再按就回到最新。
  await app.press("id:terminal-pane");
  for (let i = 0; i < 4 && !screen().includes("条更早的输出"); i++) {
    await app.keyboard.press("pageup");
    await pause(1200);
  }
  await shows("第 150 条更早的输出");
  for (let i = 0; i < 8 && app.shows("id:back-to-latest"); i++) {
    await app.keyboard.press("pagedown");
    await pause(1200);
  }
  expect(app.shows("id:back-to-latest")).toBe(false);
  expect(screen().includes(latest)).toBe(true);
  // 翻上去就换到别的会话，再回来从最新的看起。
  await pull();
  await shows("第 150 条更早的输出");
  await control("busy");
  await enter("S2");
  await shows(latest);
  await app.waitUntil(() => !app.shows("id:back-to-latest"), { timeout: 10000 });

  // 普通终端：滚近顶部自己加载更早的行，眼前的不动；选着文字时不换内容，放掉以后才加载。
  await app.press("id:session-S3");
  await app.waitFor("id:terminal-screen", { timeout: 10000 });
  await shows("第 500 行");
  await app.waitUntil(() => below() < 60, { timeout: 10000 });
  if (!real) {
    await app.drag("id:terminal", { x: 40, y: 30 });
    const selected = screen();
    await app.wheel("id:terminal-screen", { y: -above() + 100 });
    await pause(5000);
    expect(screen() === selected).toBe(true);
    await app.drag("id:draft", { x: 20, y: 0 });
    await app.wheel("id:terminal-screen", { y: -60 });
    await shows("第 100 行");
  }

  // 折行和不折行，停在同一处。
  await app.press("id:terminal-layout");
  await app.waitUntil(() => app.texts("id:terminal-layout").join("") === "不折行");
  await shot("out/demo/15-wrapped.png");

  // 正看着更早的内容时弹出确认框：换成现在的画面，才看得到选项。
  await control("claude");
  await control("wait-later");
  await enter("S1");
  await shows("第 260 处");
  await pull();
  await shows("第 190 处");
  expect(screen().includes("第 260 处")).toBe(true);
  await shows("Do you want to proceed?");
  expect(screen().includes("第 260 处")).toBe(false);
  // 选项比屏幕长：滚到最上面再滚回来、按翻页键，都不替用户往确认框里发键。假会话收到翻页键就会换掉确认框。
  if (!real) {
    await pull();
    await app.wheel("id:terminal-screen", { y: 3000 });
  }
  await app.press("id:terminal-pane");
  for (const key of ["pageup", "pageup", "pagedown"]) await app.keyboard.press(key);
  await pause(3000);
  expect(screen().includes("Do you want to proceed?")).toBe(true);
  // 没有翻页，只是往上滚了一点：确认框弹出来时也要看得到选项。
  if (!real) {
    await control("claude");
    await control("wait-later");
    await enter("S1");
    await shows("第 260 处");
    await app.press("id:page-up");
    await shows("第 190 处");
    await app.press("id:back-to-latest");
    await app.waitUntil(() => !app.shows("id:back-to-latest"), { timeout: 10000 });
    await app.wheel("id:terminal-screen", { y: -200 });
    await pause(300);
    expect(below()).toBeGreaterThan(100);
    await shows("Do you want to proceed?");
    await app.waitUntil(() => below() < 20, { timeout: 5000 });
    // 先等第一次的半秒过去，下面按的才是滚回来以后重新算的那一次。
    await pause(1000);
    // 往上滚去看前面的说明，选项已经看不到了：按回车先回到选项那里，连按的第二下也不算，看清了再按才是答复。
    await app.wheel("id:terminal-screen", { y: -600 });
    await pause(300);
    expect(below()).toBeGreaterThan(400);
    await app.keyboard.press("enter");
    await app.keyboard.press("enter");
    await app.waitUntil(() => below() < 20, { timeout: 5000 });
    await pause(1500);
    expect(app.shows("id:pending-S1")).toBe(true);
    await app.keyboard.press("enter");
    await shows("已经推送到远程");
    await pause(1000);
    expect(screen()).not.toContain("又收到一次回车");
  }
  // 正看着更早的内容时 agent 退出：换成普通终端现在的画面。
  await control("claude");
  await control("exit-later");
  await enter("S1");
  await shows("第 260 处");
  await pull();
  await shows("第 190 处");
  await app.waitUntil(() => screen().includes("命令输出的第 300 行"), { timeout: 20000 });
  expect(app.shows("id:back-to-latest")).toBe(false);
}, 180_000);

test("新建会话，刚启动的 Codex 也有对话", async () => {
  if (!pairing) return;
  const { app, pause, shot, shows, control, focusDraft } = await start();

  // 没选目录之前不能新建。
  await app.keyboard.press("mod+n");
  await app.waitFor("id:create", { timeout: 10000 });
  await app.press("id:place-new");
  expect(app.enabled("id:create-submit")).toBe(false);
  expect(app.texts("id:create-missing").join("")).toBe("先选一个目录，或输入路径。");
  await app.press("id:launch-terminal");
  await app.press("id:dir-rate-limit");
  await app.waitUntil(() => !app.shows("id:create-missing"));
  // 搜索时换掉之前选的；清空以后回到两组文件夹。
  await app.paste("id:typed-directory", { text: "LOG" });
  await app.waitFor("id:found-catalog");
  expect(app.shows("id:create-missing")).toBe(true);
  await app.press("id:found-login");
  await shot("out/demo/16a-search-folders.png");
  await app.clear("id:typed-directory");
  // 最近用过的也能往里看。
  await app.press("id:enter-dir-rate-limit");
  await app.waitUntil(() => app.texts("id:folder-here").join("").includes("rate-limit"), { timeout: 10000 });
  await app.press("id:folder-up");
  await app.waitFor("id:near-billing", { timeout: 10000 });
  // 就地往里看、回上一级；选的不在列出来的两组里时单独显示。
  await app.press("id:enter-near-login");
  await app.waitFor("id:near-src", { timeout: 10000 });
  await app.press("id:near-src");
  await app.press("id:folder-up");
  await app.waitFor("id:near-billing", { timeout: 10000 });
  expect(app.texts("id:picked-folder").join("")).toContain("src");
  expect(app.texts("id:create-where").join("")).toContain("login/src");
  await shot("out/demo/16b-folders.png");
  await app.paste("id:workspace-name", { text: "导出改造" });
  await shot("out/demo/16-create-workspace.png");
  await app.press("id:create-submit");
  await app.waitUntil(() => !app.shows("id:create"), { timeout: 10000 });
  await app.waitUntil(() => app.texts("id:sidebar").join("\n").includes("导出改造"), { timeout: 10000 });
  await app.waitFor("id:terminal-screen");
  // 放进现有的工作区。
  await app.press("id:new-session");
  await app.waitFor("id:create", { timeout: 10000 });
  await app.press("id:launch-codex");
  await app.press("id:place-W2");
  await shot("out/demo/17-create.png");
  await app.press("id:create-submit");
  await app.waitUntil(() => !app.shows("id:create"), { timeout: 10000 });
  await app.press("id:tab-terminal").catch(() => undefined);
  await shows("codex");

  // 在开着的终端里启动 Codex，还没发过话：有“对话”，里面说明还没有内容；发一句以后就出来。
  await control("start-codex");
  await app.press("id:session-S3");
  await app.waitFor("id:tab-conversation", { timeout: 10000 });
  expect(app.shows("id:terminal-screen")).toBe(true);
  await app.keyboard.press("mod+1");
  await app.waitFor("id:no-conversation");
  await pause(3000);
  expect(app.shows("id:no-conversation")).toBe(true);
  await shot("out/demo/18-no-conversation.png");
  await focusDraft();
  await app.type("id:draft", "看一下昨天的报错");
  await app.keyboard.press("enter");
  await app.waitFor("text:看一下昨天的报错", { timeout: 10000 });
  await app.waitUntil(() => !app.shows("id:no-conversation"), { timeout: 10000 });

  // 正看着的会话在那台 Mac 上关掉了(过一会儿才关)：说明原因，不留着旧画面。
  await control("close-codex");
  await app.press("id:session-S2");
  await app.waitFor("id:chat-screen", { timeout: 10000 });
  await app.waitFor("text:这个会话已经关闭，从左边选一个别的会话", { timeout: 30000 });
  expect(app.shows("id:session-S2")).toBe(false);
}, 180_000);
