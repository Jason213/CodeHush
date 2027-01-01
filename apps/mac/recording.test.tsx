// 录制说话快捷键时切到别的应用，要自动停止录制：录制期间键盘都被拦着，不能把用户在别处按的键录下来。
//
// 执行：nsh test recording.test.tsx --headless
//
// 用 CH_MAC_DATA_DIR 指向临时目录运行，这时不装真实的键盘监听。只有无界面引擎能模拟切换应用。
import { expect, open, test } from "nsh/test";

test("切到别的应用时停止录制，快捷键不变", async () => {
  const app = await open(".");
  await app.waitFor("id:page-microphone", { timeout: 20000 });
  await app.press("id:page-microphone");
  await app.waitFor("id:shortcut-record");
  const shortcut = () => app.texts("id:shortcut-record").join("");
  expect(shortcut()).toBe("右⌘");

  await app.press("id:shortcut-record");
  await app.waitUntil(() => shortcut() === "按下快捷键…", { timeout: 5000 });
  await app.setLifecycle("inactive");
  await app.waitUntil(() => shortcut() === "右⌘", { timeout: 5000 });

  // 回来以后还能重新录制。
  await app.setLifecycle("active");
  await app.press("id:shortcut-record");
  await app.waitUntil(() => shortcut() === "按下快捷键…", { timeout: 5000 });
});
