// 对话里有一长串工具调用时往上翻：好几页都并进同一行，要一直加载到看得见更早的话。
//
// 准备和 demo.test.tsx 一样(运行 demo_host 示例，把配对文本填进 demo.params.ts，留空时跳过)，然后执行：
// nsh test older.test.tsx --headless   (或 --target ios)
import { expect, open, test } from "nsh/test";

import { dark, hasCamera, pairing } from "./demo.params";

test("往上翻到一长串工具调用时，接着加载到有新的内容", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".");
  if (dark) await app.setColorScheme("dark");
  await app.waitFor("id:guide-away", { timeout: 20000 });
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[去配对]");
  await app.press(hasCamera ? "id:pairing-paste" : "role:button[扫码配对]");
  await app.waitFor("id:pairing-text", { timeout: 10000 });
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");
  await app.waitFor("id:session-CTL", { timeout: 20000 });
  await app.press("id:session-CTL");
  await app.waitFor("id:draft", { timeout: 10000 });
  // 读对话记录要慢一些，和隔着网络一样：不然滑动途中每一步都触发一次加载，没等停下就加载完了。
  for (const word of ["steps", "slow"]) {
    await app.paste("id:draft", { text: word });
    await app.press("role:button[发送]");
    await app.waitUntil(() => app.value("id:draft") === "", { timeout: 10000 });
  }
  await app.press("role:button[返回]");
  await app.waitFor("id:session-S1", { timeout: 10000 });
  await app.press("id:session-S1");
  await app.waitFor("text:做完以后的第 40 句", { timeout: 10000 });

  // 滑到离顶还差一点的地方停住，不再碰它。
  const chat = app.layout("id:chat-screen")!;
  const first = () => app.layout("text:做完以后的第 1 句")!.y - chat.y;
  // 正好停在最上面的话，每次刷新也会补一页，看不出有没有接着加载。
  await app.scroll("id:chat-screen", first() - 60);
  await app.waitFor("text:动手之前的第 30 句", { timeout: 25000 });
  // 原来看的那几句还在眼前。
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(first()).toBeGreaterThan(0);
  expect(first()).toBeLessThan(chat.height);
}, 120_000);
