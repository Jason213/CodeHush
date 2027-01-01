// “网页版”这一页：打开后给出网址和二维码，关掉后收起。
//
// 先运行 scripts/build_web.sh，再执行：
//   CH_MAC_DATA_DIR=<临时目录> CH_MAC_WEB_DIR=$PWD/web nsh test web.test.tsx --target macos --headless
// 用临时数据目录时不经 Tailscale，网址只在本机打得开。没有带上网页时跳过。
import { expect, open, test } from "nsh/test";

test("打开和关闭网页版", async () => {
  const app = await open(".");
  await app.waitFor("id:start-pairing", { timeout: 20000 });
  if (!app.shows("id:page-web")) return;
  await app.press("id:page-web");
  await app.waitFor("id:toggle-web");
  expect(app.shows("id:web-address")).toBe(false);

  await app.press("id:toggle-web");
  await app.waitFor("id:web-address", { timeout: 10000 });
  const address = app.texts("id:web-address").join("");
  expect(address).toContain("http://127.0.0.1:");
  await app.waitFor("id:web-qr");
  await app.screenshot("out/09-web.png");
  console.log(`WEB=${address}`);

  await app.press("id:toggle-web");
  await app.waitUntil(() => !app.shows("id:web-address") && !app.shows("id:web-qr"), { timeout: 10000 });
});
