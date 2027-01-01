package com.codehush.next.mobile;

import android.app.Notification;
import android.app.Service;
import android.content.Intent;
import android.os.IBinder;

/**
 * 系统按类名创建前台服务，所以必须有这个类。它只是个空壳：什么时候启停、常驻通知长什么样，都在 Rust 的 {@code android.rs} 里。
 */
public final class LinkService extends Service {
    private static final int NOTICE = 2;

    @Override
    @SuppressWarnings("deprecation")
    public int onStartCommand(Intent intent, int flags, int startId) {
        startForeground(NOTICE, intent.<Notification>getParcelableExtra("notice"));
        // 应用被系统结束以后，单独把服务拉起来没有用：连接不在这里。
        return START_NOT_STICKY;
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
