package io.github.codefionn.schnellui;

import android.app.Activity;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Color;
import android.os.Build;
import android.os.Bundle;
import android.util.Log;
import android.util.TypedValue;
import android.view.KeyEvent;
import android.view.View;
import android.view.WindowInsets;
import android.widget.FrameLayout;
import android.widget.TextView;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

/**
 * Hosts a native schnellui app in platform views. The library to load comes from the
 * {@code schnellui.lib} meta-data entry of the activity, for example {@code android_native}.
 *
 * <p>Declare {@code android:configChanges} for orientation and screen size on the activity
 * so a rotation reaches {@link #onConfigurationChanged} and the views survive.
 *
 * <p>The Rust app outlives the activity instance across a configuration change. A night mode
 * or density change recreates the activity so the window and every view pick up the new
 * theme, and the new instance rebuilds its views from the same app. Signals keep their values.
 */
public class SchnellActivity extends Activity {
    private static final String TAG = "SchnellUI";
    private static final String META_LIB = "schnellui.lib";

    private FrameLayout container;
    private ViewApplier applier;
    private long app;
    private boolean dark;
    private float mountDensity;
    private float lastW = -1;
    private float lastH = -1;
    /** The OnBackInvokedCallback that sends DISMISS to a spotlight, on API 33 and later. */
    private Object backCallback;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        container = new FrameLayout(this);
        setContentView(container);
        container.setOnApplyWindowInsetsListener(SchnellActivity::applyInsets);
        container.addOnLayoutChangeListener(
                (v, l, t, r, b, ol, ot, or, ob) -> onContainerSize());

        String lib = readLibName();
        if (lib == null) {
            showError("Missing meta-data " + META_LIB + " in the manifest.");
            return;
        }
        try {
            SchnellBridge.load(lib);
        } catch (UnsatisfiedLinkError e) {
            Log.e(TAG, "cannot load lib" + lib + ".so", e);
            showError("Cannot load lib" + lib + ".so.\nBuild it with android/build-rust.sh.");
            return;
        }
        Object retained = getLastNonConfigurationInstance();
        if (retained instanceof Long && (Long) retained != 0) {
            app = (Long) retained;
            attach();
        } else {
            mount();
        }
    }

    @Override
    public Object onRetainNonConfigurationInstance() {
        return app == 0 ? null : Long.valueOf(app);
    }

    private String readLibName() {
        try {
            ActivityInfo info = getPackageManager().getActivityInfo(
                    getComponentName(), PackageManager.GET_META_DATA);
            return info.metaData == null ? null : info.metaData.getString(META_LIB);
        } catch (PackageManager.NameNotFoundException e) {
            return null;
        }
    }

    private void showError(String message) {
        TextView t = new TextView(this);
        t.setText(message);
        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        t.setPadding(48, 96, 48, 48);
        container.addView(t);
    }

    private boolean isDark() {
        int night = getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        return night == Configuration.UI_MODE_NIGHT_YES;
    }

    private void mount() {
        dark = isDark();
        float density = getResources().getDisplayMetrics().density;
        mountDensity = density;
        Configuration c = getResources().getConfiguration();
        lastW = c.screenWidthDp;
        lastH = c.screenHeightDp;
        app = SchnellBridge.nativeMount(lastW, lastH, density, dark);
        buildViews();
    }

    /** Builds views for an app that an earlier activity instance mounted. */
    private void attach() {
        dark = isDark();
        mountDensity = getResources().getDisplayMetrics().density;
        // The first layout pass reports the real size. Rust answers null if it is unchanged.
        lastW = -1;
        lastH = -1;
        buildViews();
    }

    private void buildViews() {
        applier = new ViewApplier(this, container, new EventGate(SchnellBridge.sinkFor(app)));
        applier.setBackListener(this::onBackInterest);
        // Register before the render. A request made during or after the render snapshot
        // then posts a task that runs after this method returns and applies the diff.
        SchnellBridge.register(app, applier);
        applier.apply(SchnellBridge.nativeRender(app));
    }

    /**
     * Back and Escape dismiss a spotlight that the app handles. Targeting API 36 and later,
     * onBackPressed is no longer called, so API 33 and later register a callback while one
     * is shown.
     */
    private void onBackInterest(boolean wanted) {
        if (Build.VERSION.SDK_INT < 33) {
            return;
        }
        if (wanted && backCallback == null) {
            backCallback = BackApi33.register(this, this::dismissSpotlight);
        } else if (!wanted && backCallback != null) {
            BackApi33.unregister(this, backCallback);
            backCallback = null;
        }
    }

    private void dismissSpotlight() {
        if (applier != null) {
            applier.dismissTopSpotlight();
        }
    }

    /** Keeps the API 33 types out of the verification of the rest of the class. */
    private static final class BackApi33 {
        static Object register(Activity activity, Runnable action) {
            OnBackInvokedCallback callback = action::run;
            activity.getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback);
            return callback;
        }

        static void unregister(Activity activity, Object callback) {
            activity.getOnBackInvokedDispatcher()
                    .unregisterOnBackInvokedCallback((OnBackInvokedCallback) callback);
        }
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (applier != null && applier.dismissTopSpotlight()) {
            return;
        }
        super.onBackPressed();
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (event.getKeyCode() == KeyEvent.KEYCODE_ESCAPE
                && event.getAction() == KeyEvent.ACTION_UP
                && applier != null && applier.dismissTopSpotlight()) {
            return true;
        }
        return super.dispatchKeyEvent(event);
    }

    /** Drops the views and keeps the Rust app for the next activity instance. */
    private void detach() {
        if (app != 0) {
            SchnellBridge.unregister(app);
        }
        app = 0;
        if (applier != null) {
            applier.reset();
            applier = null;
        }
    }

    private void unmount() {
        if (app != 0) {
            SchnellBridge.unregister(app);
            SchnellBridge.nativeUnmount(app);
            app = 0;
        }
        if (applier != null) {
            applier.reset();
            applier = null;
        }
    }

    /** Reports the content size, minus the insets padding, in dp. */
    private void onContainerSize() {
        if (app == 0) {
            return;
        }
        float density = getResources().getDisplayMetrics().density;
        int w = container.getWidth() - container.getPaddingLeft() - container.getPaddingRight();
        int h = container.getHeight() - container.getPaddingTop() - container.getPaddingBottom();
        if (w <= 0 || h <= 0) {
            return;
        }
        resize(w / density, h / density);
    }

    private void resize(float wDp, float hDp) {
        if (Math.abs(wDp - lastW) < 0.01f && Math.abs(hDp - lastH) < 0.01f) {
            return;
        }
        lastW = wDp;
        lastH = hDp;
        if (applier == null) {
            return;
        }
        applier.apply(SchnellBridge.nativeResize(app, wDp, hDp));
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (app == 0) {
            return;
        }
        if (isDark() != dark || getResources().getDisplayMetrics().density != mountDensity) {
            // The window theme and the dp to px factor are fixed when the activity starts.
            // Recreating keeps the Rust app through onRetainNonConfigurationInstance.
            recreate();
        } else {
            onContainerSize();
        }
    }

    @Override
    protected void onDestroy() {
        if (isChangingConfigurations()) {
            detach();
        } else {
            unmount();
        }
        super.onDestroy();
    }

    /** Keeps content out of the system bars, display cutout and the keyboard. */
    private static WindowInsets applyInsets(View v, WindowInsets insets) {
        int l;
        int t;
        int r;
        int b;
        if (Build.VERSION.SDK_INT >= 30) {
            android.graphics.Insets i = insets.getInsets(
                    WindowInsets.Type.systemBars()
                            | WindowInsets.Type.displayCutout()
                            | WindowInsets.Type.ime());
            l = i.left;
            t = i.top;
            r = i.right;
            b = i.bottom;
        } else {
            l = insets.getSystemWindowInsetLeft();
            t = insets.getSystemWindowInsetTop();
            r = insets.getSystemWindowInsetRight();
            b = insets.getSystemWindowInsetBottom();
        }
        v.setPadding(l, t, r, b);
        return Build.VERSION.SDK_INT >= 30 ? WindowInsets.CONSUMED : insets.consumeSystemWindowInsets();
    }
}
