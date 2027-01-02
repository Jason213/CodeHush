// 没发出去的文字按会话留着：返回列表再进来还在，发送成功才去掉；等应答期间离开也一样。
//
// 准备和执行的方法见 demo.test.tsx。
import { expect, open, test } from "nsh/test";

import { dark, pairing, pairingAgain } from "./demo.params";

test("没发出去的文字按会话留着", async () => {
  if (!pairing || !pairingAgain) return; // 没有填参数：跳过
  const app = await open(".");
  if (dark) await app.setColorScheme("dark");
  await app.waitFor("id:guide-away", { timeout: 20000 });
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[去配对]");
  const pair = async (text: string) => {
    await app.press("id:pairing-paste");
    await app.waitFor("id:pairing-text", { timeout: 10000 });
    await app.paste("id:pairing-text", { text });
    await app.press("role:button[配对]");
    await app.waitFor("id:session-CTL", { timeout: 20000 });
  };
  await pair(pairing);

  const enter = async (session: string) => {
    await app.press(`id:session-${session}`);
    await app.waitFor("id:draft", { timeout: 10000 });
  };
  const leave = async () => {
    await app.press("role:button[返回]");
    await app.waitUntil(() => !app.shows("id:draft"));
  };
  const draft = () => app.value("id:draft");
  const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  const screen = () => app.texts("id:terminal").join("");

  // 写了没发，返回再进来还在；各个会话各记各的。
  await enter("CTL");
  await app.paste("id:draft", { text: "先写一半\n回头再写" });
  await leave();
  await enter("S3");
  expect(draft()).toBe("");
  await app.paste("id:draft", { text: "另一个会话的话" });
  await leave();
  await enter("CTL");
  expect(draft()).toBe("先写一半\n回头再写");

  // 输入法还没选定的字也算写了的：语音输入一边说一边改，说着就返回时，这段话还没有选定。
  // 真实的输入框会连同没选定的字一起报上来，无界面引擎不报，在它上面跳过。
  await app.clear("id:draft");
  const real = await app.screenshot().then(
    () => true,
    (error: unknown) => {
      if (!String(error).includes("real platform")) throw error;
      return false;
    },
  );
  if (real) {
    await app.paste("id:draft", { text: "说到" });
    await app.compose("id:draft", "一半");
    await leave();
    await enter("CTL");
    expect(draft()).toBe("说到一半");
    await app.clear("id:draft");
  }

  // 换了一台 Mac，原来那台的都不留。配对文本只有 5 分钟有效，苹果模拟器慢，所以放在前面。
  await leave();
  await app.press("id:open-settings");
  await app.press("id:change-mac");
  await app.waitFor("text:连接另一台 Mac", { timeout: 10000 });
  await pair(pairingAgain);
  await enter("S3");
  expect(draft()).toBe("");
  await leave();
  await enter("CTL");

  // 发出去以后不等应答就返回，再进来时还在等：文字还在，但不能再发一遍；应答到了就去掉，只送到一次。
  // 演示主机 9 秒后才应答：苹果模拟器上点一下就要两三秒，短了还没再进来就已经发完。
  await app.paste("id:draft", { text: "slow-send" });
  await app.press("role:button[发送]");
  await app.waitUntil(() => screen().includes("收输入多花 9 秒"), { timeout: 15000 });
  expect(draft()).toBe("");
  await app.paste("id:draft", { text: "只发一次的话" });
  await app.press("role:button[发送]");
  await leave();
  await enter("CTL");
  expect(draft()).toBe("只发一次的话");
  expect(app.enabled("id:submit")).toBe(false);
  await app.waitUntil(() => draft() === "", { timeout: 15000 });
  expect(app.enabled("id:submit")).toBe(true);
  await app.waitUntil(() => screen().includes("只发一次的话"), { timeout: 10000 });
  expect(screen().split("只发一次的话").length).toBe(2);

  // 等应答期间没有再进来过，也要收尾。
  await app.paste("id:draft", { text: "发完就走" });
  await app.press("role:button[发送]");
  await leave();
  await pause(10000);
  await enter("CTL");
  expect(draft()).toBe("");

  // 没发成的留着，离开过也一样。
  await app.paste("id:draft", { text: "refuse" });
  await app.press("role:button[发送]");
  await app.waitUntil(() => draft() === "", { timeout: 15000 });
  await app.paste("id:draft", { text: "没发成的话" });
  await app.press("role:button[发送]");
  await leave();
  // 被拒绝的十几秒里列表是空的，等它恢复。
  await app.waitUntil(() => !app.shows("id:session-CTL"), { timeout: 10000 });
  await app.waitFor("id:session-CTL", { timeout: 30000 });
  await enter("CTL");
  expect(draft()).toBe("没发成的话");
  expect(app.enabled("id:submit")).toBe(true);

  // 只输入到会话里、没有提交的，不能再发一遍，要说明还差一次回车；离开过也看得到，按别的键不算提交。
  const typed = "text:文字已输入到会话里，但没有提交，请点“回车”提交";
  await app.clear("id:draft");
  await app.paste("id:draft", { text: "no-submit" });
  await app.press("role:button[发送]");
  await app.waitUntil(() => screen().includes("收文字不提交"), { timeout: 20000 });
  await app.paste("id:draft", { text: "只输入的话" });
  await app.press("role:button[发送]");
  await leave();
  await enter("CTL");
  await app.waitFor(typed, { timeout: 15000 });
  expect(draft()).toBe("");
  await app.waitUntil(() => screen().includes("只输入的话"), { timeout: 10000 });
  expect(screen().split("只输入的话").length).toBe(2);
  await app.press("id:toggle-keys");
  await app.press("id:key-left");
  await app.waitUntil(() => screen().includes("left"), { timeout: 20000 });
  await pause(1000);
  expect(app.shows(typed)).toBe(true);
  // 接着写了下一段：按钮仍是回车，只提交前一段，后写的留着。没等到应答就离开，办成以后也不再要一次回车。
  await app.paste("id:draft", { text: "下一段话" });
  const pressed = Date.now();
  await app.press("role:button[回车]");
  await leave();
  await enter("CTL");
  expect(app.shows(typed)).toBe(true);
  expect(app.enabled("id:submit")).toBe(false);
  // 还没有应答，再提交一次也不会多发。苹果模拟器太慢，走到这里可能已经应答了，就不试。
  if (Date.now() - pressed < 5000) await app.submit("id:draft");
  await app.waitUntil(() => !app.shows(typed), { timeout: 15000 });
  expect(draft()).toBe("下一段话");
  await app.waitFor("role:button[发送]");
  await app.waitUntil(() => screen().includes("left enter"), { timeout: 10000 });
  expect(screen().split("enter").length).toBe(2);
  expect(screen()).not.toContain("下一段话");
  await app.clear("id:draft");
  await leave();

  // 还没有提交时弹出了确认框：看对话的时候点回车，不能把看不到的选项答复了。
  const dialog = () => app.texts("id:terminal").join("");
  await enter("S1");
  await app.paste("id:draft", { text: "先输入的话" });
  await app.press("role:button[发送]");
  await leave();
  await enter("CTL");
  await app.paste("id:draft", { text: "wait" });
  await app.press("role:button[发送]");
  await leave();
  await app.waitFor("id:pending-S1", { timeout: 30000 });
  await app.press("id:pending-S1");
  await app.waitUntil(() => dialog().includes("Do you want to proceed?"), { timeout: 20000 });
  expect(app.shows(typed)).toBe(false);
  await app.waitFor("id:tab-conversation", { timeout: 10000 });
  await app.press("id:tab-conversation");
  await app.waitFor("id:go-terminal", { timeout: 10000 });
  await app.paste("id:draft", { text: "接着写的话" });
  // 在对话里点回车只转到终端，连点的第二下也不算答复。苹果模拟器点得慢，第二下已经不算连点，就不试。
  const turned = Date.now();
  await app.press("role:button[回车]");
  if (Date.now() - turned < 300) await app.press("role:button[回车]");
  await app.waitUntil(() => dialog().includes("Do you want to proceed?"), { timeout: 10000 });
  expect(app.enabled("id:submit")).toBe(true);
  await pause(1000);
  // 看得到选项了，回车就是答复，应答之前不能再按。答复完上一段仍然没有提交，再按一次才是提交它。
  await app.press("role:button[回车]");
  await app.waitUntil(() => !app.enabled("id:submit"), { timeout: 5000 });
  await app.waitUntil(() => dialog().includes("已经推送到远程"), { timeout: 20000 });
  await app.waitFor(typed, { timeout: 10000 });
  expect(dialog()).not.toContain("又收到一次回车");
  await app.press("role:button[回车]");
  await app.waitUntil(() => !app.shows(typed), { timeout: 20000 });
  await app.waitUntil(() => dialog().includes("又收到一次回车"), { timeout: 10000 });
  expect(draft()).toBe("接着写的话");
  await leave();
}, 420_000);
