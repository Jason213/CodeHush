package com.codehush.next.mobile;

import android.app.Activity;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.graphics.SurfaceTexture;
import android.hardware.Camera;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.view.Gravity;
import android.view.TextureView;
import android.view.View;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.TextView;

import java.util.List;

/**
 * 扫码页：全屏相机画面，每一帧交给 Rust 找二维码。扫到配对文本返回 {@link #RESULT_OK}，
 * 相机打不开返回 {@link #NO_CAMERA}，用户返回或取消时是系统默认的“已取消”。
 *
 * <p>用旧的 {@link Camera} 接口：只要预览和取帧，它在所有系统版本上都可用，代码比 camera2 少得多。
 */
@SuppressWarnings("deprecation")
public final class ScanActivity extends Activity implements TextureView.SurfaceTextureListener {
    /** 相机打不开时的结果码。 */
    static final int NO_CAMERA = 1;

    private TextureView screen;
    private TextView hint;
    private Camera camera;
    private Camera.Size size;
    /** 解码放在这个线程，不卡界面。 */
    private HandlerThread worker;
    private Handler decoder;

    /**
     * 看一帧 NV21 画面，由 Rust 实现。
     *
     * @return 0 没有二维码，1 是配对文本，2 是别的二维码
     */
    private static native int offer(byte[] frame, int width, int height);

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        float dp = getResources().getDisplayMetrics().density;
        FrameLayout root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);
        screen = new TextureView(this);
        screen.setSurfaceTextureListener(this);
        root.addView(screen);
        root.addView(new Finder(this));

        hint = label("对准 Mac 上显示的配对二维码", 16);
        FrameLayout.LayoutParams below = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.TOP);
        root.addView(hint, below);
        root.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) ->
                hint.setTranslationY(Finder.box(r - l, b - t).bottom + 20 * dp));

        TextView cancel = label("取消", 17);
        cancel.setMinHeight((int) (48 * dp));
        cancel.setMinWidth((int) (120 * dp));
        cancel.setOnClickListener(v -> finish());
        FrameLayout.LayoutParams bottom = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL);
        bottom.bottomMargin = (int) (56 * dp);
        root.addView(cancel, bottom);
        setContentView(root);
    }

    private TextView label(String text, int size) {
        TextView view = new TextView(this);
        view.setText(text);
        view.setTextColor(Color.WHITE);
        view.setTextSize(size);
        view.setGravity(Gravity.CENTER);
        view.setTypeface(view.getTypeface(), android.graphics.Typeface.BOLD);
        return view;
    }

    @Override
    protected void onResume() {
        super.onResume();
        worker = new HandlerThread("scan");
        worker.start();
        decoder = new Handler(worker.getLooper());
        if (screen.isAvailable()) open(screen.getSurfaceTexture());
    }

    @Override
    protected void onPause() {
        super.onPause();
        close();
        worker.quitSafely();
    }

    @Override
    public void onSurfaceTextureAvailable(SurfaceTexture surface, int width, int height) {
        open(surface);
    }

    @Override
    public void onSurfaceTextureSizeChanged(SurfaceTexture surface, int width, int height) {
        fill();
    }

    @Override
    public boolean onSurfaceTextureDestroyed(SurfaceTexture surface) {
        close();
        return true;
    }

    @Override
    public void onSurfaceTextureUpdated(SurfaceTexture surface) {}

    private void open(SurfaceTexture surface) {
        if (camera != null) return;
        try {
            Camera.CameraInfo info = new Camera.CameraInfo();
            int id = 0;
            for (int each = 0; each < Camera.getNumberOfCameras(); each++) {
                Camera.getCameraInfo(each, info);
                id = each;
                if (info.facing == Camera.CameraInfo.CAMERA_FACING_BACK) break;
            }
            camera = Camera.open(id);
            Camera.Parameters options = camera.getParameters();
            size = pick(options.getSupportedPreviewSizes());
            options.setPreviewSize(size.width, size.height);
            if (options.getSupportedFocusModes().contains(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE)) {
                options.setFocusMode(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE);
            }
            camera.setParameters(options);
            // 界面固定竖屏，把画面转正。
            camera.setDisplayOrientation(info.facing == Camera.CameraInfo.CAMERA_FACING_FRONT
                    ? (360 - info.orientation) % 360 : info.orientation);
            camera.setPreviewTexture(surface);
            fill();
            camera.startPreview();
            next();
        } catch (Exception failed) {
            // 相机被别的应用占用、被系统策略禁用时，打开或设置都会抛异常。
            close();
            setResult(NO_CAMERA);
            finish();
        }
    }

    private void close() {
        if (camera == null) return;
        camera.setOneShotPreviewCallback(null);
        camera.stopPreview();
        camera.release();
        camera = null;
    }

    /** 不超过 1920x1080 里最大的一种：太小时密的二维码看不清，太大时解码慢。 */
    private static Camera.Size pick(List<Camera.Size> sizes) {
        Camera.Size best = null;
        for (Camera.Size each : sizes) {
            boolean fits = each.width <= 1920 && each.height <= 1080;
            if (fits && (best == null || each.width * each.height > best.width * best.height)) best = each;
        }
        return best != null ? best : sizes.get(0);
    }

    /** 画面按比例铺满整个屏幕，多出来的部分裁掉。 */
    private void fill() {
        if (size == null) return;
        float width = screen.getWidth(), height = screen.getHeight();
        // 画面转正后，相机的高是屏幕上的宽。
        float picture = (float) size.height / size.width, view = width / height;
        Matrix matrix = new Matrix();
        matrix.setScale(Math.max(1, picture / view), Math.max(1, view / picture), width / 2, height / 2);
        screen.setTransform(matrix);
    }

    /** 要下一帧。上一帧看完才要，解码慢时不会越积越多。 */
    private void next() {
        Camera source = camera;
        if (source == null) return;
        source.setOneShotPreviewCallback((frame, from) -> {
            int width = size.width, height = size.height;
            decoder.post(() -> {
                int seen = offer(frame, width, height);
                runOnUiThread(() -> seen(seen));
            });
        });
    }

    private void seen(int what) {
        if (camera == null) return;
        if (what == 1) {
            setResult(RESULT_OK);
            finish();
            return;
        }
        if (what == 2) hint.setText("这不是轻码的配对二维码");
        next();
    }

    /** 取景框，框外压暗。 */
    private static final class Finder extends View {
        private final Paint shade = new Paint(), line = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final float dp;

        Finder(Context context) {
            super(context);
            dp = getResources().getDisplayMetrics().density;
            shade.setColor(0x80000000);
            line.setColor(Color.WHITE);
            line.setStyle(Paint.Style.STROKE);
            line.setStrokeWidth(3 * dp);
        }

        static RectF box(float width, float height) {
            float side = Math.min(width, height) * 0.7f;
            float left = (width - side) / 2, top = (height - side) * 0.42f;
            return new RectF(left, top, left + side, top + side);
        }

        @Override
        protected void onDraw(Canvas canvas) {
            RectF box = box(getWidth(), getHeight());
            Path outside = new Path();
            outside.setFillType(Path.FillType.EVEN_ODD);
            outside.addRect(0, 0, getWidth(), getHeight(), Path.Direction.CW);
            outside.addRoundRect(box, 24 * dp, 24 * dp, Path.Direction.CW);
            canvas.drawPath(outside, shade);
            canvas.drawRoundRect(box, 24 * dp, 24 * dp, line);
        }
    }
}
