// 对着演示用的 Mac 端(会话和对话都是合成的)走一遍手机界面的各种状态并截图。
//
// 准备：运行 crates/ch-host 的 demo_host 示例，把它打印的两份配对文本填进同目录的 demo.params.ts(留空时本测试跳过)。
// 然后执行：nsh test demo.test.tsx --target macos --headless   (或 --target ios)
//
// 在 iOS 模拟器上重跑之前先关掉模拟器(xcrun simctl shutdown all)：流程里会触发系统的通知授权框，
// 它不会自己消失，留到下一轮会挡住应用自己的确认框。
import { expect, open, test } from "nsh/test";

import { dark, hasCamera, pairing, pairingAgain } from "./demo.params";

// 演示用的 Mac 端里，自己发过的一句很长、没有空格的话。
const longWords = `用这个地址验证：https://demo.example/${"abcdefghij".repeat(30)}`;

test("会话列表、更换 Mac、对话、待确认、关闭输入和会话关闭", async () => {
  if (!pairing || !pairingAgain) return; // 没有填参数：跳过
  const app = await open(".");
  // 无界面引擎不画界面，截不了图；在它上面跑时跳过截图，其余照常核对。
  const shot = async (path: string) => {
    try {
      await app.screenshot(path);
      return true;
    } catch (error) {
      if (!String(error).includes("real platform")) throw error;
      return false;
    }
  };
  if (dark) await app.setColorScheme("dark");

  // 第一次打开先是引导：选一种用法，看要准备什么。没选之前不能往下走。
  await app.waitFor("text:你现在怎么用？", { timeout: 20000 });
  expect(app.enabled("role:button[下一步]")).toBe(false);
  // 图标是异步载入的，Android 上还有淡入，等它稳定再截图。
  await new Promise((resolve) => setTimeout(resolve, 1000));
  await app.press("id:guide-beside");
  await shot("out/demo/00a-guide-choice.png");
  await app.press("role:button[下一步]");
  await app.waitFor("text:把输入设备选为“轻码”");
  await shot("out/demo/00b-guide-beside.png");
  await app.press("id:guide-back");
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.waitFor("text:手机和 Mac 都装上 Tailscale");
  await app.waitFor("id:get-tailscale");
  expect(app.shows("text:进入以后，在首页顶部可以随时切换两种用法。")).toBe(true);
  await shot("out/demo/00c-guide-away.png");
  await app.press("role:button[去配对]");
  await app.waitFor("text:连接你的 Mac");
  expect(app.shows("id:access-code")).toBe(false);
  // 平时扫码就行，粘贴收在后面。
  expect(app.shows("role:button[扫码配对]")).toBe(true);
  expect(app.shows("id:pairing-text")).toBe(false);
  await shot("out/demo/00-pairing.png");
  if (hasCamera) {
    await app.press("id:pairing-paste");
  } else {
    // 没有相机时说明原因，并直接给出粘贴的地方。
    await app.press("role:button[扫码配对]");
    await app.waitFor("text:打不开相机，请粘贴配对文本。", { timeout: 10000 });
  }
  await app.waitFor("id:pairing-text");
  await shot("out/demo/00d-pairing-paste.png");
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");
  await app.waitFor("text:全部会话", { timeout: 20000 });
  await app.waitFor("id:session-S1");
  await shot("out/demo/01-sessions.png");

  // 设置页与更换 Mac：没配成时原来的配对还在，配成了才换。
  await app.press("id:open-settings");
  await app.waitFor("id:change-mac");
  await shot("out/demo/02-settings.png");
  // 使用说明可以再看一遍，看完回到首页。
  await app.press("id:open-guide");
  await app.waitFor("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[完成]");
  await app.waitFor("text:全部会话", { timeout: 10000 });
  await app.press("id:open-settings");
  await app.waitFor("id:change-mac");
  await app.press("id:change-mac");
  await app.waitFor("text:连接另一台 Mac", { timeout: 10000 });
  await app.press("id:pairing-paste");
  await app.waitFor("id:pairing-text");
  // 用过的配对文本不能再用：说明原因，返回后原来的 Mac 照常在线。
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");
  await app.waitFor("text:配对文本已过期或已被使用，请在 Mac 上重新生成", { timeout: 20000 });
  await shot("out/demo/02b-change-mac.png");
  await app.back();
  await app.waitFor("id:change-mac");
  expect(app.shows("text:演示 Mac")).toBe(true);
  await app.back();
  await app.waitFor("id:session-S1");
  await app.press("id:open-settings");
  await app.waitFor("id:change-mac");
  // 第二份配对文本的地址要过 2 秒才接到 Mac 端。这期间返回就是取消，之后也不会换过去。
  const startChange = async () => {
    await app.press("id:change-mac");
    await app.waitFor("text:连接另一台 Mac", { timeout: 10000 });
    await app.press("id:pairing-paste");
    await app.waitFor("id:pairing-text");
    await app.paste("id:pairing-text", { text: pairingAgain });
    await app.press("role:button[配对]");
  };
  await startChange();
  await app.back();
  await app.waitFor("id:change-mac");
  await new Promise((resolve) => setTimeout(resolve, 5000));
  expect(app.shows("text:书房的 Mac")).toBe(false);
  expect(app.shows("text:演示 Mac")).toBe(true);
  // 等待时改用另一种方式，配对的结果照样要收到。
  await startChange();
  await app.press("id:pairing-paste");
  await app.waitFor("text:全部会话", { timeout: 20000 });
  await app.waitFor("id:session-S1");

  // 顶部栏可能收着，点一下内容(左边的空白处)让它出来。
  const showBar = async () => {
    const content = app.shows("id:chat-screen") ? "id:chat-screen" : "id:terminal-screen";
    await app.press(content, { position: { x: 5, y: 200 } });
    await new Promise((resolve) => setTimeout(resolve, 300));
  };
  // 从会话页返回列表：点顶部栏上的返回。
  const leave = async () => {
    await showBar();
    await app.press("role:button[返回]");
  };
  // 有对话记录的会话先显示对话。
  await app.press("id:session-S1");
  await app.waitFor("id:tab-conversation", { timeout: 10000 });
  await app.waitFor("text:把限流阈值改成按账号配置");
  await app.waitFor("text:运行 git push origin feature/rate-limit");
  expect(app.shows("text:先看现有实现")).toBe(false); // 思考过程不显示
  // 标题下面写着在哪个工作区；看对话时快捷键收着，点输入框里右边的按钮展开，再点一次收起。
  expect(app.texts("id:session-workspace").join("")).toBe("接口限流改造");
  expect(app.shows("id:key-esc")).toBe(false);
  await app.press("role:button[展开快捷键]");
  await app.waitFor("id:key-esc");
  await shot("out/demo/03c-conversation-keys.png");
  await app.press("role:button[收起快捷键]");
  await app.waitUntil(() => !app.shows("id:key-esc"));
  await shot("out/demo/03-conversation.png");
  // 自己发的长内容在气泡里折行，左右都不伸出屏幕，下面也不多出空白；短句仍然只占自己那么宽，靠右。
  const box = (selector: string) => app.layout(selector) ?? { x: -1, y: -1, width: 0, height: 0 };
  const [screenBox, longBox] = [box("id:chat-screen"), box(`text:${longWords}`)];
  const shortBox = box("text:把限流阈值改成按账号配置");
  const rightEdge = (of: { x: number; width: number }) => of.x + of.width;
  expect(longBox.x).toBeGreaterThan(screenBox.x + 48);
  expect(rightEdge(longBox)).toBeLessThan(rightEdge(screenBox) - 16);
  expect(shortBox.y - longBox.y - longBox.height).toBeLessThan(48);
  expect(shortBox.width).toBeLessThan(longBox.width - 40);
  expect(Math.abs(rightEdge(shortBox) - rightEdge(longBox))).toBeLessThan(12);
  // 图片点一下才取，取来以后显示在那句话下面。
  await app.press("id:view-picture");
  await app.waitFor("id:picture", { timeout: 10000 });
  await shot("out/demo/03a-picture.png");
  // 再点一下全屏看：整张放进屏幕、居中。点“关闭”或点图片都回到对话。
  await app.press("id:picture");
  await app.waitFor("id:picture-full", { timeout: 5000 });
  const [full, whole] = [box("id:picture-full"), box("id:picture-screen")];
  expect(Math.abs(full.width - whole.width) < 1 || Math.abs(full.height - whole.height) < 1).toBe(true);
  expect(full.width).toBeLessThan(whole.width + 1);
  expect(full.height).toBeLessThan(whole.height + 1);
  // 无界面引擎报的位置没有算上居中，只在真实的窗口里核对。
  if (await shot("out/demo/03b-picture-full.png")) {
    expect(Math.abs(full.y + full.height / 2 - whole.y - whole.height / 2)).toBeLessThan(2);
  }
  await app.press("id:picture-close");
  await app.waitUntil(() => !app.shows("id:picture-full"));
  await app.press("id:picture");
  await app.waitFor("id:picture-full", { timeout: 5000 });
  await app.press("id:picture-full");
  await app.waitUntil(() => !app.shows("id:picture-full"));
  expect(app.shows("id:picture")).toBe(true);
  // 往上滑到顶附近就自动加载更早的内容，加载后原来看的那一条还在眼前。
  const early = (n: number) => app.layout(`text:第 ${n} 条早先的话`);
  let oldest = 1;
  while (!early(oldest)) oldest += 1;
  expect(oldest).toBeGreaterThan(1);
  const chat = app.layout("id:chat-screen") ?? { y: 0, height: 0 };
  // 分几次滑到顶：macOS 窗口上一次滑太远会超时。
  for (let left = -1; left < 0 && !early(1); ) {
    left = (early(oldest)?.y ?? 0) - chat.y;
    if (left < 0) await app.scroll("id:chat-screen", Math.max(left, -3000));
  }
  await app.waitFor("text:第 1 条早先的话", { timeout: 10000 });
  await new Promise((resolve) => setTimeout(resolve, 500));
  const seen = early(oldest)?.y ?? -1;
  expect(seen).toBeGreaterThan(chat.y - 20);
  expect(seen).toBeLessThan(chat.y + chat.height);
  await shot("out/demo/03b-conversation-earlier.png");
  // 顶部栏浮在内容上面：往前翻时收起，往回翻一点就出来，内容不跳。
  await app.scroll("id:chat-screen", 120);
  await new Promise((resolve) => setTimeout(resolve, 500));
  await shot("out/demo/03d-bar-on-the-way-back.png");
  await app.scroll("id:chat-screen", -120);
  await new Promise((resolve) => setTimeout(resolve, 500));
  // 收起时点一下内容也会出来，内容的位置不变。
  // 测试接口报告的是排版位置，不含位移，收没收起要看截图。
  // 点屏幕中间的一行：在屏幕外面的话，点之前会先把它滚过来。
  const middle = chat.y + chat.height / 2;
  let shown = 1;
  while ((early(shown)?.y ?? middle) < middle) shown += 1;
  const readingAt = early(shown)?.y;
  await app.press(`text:第 ${shown} 条早先的话`);
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(early(shown)?.y).toBe(readingAt);
  await shot("out/demo/03e-bar-back.png");
  // 横屏时内容从屏幕最上面开始，占掉大半个屏幕。真机和模拟器的屏幕大小改不了，跳过。
  try {
    await app.setViewport(844, 390);
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(box("id:chat-screen").y).toBe(0);
    expect(box("id:chat-screen").height).toBeGreaterThan(300);
    await app.setViewport(390, 844);
  } catch (error) {
    if (String(error).includes("expected")) throw error;
  }

  await app.press("id:tab-terminal");
  await app.waitUntil(() => app.texts("id:terminal").join("").includes("测试通过"), { timeout: 10000 });
  // 自己发的那一段有单独的底色，agent 的输出和输入区没有。
  expect(app.texts("id:said").join("")).toBe("❯ 把限流阈值改成按账号配置");
  // 看终端时快捷键也收着，要用时点开。
  expect(app.shows("id:key-esc")).toBe(false);
  await shot("out/demo/04-terminal.png");
  await leave();
  await app.waitFor("text:全部会话");

  // Codex 的会话同样先显示对话，内容来自 Codex 自己的记录。
  await app.press("id:session-S2");
  await app.waitFor("id:tab-conversation", { timeout: 10000 });
  await app.waitFor("text:先看导出接口现在怎么取数。");
  // 连续的几步工具调用在手机上并成一行。
  await app.waitFor("text:3 步：运行 rg -n 'fn export' src、编辑 export.rs 等 2 个文件、运行 cargo test -p export");
  // 最新的一页并完只剩几行，不满一屏，没有东西可滑：会自己接着加载更早的。
  await app.waitFor("text:第 60 个早先的问题", { timeout: 10000 });
  await shot("out/demo/04b-codex-conversation.png");
  // Codex 的全屏界面中间有几十行空行，终端画面里只留两行，滚到底看得到内容。
  await app.press("id:tab-terminal");
  await app.waitUntil(() => app.texts("id:terminal").join("").includes("Ask Codex"), { timeout: 10000 });
  expect(app.texts("id:terminal").join("").includes("\n\n\n\n")).toBe(false);
  // 占满整屏的 agent 界面没有更早的行可以加载，画面里也不放翻页的按钮。
  expect(app.shows("id:load-lines")).toBe(false);
  expect(app.shows("text:往上翻页")).toBe(false);
  expect(app.shows("id:back-to-latest")).toBe(false);
  await shot("out/demo/04c-codex-terminal.png");
  const codex = () => app.texts("id:terminal").join("");
  const codexGap = () => {
    const [content, screen] = [box("id:terminal"), box("id:terminal-screen")];
    return content.y + content.height - screen.y - screen.height;
  };
  await leave();
  await app.waitFor("text:全部会话");

  // 新建会话：放进现有的工作区，建好直接进到它的终端。
  await app.press("id:new-session");
  await app.waitFor("id:place-existing", { timeout: 10000 });
  // 还没选工作区时按钮不可用，上面一行说明还差什么。
  await app.waitFor("text:先选一个工作区。");
  await shot("out/demo/04d-create.png");
  await app.press("id:launch-codex");
  await app.press("id:place-W2");
  await app.press("role:button[新建]");
  await app.waitUntil(() => app.texts("id:terminal").join("").includes("codex"), { timeout: 10000 });
  await shot("out/demo/04e-created-session.png");
  await leave();
  await app.waitFor("text:全部会话");
  // 新建工作区：选一个现有工作区的目录，起个名字，只开终端。
  await app.press("id:new-session");
  await app.waitFor("id:place-new", { timeout: 10000 });
  await app.press("id:launch-terminal");
  await app.press("id:place-new");
  await app.waitFor("text:先选一个目录，或输入路径。");
  await app.press("id:dir-rate-limit");
  // 小屏幕上名称在一屏之外，先把页面往下滚。
  // 页面一屏放得下时(无界面引擎、大屏)没有可滚动的距离，不算错。
  await app.scroll("id:place-new", 300).catch((error: unknown) => {
    if (!String(error).includes("cannot scroll")) throw error;
  });
  await app.paste("id:workspace-name", { text: "导出改造" });
  await shot("out/demo/04f-create-workspace.png");
  await app.press("role:button[新建]");
  await app.waitFor("id:terminal", { timeout: 10000 });
  await leave();
  await app.waitFor("text:导出改造", { timeout: 10000 });
  await shot("out/demo/04g-created-workspace.png");

  // 向“演示控制”输入一个词，改变假会话的状态。
  const say = async (word: string) => {
    // 用粘贴而不是逐键输入：模拟器是拼音键盘，逐键输入英文会停在选字状态。
    await app.paste("id:draft", { text: word });
    await app.press("role:button[发送]");
    await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
  };
  const control = async (word: string) => {
    await app.press("id:session-CTL");
    await app.waitFor("id:draft");
    await say(word);
  };

  // 快捷按键：换行和方向键作为按键送到终端；输入框空着时“发送”变成“回车”。
  await app.press("id:session-CTL");
  await app.waitFor("id:draft");
  await app.waitFor("role:button[回车]");
  await app.press("role:button[展开快捷键]");
  for (const key of ["newline", "up", "down", "left", "right"]) {
    await app.press(`id:key-${key}`);
  }
  await app.press("role:button[回车]");
  await app.waitUntil(
    () => app.texts("id:terminal").join("").includes("按键：shift+enter up down left right enter"),
    { timeout: 10000 },
  );
  await shot("out/demo/04h-keys.png");
  // 输入框随内容增高，到上限后在框里滚动；键盘上的回车键就是发送，里面的换行原样送到。
  const height = () => app.layout("id:draft")?.height ?? 0;
  const oneLine = height();
  await app.paste("id:draft", { text: "第一行\n第二行" });
  await app.waitUntil(() => height() > oneLine + 10);
  const twoLines = height();
  await app.paste("id:draft", { text: "很长的一段话".repeat(60) });
  await app.waitUntil(() => height() > twoLines + 40);
  expect(height()).toBeLessThan(160);
  await shot("out/demo/04h2-long-draft.png");
  await app.submit("id:draft");
  await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
  await app.waitUntil(() => app.texts("id:terminal").join("").includes("第一行\n第二行"), { timeout: 10000 });
  await app.waitUntil(() => height() === oneLine);
  // 紧接着再发一段，两段都要在。
  await app.paste("id:draft", { text: "紧接着的第二段" });
  await app.submit("id:draft");
  await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
  await app.waitUntil(() => app.texts("id:terminal").join("").includes("紧接着的第二段"), { timeout: 10000 });
  expect(app.texts("id:terminal").join("").includes("第一行\n第二行")).toBe(true);
  await leave();
  await app.waitFor("text:全部会话");

  // 终端画面往上翻：先给最近的 200 行，滑到顶附近自动加载更早的，加载后停在原来看的地方。
  await app.press("id:session-S3");
  const log = () => app.texts("id:terminal").join("");
  const place = () => app.layout("id:terminal") ?? { y: 0, height: 0 };
  await app.waitUntil(() => log().includes("第 500 行"), { timeout: 10000 });
  expect(log().includes("第 100 行")).toBe(false);
  // 先停在最下面等一次新的输出：总是 200 行，画面内容变了但高度不变，之后往上翻也不能被拉回来。
  const first = log();
  await app.waitUntil(() => log() !== first, { timeout: 10000 });
  const gap = () => {
    const screen = app.layout("id:terminal-screen") ?? { y: 0, height: 0 };
    return place().y + place().height - screen.y - screen.height;
  };
  await app.scroll("id:terminal-screen", -3000);
  await app.waitUntil(() => log().includes("第 100 行"), { timeout: 10000 });
  await new Promise((resolve) => setTimeout(resolve, 500));
  // 上面多出几百行，离最下面还是原来那么远。
  expect(gap()).toBeLessThan(3200);
  expect(gap()).toBeGreaterThan(1500);
  await shot("out/demo/04h4-terminal-earlier.png");
  // 往上翻着看的时候，新的输出不把画面拉回最下面。
  const reading = place();
  await app.waitUntil(() => place().height > reading.height, { timeout: 10000 });
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(Math.abs(place().y - reading.y)).toBeLessThan(2);
  // 自己滑回最下面：不再每次都读那么多行，并且重新跟着新的输出走。
  await app.scroll("id:terminal-screen", 3600);
  await app.waitUntil(() => !log().includes("第 100 行"), { timeout: 10000 });
  const latest = log();
  await app.waitUntil(() => log() !== latest && Math.abs(gap()) < 20, { timeout: 10000 });
  // 只加载了最近的 200 行时往上翻着看：新的输出不能把正在看的几行换掉。
  await app.scroll("id:terminal-screen", -1000);
  await app.waitUntil(() => gap() > 500);
  await new Promise((resolve) => setTimeout(resolve, 500));
  const kept = log();
  await new Promise((resolve) => setTimeout(resolve, 6000));
  expect(log() === kept).toBe(true);
  // 往上翻着看时按了别的键，也回到最下面看结果。
  await app.press("role:button[展开快捷键]");
  await app.press("id:key-down");
  await app.waitUntil(() => Math.abs(gap()) < 20, { timeout: 10000 });
  // 收起或展开快捷键后，画面高矮变了，仍然停在最下面。
  const tall = () => app.layout("id:terminal-screen")?.height ?? 0;
  const before = tall();
  await app.press("role:button[收起快捷键]");
  await app.waitUntil(() => tall() > before + 40);
  await app.waitUntil(() => Math.abs(gap()) < 20);
  await shot("out/demo/04h3-terminal-keys-hidden.png");
  await app.press("role:button[展开快捷键]");
  await app.waitUntil(() => tall() === before);
  await app.waitUntil(() => Math.abs(gap()) < 20);
  await leave();
  await app.waitFor("text:全部会话");

  // 麦克风模式：按住说话，声音和说话快捷键送到 Mac 端；松开后回到待命。演示用的 Mac 端只记数，不碰真实的设备。
  await app.press("id:mode-mic");
  await app.waitFor("text:麦克风待命", { timeout: 10000 });
  expect(app.shows("id:new-session")).toBe(false);
  // 状态下面说明现在有没有收音、怎样开始；快捷操作写明按键发到哪里。
  const detail = () => app.texts("id:mic-detail").join("");
  expect(detail()).toBe("按住下面的按钮说话，松手结束。");
  expect(app.shows("text:发往 Mac 当前窗口")).toBe(true);
  await shot("out/demo/04i-mic-standby.png");
  // “按住”要用逐指触摸的接口，只有无界面引擎支持；别的测试代理上退而用“按住两秒半再松开”的拖动，
  // 两样都不支持时跳过按住，只核对页面和快捷操作。
  const unsupported = (error: unknown) => {
    if (!String(error).includes("unsupported")) throw error;
  };
  let talked = false;
  try {
    await app.touch([{ id: 1, actions: [{ type: "down", target: "id:talk" }] }]);
    await app.waitFor("text:正在收音", { timeout: 10000 });
    await app.waitFor("text:松开结束");
    await shot("out/demo/04j-mic-talking.png");
    await app.touch([{ id: 1, actions: [{ type: "up" }] }]);
    talked = true;
  } catch (error) {
    unsupported(error);
    try {
      await app.drag("id:talk", { x: 0, y: 1 }, { hold: 2500 });
      talked = true;
    } catch (error) {
      unsupported(error);
    }
  }
  console.log(`MIC_HOLD=${talked ? "done" : "skipped"}`);
  await app.waitFor("text:麦克风待命", { timeout: 10000 });
  // 持续收音：点一次开始，再点一次停止，各由 Mac 发一次快捷键。
  await app.press("id:mic-continuous");
  await app.waitUntil(() => app.shows("text:点击开始说话") && app.enabled("id:talk-toggle"), {
    timeout: 10000,
  });
  expect(detail()).toBe("现在没有收音。点下面的按钮，或在 Mac 上按说话快捷键开始。");
  await shot("out/demo/04l-mic-continuous.png");
  await app.press("id:talk-toggle");
  await app.waitFor("text:正在收音", { timeout: 10000 });
  await app.waitFor("text:点击停止说话");
  expect(detail()).toBe("声音正在传到 Mac。停止说话后，如果还有应用在读取“轻码”，会继续收音。");
  await new Promise((resolve) => setTimeout(resolve, 1500));
  await shot("out/demo/04m-mic-continuous-talking.png");
  await app.press("id:talk-toggle");
  await app.waitFor("text:点击开始说话", { timeout: 10000 });
  await app.press("id:mic-hold");
  await app.waitFor("text:按住说话");
  await app.waitFor("text:麦克风待命", { timeout: 10000 });
  await app.press("id:mic-key-return");
  // 回到会话模式，在“演示控制”的画面上核对 Mac 端收到了什么：每轮说话一对快捷键、一次回车，以及播出去的音频帧。
  await app.press("id:mode-sessions");
  await app.waitFor("text:全部会话");
  await app.press("id:session-CTL");
  const reached = talked ? /麦克风：播放了 [1-9]\d* 帧，发键 5 次/ : /麦克风：播放了 [1-9]\d* 帧，发键 3 次/;
  await app.waitUntil(() => reached.test(app.texts("id:terminal").join("")), { timeout: 10000 });
  await shot("out/demo/04k-mic-reached-mac.png");
  await leave();
  await app.waitFor("text:全部会话");

  // 下拉刷新：Mac 上多了一个会话但没人通知，下拉才看得到。
  // 只有鼠标的目标(macOS 窗口)没有下拉手势，上面也按不住说话，一起跳过。
  if (talked) {
    await control("hidden");
    await leave();
    await app.waitFor("text:全部会话");
    await new Promise((resolve) => setTimeout(resolve, 1500));
    expect(app.shows("text:刚打开的终端")).toBe(false);
    await app.drag("id:session-S1", { x: 0, y: 360 });
    await app.waitFor("text:刚打开的终端", { timeout: 10000 });
    await shot("out/demo/04l-pulled.png");
    await app.press("id:session-S2");
    await app.waitFor("id:tab-terminal", { timeout: 10000 });
    await app.press("id:tab-terminal");
    await app.waitUntil(() => codex().includes("Ask Codex"), { timeout: 10000 });
    // 全屏界面的终端没有更早的行可读：在顶部下拉就请它自己往上翻一页，翻出来的接在上面，原来看着的还在。细节见 paging.test.tsx。
    const pageUp = async () => {
      // 内容不满一屏时没有东西可滚。
      await app.scroll("id:terminal-screen", -3000).catch(() => undefined);
      await app.drag("id:terminal-screen", { x: 0, y: 360 });
    };
    const backToLatest = async () => {
      await app.press("id:back-to-latest");
      await app.waitUntil(() => codex().includes("改好了，每页 200 条"), { timeout: 10000 });
      await app.waitUntil(() => !app.shows("id:back-to-latest"));
    };
    await pageUp();
    await app.waitUntil(() => codex().includes("第 150 条更早的输出"), { timeout: 10000 });
    expect(codex().includes("改好了，每页 200 条")).toBe(true);
    await app.waitFor("id:back-to-latest");
    await shot("out/demo/04l2-paged.png");
    // 点一下就回到最新，不用一路滑回去。
    await pageUp();
    await app.waitUntil(() => codex().includes("第 60 条更早的输出"), { timeout: 10000 });
    await backToLatest();
    // 翻上去以后按方向键，Codex 自己不会回来；要操作就得看现在的画面，所以手机请它回到最新。按 Esc 它自己会回来。
    await pageUp();
    await app.waitUntil(() => codex().includes("第 150 条更早的输出"), { timeout: 10000 });
    await app.waitFor("id:back-to-latest");
    await showBar();
    await app.press("role:button[展开快捷键]");
    await app.press("id:key-down");
    await app.waitUntil(() => !codex().includes("第 150 条更早的输出"), { timeout: 10000 });
    await app.waitUntil(() => !app.shows("id:back-to-latest"));
    await pageUp();
    await app.waitUntil(() => codex().includes("第 150 条更早的输出"), { timeout: 10000 });
    await app.press("id:key-esc");
    await app.waitUntil(() => codex().includes("改好了，每页 200 条"), { timeout: 10000 });
    await app.waitUntil(() => !app.shows("id:back-to-latest"));
    await app.press("role:button[收起快捷键]");
    // 翻到最早的一屏再下拉：没有更早的了，手机上的画面留在原处。
    while (!codex().includes("第 1 条更早的输出")) {
      await pageUp();
      await new Promise((resolve) => setTimeout(resolve, 900));
    }
    await pageUp();
    await new Promise((resolve) => setTimeout(resolve, 1000));
    // 停在最上面。能滚的距离随屏幕大小不同，大屏手机上不到 300。
    expect(codexGap()).toBeGreaterThan(200);
    // 去“对话”看一眼再回来，从最新的看起。
    await showBar();
    await app.press("id:tab-conversation");
    await app.waitFor("id:chat-screen", { timeout: 10000 });
    await app.press("id:tab-terminal");
    await app.waitUntil(() => codex().includes("改好了，每页 200 条"), { timeout: 10000 });
    await app.waitUntil(() => !app.shows("id:back-to-latest"));
    expect(codex().includes("第 1 条更早的输出")).toBe(false);
    await leave();
    await app.waitFor("text:全部会话");
    console.log("PULL=done");
  }

  // 等待确认的会话置顶。
  await control("wait");
  await leave();
  await app.waitFor("text:待你确认 1", { timeout: 10000 });
  await shot("out/demo/05-pending.png");
  // 等待确认的会话点进去直接是终端：只有那里能答复，不用再多点一次。
  await app.press("id:pending-S1");
  await app.waitUntil(() => app.texts("id:terminal").join("").includes("Do you want to proceed?"), {
    timeout: 10000,
  });
  // 发文字之前就说明这时要用按键答复。
  await app.waitFor("id:waiting-hint");
  await shot("out/demo/06-pending-opens-terminal.png");
  // 对话仍然可以切过去看，那里有一条提示可以回到终端。
  await app.waitFor("id:tab-conversation", { timeout: 10000 });
  await app.press("id:tab-conversation");
  await app.waitFor("id:go-terminal", { timeout: 10000 });
  await shot("out/demo/06b-conversation-waiting.png");
  await app.press("id:go-terminal");
  await app.waitUntil(() => app.texts("id:terminal").join("").includes("Do you want to proceed?"), {
    timeout: 10000,
  });
  // 对话框开着时文字发不进去，方向键和回车可以：输入框里还有字，按钮也是“回车”，那些字留着。
  await app.paste("id:draft", { text: "这句话不该发出去" });
  await app.submit("id:draft");
  await app.waitFor("text:该会话正在等待确认，请先处理", { timeout: 10000 });
  await shot("out/demo/07-blocked-by-dialog.png");
  await app.press("id:key-down");
  await app.waitUntil(() => !app.shows("text:该会话正在等待确认，请先处理"), { timeout: 10000 });
  await app.press("role:button[回车]");
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(app.value("id:draft")).toBe("这句话不该发出去");
  await leave();
  await app.waitFor("text:全部会话");

  await control("idle");
  await leave();
  await app.waitUntil(() => !app.shows("text:待你确认 1"), { timeout: 10000 });

  // 正看着的会话弹出确认框：自己收起过的快捷键重新露出来。
  await control("wait-twice");
  await leave();
  await app.press("id:session-S1");
  await app.waitFor("id:chat-screen", { timeout: 10000 });
  await app.press("role:button[展开快捷键]");
  await app.waitFor("id:key-esc");
  await app.press("role:button[收起快捷键]");
  await app.waitUntil(() => !app.shows("id:key-esc"));
  await app.waitFor("id:go-terminal", { timeout: 25000 });
  await app.waitFor("id:key-esc");
  // 这一次收起了，确认框消失后又弹出一个，仍然要露出来。
  await app.press("role:button[收起快捷键]");
  await app.waitUntil(() => !app.shows("id:key-esc"));
  await app.waitUntil(() => !app.shows("id:go-terminal"), { timeout: 15000 });
  await app.waitFor("id:go-terminal", { timeout: 15000 });
  await app.waitFor("id:key-esc");
  await leave();
  await control("idle");
  await leave();
  await app.waitUntil(() => !app.shows("text:待你确认 1"), { timeout: 10000 });

  // Codex 提了问题：它还在接着工作，屏幕上也没有确认框，同样置顶。点进去是对话，直接发一句话就是回答。
  await control("ask");
  await leave();
  await app.waitFor("id:pending-S2", { timeout: 10000 });
  await app.waitFor("text:等你回答");
  await shot("out/demo/07b-question-pending.png");
  await app.press("id:pending-S2");
  await app.waitFor("id:chat-screen", { timeout: 10000 });
  await app.waitFor("text:正在等你回答，直接在下面输入就行。");
  expect(app.shows("id:key-esc")).toBe(false);
  expect(app.shows("id:go-terminal")).toBe(false);
  await shot("out/demo/07c-question.png");
  await app.paste("id:draft", { text: "跳过并记下来" });
  await app.press("role:button[发送]");
  await app.waitUntil(() => !app.shows("id:waiting-hint"), { timeout: 10000 });
  await app.waitFor("text:跳过并记下来", { timeout: 10000 });
  await shot("out/demo/07d-question-answered.png");
  await leave();
  await app.waitFor("text:全部会话");
  await app.waitUntil(() => !app.shows("id:pending-S2"), { timeout: 10000 });

  // Codex 生成的图，大到要缩小以后才传得下。
  await control("draw");
  await leave();
  await app.press("id:session-S2");
  await app.waitFor("text:生成图片", { timeout: 20000 });
  await app.press("id:view-picture");
  await app.waitFor("id:picture", { timeout: 20000 });
  await shot("out/demo/07e-codex-picture.png");
  await leave();
  await app.waitFor("text:全部会话");

  // Mac 关闭手机输入：输入区停用并说明原因，恢复后提示消失。
  await control("input-off");
  await app.waitFor("text:Mac 已关闭手机输入", { timeout: 10000 });
  await shot("out/demo/08-input-off.png");
  await app.waitUntil(() => !app.shows("text:Mac 已关闭手机输入"), { timeout: 15000 });

  // 正在看的会话被关闭：提示后回到列表。
  await say("close");
  await leave();
  await app.press("id:session-S3");
  await app.waitFor("text:会话已关闭", { timeout: 25000 });
  await shot("out/demo/09-session-closed.png");
  await app.waitFor("text:全部会话", { timeout: 10000 });

  // 正在看对话时会话被关闭，同样要知道。
  await control("close-codex");
  await leave();
  await app.press("id:session-S2");
  await app.waitFor("id:chat-screen", { timeout: 10000 });
  await app.waitFor("text:会话已关闭", { timeout: 25000 });
  await app.waitFor("text:全部会话", { timeout: 10000 });

  // 慢网下看图：还没取来就切到终端，再切回来照样显示，不会一直停在“正在读取”。
  await control("slow");
  await new Promise((resolve) => setTimeout(resolve, 1000));
  await leave();
  await app.press("id:session-S1");
  await app.waitFor("id:view-picture", { timeout: 20000 });
  await app.press("id:view-picture");
  await app.press("id:tab-terminal");
  await new Promise((resolve) => setTimeout(resolve, 3000));
  await app.press("id:tab-conversation");
  await app.waitFor("id:picture", { timeout: 10000 });

}, 900_000);
