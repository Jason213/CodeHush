// 网页版的锁屏提醒：网页不在运行时，浏览器收到 Mac 的推送后唤醒这一小段。
// 不缓存页面：没有连上 Mac 时打开网页也做不了什么，缓存只会让更新晚到。

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));

self.addEventListener("push", (event) => {
  const count = event.data?.json().count ?? 1;
  event.waitUntil(
    Promise.all([
      self.registration.showNotification("轻码", {
        body: count > 1 ? `有 ${count} 个会话等你确认` : "有会话等你确认",
        // 同一个标记的提醒只留最新的一条。
        tag: "waiting",
        renotify: true,
      }),
      self.navigator.setAppBadge?.(count),
    ]),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(
    self.clients
      .matchAll({ type: "window", includeUncontrolled: true })
      .then((pages) => (pages.length ? pages[0].focus() : self.clients.openWindow("./"))),
  );
});
