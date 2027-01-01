// 在真实窗口里走一遍 Mac 端的主流程并截图，用来查看实际渲染结果。
//
// 执行：nsh test flow.test.tsx --target macos --headless
//
// 测试会把配对文本打印成一行 PAIRING=…，并等一台手机用它配对(crates/ch-client 的 lan_phone 示例)；
// 没有手机来配对时，60 秒后跳过设备列表和撤销这两步。
import { expect, open, test } from "nsh/test";

test("首次启动后配对手机并撤销", async () => {
  const app = await open(".");

  // 还没有配对过手机时，主窗口会自己打开，停在“手机”这一页。第一版不做中继，界面上不出现它。
  await app.waitFor("id:start-pairing", { timeout: 20000 });
  await app.waitFor("id:tailscale-state");
  expect(app.texts().join("")).not.toContain("中继");
  await app.screenshot("out/01-phones.png");

  // 配对的二维码单独弹出，关掉以后回到原来的页面。
  await app.press("id:start-pairing");
  await app.waitFor("id:pairing-qr");
  await app.press("id:hide-pairing");
  await app.waitUntil(() => !app.shows("id:pairing-qr"), { timeout: 5000 });
  await app.press("id:start-pairing");
  await app.waitFor("id:pairing-text");
  const pairing = app.texts("id:pairing-text").join("");
  expect(pairing.startsWith("chn1:")).toBe(true);
  await app.screenshot("out/02-pairing.png");
  console.log(`PAIRING=${pairing}`);

  let paired = true;
  try {
    await app.waitUntil(() => app.texts("id:device-state").join("") === "在线", { timeout: 60000 });
  } catch {
    paired = false;
  }
  if (paired) {
    // 那份配对文本已经用过了，对话框自己关闭。
    expect(app.shows("id:pairing-qr")).toBe(false);
    await app.screenshot("out/03-phone-online.png");
    // 撤销前会弹出系统的确认框。等这台手机离线、列表里的这一行重建之后再选“撤销配对”，撤销仍要生效。
    let asked = "";
    app.onDialog(async (dialog) => {
      asked = dialog.title ?? "";
      await app.waitUntil(() => app.texts("id:device-state").join("") === "不在线", { timeout: 30000 });
      return "撤销配对";
    });
    await app.press("role:button[撤销]");
    expect(asked).toContain("的配对？");
    await app.waitFor("text:还没有配对的手机。", { timeout: 10000 });
  } else {
    await app.press("id:hide-pairing");
  }

  await app.press("id:toggle-input");
  await app.waitUntil(() => app.texts("id:input-state").join("").includes("已关闭"), { timeout: 5000 });
  // 名称没有按回车就换到别的分类，也要保存；清空等于不改。
  const name = app.value("id:mac-name") ?? "";
  expect(name.length > 0).toBe(true);
  await app.clear("id:mac-name");
  await app.paste("id:mac-name", { text: " 工作室的 Mac " });
  await app.press("id:page-sessions");
  await app.waitFor("id:command-claude");
  await app.press("id:page-phones");
  await app.waitUntil(() => app.value("id:mac-name") === "工作室的 Mac", { timeout: 5000 });
  await app.clear("id:mac-name");
  await app.press("id:page-sessions");
  await app.waitFor("id:command-claude");
  await app.press("id:page-phones");
  await app.waitUntil(() => app.value("id:mac-name") === "工作室的 Mac", { timeout: 5000 });
  await app.screenshot("out/04-input-off.png");

  // 启动命令：不填时看得到默认的；按回车保存以后，框里是实际保存的内容。
  await app.press("id:page-sessions");
  await app.waitFor("id:command-claude");
  expect(app.value("id:command-claude")).toBe("");
  await app.paste("id:command-claude", { text: " ~/bin/my-claude --model opus " });
  expect(app.shows("text:已保存")).toBe(false);
  await app.keyboard.press("Enter");
  await app.waitUntil(() => app.value("id:command-claude") === "~/bin/my-claude --model opus", { timeout: 5000 });
  await app.waitFor("text:已保存");
  expect(app.value("id:command-codex")).toBe("");
  await app.screenshot("out/05-sessions.png");
  // 再改时不能还写着“已保存”。
  await app.paste("id:command-claude", { text: " --verbose" });
  await app.waitUntil(() => !app.shows("text:已保存"), { timeout: 5000 });

  // 换说话快捷键立即生效，“不发送”也是一种选择。
  await app.press("id:page-microphone");
  await app.waitFor("id:shortcut-record");
  expect(app.texts("id:mic-holder").join("")).toBe("没有");
  const shortcut = () => app.texts("id:shortcut-record").join("");
  await app.press("id:shortcut-none");
  await app.waitUntil(() => shortcut() === "不发送", { timeout: 5000 });
  expect(app.shows("id:shortcut-none")).toBe(false);
  await app.screenshot("out/06-microphone.png");

  // 点按键框开始录制，再点一次放弃，原来的选择不变。用临时数据目录运行时不装真实的键盘监听，所以录不到按键。
  await app.press("id:shortcut-record");
  await app.waitUntil(() => shortcut() === "按下快捷键…", { timeout: 5000 });
  expect(app.shows("id:shortcut-default")).toBe(false);
  await app.screenshot("out/07-recording.png");
  await app.press("id:shortcut-record");
  await app.waitUntil(() => shortcut() === "不发送", { timeout: 5000 });
  await app.press("id:shortcut-default");
  await app.waitUntil(() => shortcut() === "右⌘", { timeout: 5000 });
  // 录制时换到别的分类就停下，回来不再是录制中。
  await app.press("id:shortcut-record");
  await app.waitUntil(() => shortcut() === "按下快捷键…", { timeout: 5000 });
  await app.press("id:page-sessions");
  await app.waitFor("id:command-claude");
  await app.press("id:page-microphone");
  await app.waitUntil(() => shortcut() === "右⌘", { timeout: 5000 });

  // 通用：不休眠立即生效，换到别的分类再回来还开着。测试里的应用不是安装好的，登录项设置不了，要说明原因。
  const look = (id: string) => JSON.stringify(app.viewStyle(id));
  await app.press("id:page-general");
  await app.waitFor("id:toggle-awake");
  const off = look("id:toggle-awake");
  expect(look("id:toggle-login")).toBe(off);
  await app.press("id:toggle-awake");
  await app.waitUntil(() => look("id:toggle-awake") !== off, { timeout: 5000 });
  await app.press("id:page-phones");
  await app.waitFor("id:lan-state");
  await app.press("id:page-general");
  await app.waitFor("id:toggle-awake");
  expect(look("id:toggle-awake") === off).toBe(false);
  await app.screenshot("out/09-general.png");
  await app.press("id:toggle-login");
  await app.waitFor("text:现在的运行方式不能设置，请用安装好的轻码。", { timeout: 5000 });
  expect(look("id:toggle-login")).toBe(off);
  await app.press("id:page-microphone");
  await app.waitFor("id:shortcut-record");

  await app.setColorScheme("dark");
  await app.screenshot("out/08-dark-microphone.png");
  await app.press("id:page-phones");
  await app.waitFor("id:lan-state");
  await app.screenshot("out/08-dark-phones.png");
  await app.press("id:start-pairing");
  await app.waitFor("id:pairing-qr");
  await app.screenshot("out/08-dark-pairing.png");
}, 180_000);
