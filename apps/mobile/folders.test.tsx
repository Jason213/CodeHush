// 新建工作区时选目录：最近用过的、旁边的文件夹、搜索、输入路径，以及到“选择目录”页逐级找。
//
// 准备和运行方法同 demo.test.tsx。
import { expect, open, test } from "nsh/test";

import { dark, pairing } from "./demo.params";

test("新建工作区时不用输入路径也能选到目录", async () => {
  if (!pairing) return; // 没有填参数：跳过
  const app = await open(".");
  // 无界面引擎截不了图。
  const shot = async (name: string) => {
    await new Promise((resolve) => setTimeout(resolve, 800));
    try {
      await app.screenshot(`out/demo/folders-${name}${dark ? "-dark" : ""}.png`);
    } catch (error) {
      if (!String(error).includes("real platform")) throw error;
    }
  };
  if (dark) await app.setColorScheme("dark");
  await app.waitFor("text:你现在怎么用？", { timeout: 20000 });
  await app.press("id:guide-away");
  await app.press("role:button[下一步]");
  await app.press("role:button[去配对]");
  await app.press("id:pairing-paste");
  await app.waitFor("id:pairing-text");
  await app.paste("id:pairing-text", { text: pairing });
  await app.press("role:button[配对]");
  await app.waitFor("text:全部会话", { timeout: 20000 });

  const start = async () => {
    await app.press("id:new-session");
    await app.waitFor("id:place-new", { timeout: 10000 });
    await app.press("id:launch-terminal");
    await app.press("id:place-new");
    await app.waitFor("id:near-billing", { timeout: 10000 });
  };
  const search = async (text: string) => {
    await app.clear("id:typed-directory");
    if (text) await app.paste("id:typed-directory", { text });
  };
  const missing = () => app.shows("text:先选一个目录，或输入路径。");

  await start();
  // 最近用过的在上面，下面不再重复；隐藏的文件夹和文件不出现。
  expect(app.shows("id:dir-rate-limit")).toBe(true);
  expect(app.shows("id:dir-log-tools")).toBe(true);
  for (const name of ["rate-limit", "log-tools", ".cache", "notes.txt"]) {
    expect(app.shows(`id:near-${name}`)).toBe(false);
  }
  // 一次只列八个，其余的到下一页看。
  expect(app.shows("id:near-search")).toBe(true);
  expect(app.shows("id:near-video-subtitle")).toBe(false);
  await app.waitFor("text:查看更多，或浏览其他位置…");
  expect(missing()).toBe(true);
  await app.press("id:near-billing");
  await app.waitUntil(() => app.texts("id:create-where").join("").endsWith("/billing。"));
  expect(missing()).toBe(false);
  await shot("01-new-workspace");

  // 搜索时换掉之前选的，免得按输入的字找不到、却建到了别处。
  await search("LOG");
  await app.waitFor("id:found-catalog");
  expect(app.shows("id:found-log-tools")).toBe(true);
  expect(app.shows("id:found-login")).toBe(true);
  expect(app.shows("id:near-billing")).toBe(false);
  expect(missing()).toBe(true);
  await app.press("id:found-catalog");
  await app.waitUntil(() => !missing());
  await shot("02-search");
  await search("没有这个");
  await app.waitFor("text:没有找到。可以输入完整的路径，如 ~/project/demo。");
  await search("~/project/demo");
  await app.waitFor("text:新工作区放在 ~/project/demo。");
  expect(missing()).toBe(false);
  await search("");

  // 逐级找：进去、回上一级，选好回到新建页，之前填的都还在。
  await app.press("id:enter-near-login");
  await app.waitFor("id:folder-src", { timeout: 10000 });
  expect(app.shows("id:folder-tests")).toBe(true);
  await app.press("id:folder-up");
  await app.waitFor("id:folder-video-subtitle", { timeout: 10000 });
  await shot("03-browse");
  await app.press("id:folder-login");
  await app.waitFor("id:folder-src", { timeout: 10000 });
  await app.press("id:folder-src");
  await app.waitFor("text:里面没有别的文件夹。", { timeout: 10000 });
  await app.press("role:button[用 src 这个目录]");
  // 选的不在列出来的两组里，单独显示在最上面。
  await app.waitFor("id:picked-folder", { timeout: 10000 });
  expect(app.texts("id:picked-folder").join("")).toContain("src");
  expect(app.texts("id:create-where").join("")).toContain("login/src");
  expect(missing()).toBe(false);
  await shot("04-picked");
  await app.press("role:button[新建]");
  await app.waitFor("id:terminal", { timeout: 10000 });
  await app.press("id:terminal-screen", { position: { x: 5, y: 200 } });
  await new Promise((resolve) => setTimeout(resolve, 300));
  await app.press("role:button[返回]");
  await app.waitFor("text:全部会话");

  // 刚用过的排到最前面。
  await start();
  const recent = app.texts("id:recent-folders").join("\n");
  expect(recent.indexOf("login/src")).toBeGreaterThan(-1);
  expect(recent.indexOf("login/src")).toBeLessThan(recent.indexOf("rate-limit"));
}, 120_000);
