// agent 的全屏界面往上翻：新翻出来的接在上面，眼前看的不动；滑回最下面就回到最新。
//
// 准备和 demo.test.tsx 一样(运行 demo_host 示例，把配对文本填进 demo.params.ts，留空时跳过)，然后执行：
// nsh test paging.test.tsx --headless   (或 --target ios)
import { expect, open, test } from "nsh/test";

import { dark, hasCamera, pairing } from "./demo.params";

test("往上翻的内容接在上面，眼前看的不动", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".");
  const shot = async (path: string) => {
    try {
      await app.screenshot(path);
    } catch (error) {
      if (!String(error).includes("real platform")) throw error;
    }
  };
  const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  if (dark) await app.setColorScheme("dark");
  await app.waitFor("id:guide-away", { timeout: 20000 });
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[去配对]");
  await app.press(hasCamera ? "id:pairing-paste" : "role:button[扫码配对]");
  await app.waitFor("id:pairing-text", { timeout: 10000 });
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");

  const enter = async (session: string) => {
    await app.waitFor(`id:session-${session}`, { timeout: 20000 });
    await app.press(`id:session-${session}`);
    await app.waitFor("id:tab-terminal", { timeout: 10000 });
    await app.press("id:tab-terminal");
  };
  // 顶部栏在滑动时会收起，先点一下内容让它出来。
  const leave = async () => {
    await app.press("id:terminal-screen", { position: { x: 5, y: 200 } });
    await pause(300);
    await app.press("role:button[返回]");
  };
  // 向“演示控制”发一个词，改变假会话的状态。
  const control = async (word: string) => {
    await app.waitFor("id:session-CTL", { timeout: 10000 });
    await app.press("id:session-CTL");
    await app.waitFor("id:draft", { timeout: 10000 });
    await app.paste("id:draft", { text: word });
    await app.press("role:button[发送]");
    await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
    await pause(800);
    await leave();
  };

  const screen = () => app.texts("id:terminal").join("\n");
  const shows = (text: string) => app.waitUntil(() => screen().includes(text), { timeout: 10000 });
  // 出现了这些内容，并且停在最下面。
  const settled = async (text: string) => {
    await shows(text);
    await app.waitUntil(() => below() < 2, { timeout: 10000 });
  };
  // 画面下沿下面、上沿上面还有多少内容。
  const below = () => {
    const [content, area] = [app.layout("id:terminal")!, app.layout("id:terminal-screen")!];
    return content.y + content.height - area.y - area.height;
  };
  const above = () => app.layout("id:terminal-screen")!.y - app.layout("id:terminal")!.y;
  // 拖的是滚动区：点名里面很长的内容的话，测试框架会先把它的中间滚进画面。
  const swipe = (y: number) => app.drag("id:terminal-screen", { x: 0, y });
  // 一行的高度。挪动不到一行，就算没有动。
  const LINE = 15;
  // 编号连着，说明接起来的几页不重也不漏。
  const unbroken = (numbered: RegExp) => {
    const numbers = [...screen().matchAll(numbered)].map((found) => Number(found[1]));
    for (let i = 1; i < numbers.length; i++) expect(numbers[i]! - numbers[i - 1]!).toBe(1);
    return numbers;
  };
  // 滑到顶再下拉，请 agent 翻一页。翻出来的有 `text`，等在上面；原来看着的还在原处。
  const pageUp = async (text: string) => {
    if (above() > 0) await app.scroll("id:terminal-screen", -above()).catch(() => undefined);
    // 正文上面还让出了顶部栏的高度，一小步一小步滑完，免得多出来的距离变成下拉。
    for (let at = NaN; at !== above(); ) {
      at = above();
      await app.scroll("id:terminal-screen", -40).catch(() => undefined);
      await pause(300);
    }
    const [had, before] = [screen(), below()];
    await swipe(360);
    await shows(text);
    await pause(600);
    // iOS 上下拉时内容跟着手指往下让开一段，新的内容就填在那里，所以可以比下拉之前低一点。
    // 内容不满一屏时下面本来空着，接上以后贴着最下面，原来的几行仍然都看得见。
    const moved = below() - Math.max(before, 0);
    expect(moved).toBeGreaterThan(-LINE);
    expect(moved).toBeLessThan(140);
    expect(above()).toBeGreaterThan(200);
    expect(screen().endsWith(had.slice(-400))).toBe(true);
  };
  // 先滚到离顶不远，再用手指往上滑一点。
  const nearTop = async () => {
    await app.scroll("id:terminal-screen", 400 - above());
    await swipe(100);
  };
  // 先滚到快到最下面，剩下的用手指滑到底。
  const toEnd = async () => {
    await app.scroll("id:terminal-screen", below() - 150);
    await swipe(-200);
  };

  await enter("S2");
  const latest = "改好了，每页 200 条";
  const pinned = "先把以前的输出逐条列出来";
  const outputs = /第 (\d+) 条更早的输出/g;
  await shows(latest);

  // 没有翻上去：在最下面怎么往上滑都不发翻页键。
  await swipe(-200);
  await pause(1000);
  expect(screen().includes(latest)).toBe(true);
  expect(app.shows("id:back-to-latest")).toBe(false);

  // Codex 每次翻一屏，只和上一屏重叠一行。固定在第一行的那句话不显示。下拉一次只翻一页。
  await pageUp("第 150 条更早的输出");
  await pause(1500);
  expect(screen().includes("第 60 条更早的输出")).toBe(false);
  expect(screen().includes(pinned)).toBe(false);
  expect(screen().includes(latest)).toBe(true);
  expect(unbroken(outputs).at(-1)).toBe(150);
  await app.waitFor("id:back-to-latest");
  await shot("out/demo/paging-00-up.png");
  // 接着往上看，快到顶时自己接着翻，不用再下拉。
  await nearTop();
  const reading = below();
  await shows("第 60 条更早的输出");
  await pause(600);
  expect(Math.abs(below() - reading)).toBeLessThan(LINE);
  expect(screen().includes(pinned)).toBe(false);
  expect(unbroken(outputs).at(-1)).toBe(150);
  expect(screen().includes(latest)).toBe(true);

  // 往回滑到最下面：中间翻过的都还在，到底以后自己回到最新。
  await toEnd();
  await app.waitUntil(() => !app.shows("id:back-to-latest"), { timeout: 10000 });
  expect(screen().includes(latest)).toBe(true);
  expect(unbroken(outputs).length).toBe(0);
  await shot("out/demo/paging-01-latest.png");

  // 点“回到最新”也一样。
  await pageUp("第 150 条更早的输出");
  await app.press("id:back-to-latest");
  await app.waitUntil(() => !app.shows("id:back-to-latest"), { timeout: 10000 });
  expect(screen().includes(latest)).toBe(true);
  expect(unbroken(outputs).length).toBe(0);

  // 翻上去就离开，这期间 agent 又输出很多：再进来还是从最新的看起。
  await pageUp("第 150 条更早的输出");
  await leave();
  await control("busy");
  await enter("S2");
  await shows(latest);
  await app.waitUntil(() => !app.shows("id:back-to-latest"), { timeout: 10000 });

  // 在电脑上翻走的，手机没有按过键：照着显示，不动它，点一下才回到最新。
  await leave();
  await control("scroll-back");
  await enter("S2");
  await shows("条更早的输出");
  await pause(1500);
  expect(screen().includes(latest)).toBe(false);
  expect(screen().includes(pinned)).toBe(false);
  await app.press("id:back-to-latest");
  await shows(latest);
  await app.waitUntil(() => !app.shows("id:back-to-latest"), { timeout: 10000 });
  await leave();

  // Claude Code 每次翻半屏，有的行在手机上要折行，每一屏的高度不一样。
  await control("claude");
  await enter("S1");
  const places = /第 (\d+) 处/g;
  await settled("第 260 处");
  expect(screen().includes("再写清楚每处的原因")).toBe(false);
  await pageUp("第 190 处");
  expect(unbroken(places).at(-1)).toBe(260);
  await shot("out/demo/paging-02-claude.png");
  // 一直往上，翻过上一次发的话：它在自己原来的位置出现一次。
  for (let i = 0; i < 12 && !screen().includes("✻ Claude Code"); i++) {
    const had = screen().length;
    await nearTop();
    await app.waitUntil(() => screen().length > had, { timeout: 10000 });
    await pause(600);
  }
  expect(unbroken(places)).toEqual(Array.from({ length: 260 }, (_, i) => i + 1));
  expect(screen().split("再写清楚每处的原因").length).toBe(2);
  expect(screen().split("逐处列出要改的地方").length).toBe(2);
  expect(screen().split("Jump to bottom").length).toBe(1);
  await shot("out/demo/paging-03-first.png");
  await leave();

  // 看历史的时候弹出确认框：自己换成 Mac 上现在的画面，看得到选项才能答复。不替用户往确认框里发键。
  await control("wait-later");
  await enter("S1");
  await settled("第 260 处");
  await pageUp("第 190 处");
  await app.waitUntil(() => screen().includes("Do you want to proceed"), { timeout: 30000 });
  expect(unbroken(places).length).toBe(0);
  await shot("out/demo/paging-04-confirm.png");
  // 选项比屏幕长：往上看一眼再滑回最下面，也不发翻页键。假会话收到翻页键就会换掉确认框。
  await swipe(300);
  await toEnd();
  await swipe(-100);
  await pause(3000);
  expect(screen().includes("Do you want to proceed")).toBe(true);
  // 滑上去以后看不到选项：点回车先回到选项那里，连点的第二下也不算，看清了再点才是答复。
  // 苹果模拟器点得慢，第二下已经不算连点，就不试。
  await app.scroll("id:terminal-screen", -400);
  expect(below()).toBeGreaterThan(200);
  const returned = Date.now();
  await app.press("role:button[回车]");
  if (Date.now() - returned < 300) await app.press("role:button[回车]");
  await pause(3000);
  expect(below()).toBeLessThan(20);
  expect(screen().includes("Do you want to proceed")).toBe(true);
  await app.press("role:button[回车]");
  await app.waitUntil(() => screen().includes("已经推送到远程"), { timeout: 10000 });
  expect(screen()).not.toContain("又收到一次回车");
  await leave();

  // 看历史的时候 agent 退出了：换成普通终端现在的画面。
  await control("claude");
  await control("exit-later");
  await enter("S1");
  await settled("第 260 处");
  await pageUp("第 190 处");
  await app.waitUntil(() => screen().includes("命令输出的第 300 行"), { timeout: 30000 });
}, 600_000);
