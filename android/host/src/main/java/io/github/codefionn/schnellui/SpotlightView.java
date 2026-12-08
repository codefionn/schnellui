package io.github.codefionn.schnellui;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import android.view.accessibility.AccessibilityNodeInfo;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;

/**
 * The overlay of a Spotlight node. It sits on top of the activity's content, dims everything
 * except a rounded hole around the target view, draws an accent ring around the hole, and hosts
 * the callout: a card with the title, the message and the node's children, plus an arrow aimed
 * at the target.
 *
 * <p>The geometry follows the target. A pre-draw listener and a global layout listener read the
 * target's visible rectangle in window coordinates on each frame, so scrolling, rotation and
 * animations move the hole and the callout. The work is skipped while the inputs are the same.
 * Placement comes from {@link SpotlightMath}.
 *
 * <p>Touches: the callout takes its own. A touch in the hole is not handled here, so the target
 * under it gets it. Any other touch is swallowed while the dim is on, and a tap on it asks to
 * dismiss. With the dim off every touch outside the callout passes through.
 *
 * <p>Theming: the look is the host theme's (the accent for the ring, the surface and its ink for
 * the callout) unless Rust sent a token (see {@code PROP_SPOT_*}). A modal spotlight takes the
 * touches in the hole too. A dialog callout has a larger heading, a rule and a close button.
 *
 * <p>Exempt views (marked above the spotlight) are cut out of the dim like the hole and their
 * touches pass through to them, even when the spotlight is modal. That keeps them where they
 * are in the view tree, so their layout, scrolling and accessibility are untouched.
 */
final class SpotlightView extends FrameLayout {
    /** What the overlay asks the applier for. */
    interface Listener {
        void onDismiss();
    }

    private static final int SCRIM = Color.argb(150, 0, 0, 0);
    // Indices of the colour tokens.
    static final int C_SCRIM = 0;
    static final int C_RING = 1;
    static final int C_SURFACE = 2;
    static final int C_TEXT = 3;
    static final int C_BORDER = 4;
    private static final float RING_DP = 2f;
    private static final float CALLOUT_PADDING_DP = 14f;
    private static final float CALLOUT_GAP_DP = 6f;

    private final float density;
    private final LinearLayout card;
    private final TextView title;
    private final TextView message;
    private final LinearLayout header;
    private final View rule;
    private final TextView close;
    private final GradientDrawable cardBg;
    private final int baseAccent;
    private final int baseSurface;

    private final Paint dimPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint ringPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint arrowFillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint arrowLinePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path dimPath = new Path();
    private final Path arrowFill = new Path();
    private final Path arrowLine = new Path();
    private final RectF hole = new RectF();
    private final Rect visible = new Rect();
    private final Rect reveal = new Rect();
    private final int[] origin = new int[2];

    // Props.
    private int placement = SpotlightMath.AUTO;
    private boolean dim = true;
    private boolean ring = true;
    private boolean pointer = true;
    private float paddingDp = 6f;
    private float radiusDp = Float.NaN;
    private float maxWidthDp = 320f;
    private boolean dismissible;
    private boolean modal;
    private boolean dialog;
    // Style tokens. NaN and unset colours follow the host's theme.
    private final int[] colors = new int[5];
    private final boolean[] hasColor = new boolean[5];
    private float ringWidthDp = Float.NaN;
    private float calloutRadiusDp = Float.NaN;
    private float calloutPaddingDp = Float.NaN;
    private float arrowDp = Float.NaN;
    private float gapDp = Float.NaN;
    private int shadow = -1;

    // Views above the dim, as rectangles in this view's coordinates.
    private final List<View> exempt = new ArrayList<>();
    private float[] exemptRects = new float[0];
    private float[] exemptScratch = new float[0];
    private int exemptUsed;
    private final Path holePath = new Path();

    private View target;
    private View anchor;
    private Listener listener;
    private boolean revealed;
    private String titleText = "";
    private String messageText = "";

    // What the last update computed, and the inputs it used.
    private boolean hasHole;
    private float holeRadius;
    private boolean arrowOn;
    private boolean dirty = true;
    private float lastHx;
    private float lastHy;
    private float lastHw;
    private float lastHh;
    private boolean lastHas;
    private int lastW;
    private int lastH;
    private int lastCardW;
    private int lastCardH;
    private int insetL;
    private int insetT;
    private int insetR;
    private int insetB;

    private int route = SpotlightMath.ROUTE_PASS;
    private float downX;
    private float downY;

    private ViewTreeObserver observer;
    private final ViewTreeObserver.OnPreDrawListener preDraw = () -> {
        update();
        return true;
    };
    private final ViewTreeObserver.OnGlobalLayoutListener globalLayout = this::update;

    SpotlightView(Context context, int accent, int surface) {
        super(context);
        density = context.getResources().getDisplayMetrics().density;
        setWillNotDraw(false);
        // The dim has nothing to read out. The callout and everything under the dim stay
        // visible to TalkBack.
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);

        baseAccent = accent;
        baseSurface = surface;
        dimPaint.setStyle(Paint.Style.FILL);
        ringPaint.setStyle(Paint.Style.STROKE);
        arrowFillPaint.setStyle(Paint.Style.FILL);
        arrowLinePaint.setStyle(Paint.Style.STROKE);
        arrowLinePaint.setStrokeJoin(Paint.Join.MITER);

        card = new LinearLayout(context);
        card.setOrientation(LinearLayout.VERTICAL);
        cardBg = new GradientDrawable();
        card.setBackground(cardBg);
        // The gap between the title, the message and the children. Hidden views get none.
        GradientDrawable gapDrawable = new GradientDrawable();
        gapDrawable.setSize(1, px(CALLOUT_GAP_DP));
        card.setDividerDrawable(gapDrawable);
        card.setShowDividers(LinearLayout.SHOW_DIVIDER_MIDDLE);
        card.setElevation(px(8));
        // Empty parts of the card must not let a touch fall through to the target below.
        card.setClickable(true);
        card.setId(View.generateViewId());
        card.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View v, AccessibilityNodeInfo info) {
                super.onInitializeAccessibilityNodeInfo(v, info);
                // A non-modal dialog: named by its title, the rest of the screen stays reachable.
                info.setClassName("android.app.Dialog");
            }
        });

        title = new TextView(context);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        title.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        if (Build.VERSION.SDK_INT >= 28) {
            title.setAccessibilityHeading(true);
        }
        message = new TextView(context);
        message.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        message.setVisibility(GONE);
        // The heading: the title and, for a dialog, a close button and a rule under them.
        // It is one view of the card, so the children of the node still come after two.
        close = new TextView(context);
        close.setText(String.valueOf((char) 215));
        close.setTextSize(TypedValue.COMPLEX_UNIT_SP, 24);
        close.setGravity(Gravity.CENTER);
        close.setMinimumWidth(px(36));
        close.setMinimumHeight(px(36));
        close.setClickable(true);
        close.setOnClickListener(v -> requestDismiss());
        close.setVisibility(GONE);
        LinearLayout row = new LinearLayout(context);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.addView(title, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        row.addView(close, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        rule = new View(context);
        rule.setVisibility(GONE);
        LinearLayout.LayoutParams ruleParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, Math.max(1, px(1)));
        ruleParams.topMargin = px(6);
        header = new LinearLayout(context);
        header.setOrientation(LinearLayout.VERTICAL);
        header.addView(row, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        header.addView(rule, ruleParams);
        header.setVisibility(GONE);
        card.addView(header, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        card.addView(message, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        addView(card, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        restyle();
    }

    private int color(int which, int fallback) {
        return hasColor[which] ? colors[which] : fallback;
    }

    private static float or(float value, float fallback) {
        return Float.isNaN(value) ? fallback : value;
    }

    /** Applies the host's defaults and every token Rust sent to the paints and the callout. */
    private void restyle() {
        int surface = color(C_SURFACE, baseSurface);
        int ink = color(C_TEXT, Contrast.textOn(surface));
        int border = color(C_BORDER, withAlpha(ink, 0x40));
        dimPaint.setColor(color(C_SCRIM, SCRIM));
        ringPaint.setColor(color(C_RING, baseAccent));
        ringPaint.setStrokeWidth(px(or(ringWidthDp, RING_DP)));
        arrowFillPaint.setColor(surface);
        arrowLinePaint.setStrokeWidth(px(1));
        arrowLinePaint.setColor(border);
        cardBg.setColor(surface);
        cardBg.setCornerRadius(px(or(calloutRadiusDp, SpotlightMath.CALLOUT_RADIUS_DP)));
        cardBg.setStroke(px(1), border);
        title.setTextColor(ink);
        message.setTextColor(ink);
        close.setTextColor(ink);
        rule.setBackgroundColor(border);
        int pad = px(or(calloutPaddingDp, CALLOUT_PADDING_DP));
        card.setPadding(pad, pad, pad, pad);
        card.setElevation(shadow == 0 ? 0 : px(8));
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, dialog ? 18 : 16);
        rule.setVisibility(dialog ? VISIBLE : GONE);
        showClose();
        changed();
        requestLayout();
    }

    private void showClose() {
        close.setVisibility(dialog && dismissible && !titleText.isEmpty() ? VISIBLE : GONE);
    }

    /** Sets colour token {@code which} to a packed ARGB int. */
    void setColor(int which, int argb) {
        colors[which] = argb;
        hasColor[which] = true;
        restyle();
    }

    void clearColor(int which) {
        hasColor[which] = false;
        restyle();
    }

    /** Ring width, callout radius and padding, arrow reach and gap in dp. NaN follows the theme. */
    void setRingWidthDp(float dp) {
        ringWidthDp = dp;
        restyle();
    }

    void setCalloutRadiusDp(float dp) {
        calloutRadiusDp = dp;
        restyle();
    }

    void setCalloutPaddingDp(float dp) {
        calloutPaddingDp = dp;
        restyle();
    }

    void setArrowDp(float dp) {
        arrowDp = dp;
        changed();
    }

    void setGapDp(float dp) {
        gapDp = dp;
        changed();
    }

    /** 1 shadow, 0 flat, anything else the default (a shadow). */
    void setShadow(int value) {
        shadow = value;
        restyle();
    }

    void setModal(boolean on) {
        modal = on;
    }

    void setDialog(boolean on) {
        dialog = on;
        restyle();
    }

    /** The views that stay out of the dim. Their rectangles are read on every update. */
    void setExempt(List<View> views) {
        if (exempt.equals(views)) {
            return;
        }
        exempt.clear();
        exempt.addAll(views);
        exemptUsed = -1; // Forces the next update to redraw.
        changed();
    }

    private static int withAlpha(int color, int alpha) {
        return (color & 0x00FFFFFF) | (alpha << 24);
    }

    private int px(float dp) {
        return Math.round(dp * density);
    }

    // Content and props.

    /** Where the node's children go. The title and the message are its first two views. */
    LinearLayout content() {
        return card;
    }

    TextView titleView() {
        return title;
    }

    TextView messageView() {
        return message;
    }

    void setListener(Listener l) {
        listener = l;
    }

    void setTitle(String value) {
        titleText = value == null ? "" : value;
        title.setText(titleText);
        header.setVisibility(titleText.isEmpty() ? GONE : VISIBLE);
        close.setContentDescription("Close " + titleText);
        showClose();
        if (Build.VERSION.SDK_INT >= 28) {
            card.setAccessibilityPaneTitle(titleText.isEmpty() ? null : titleText);
        }
        changed();
    }

    void setMessage(String value) {
        messageText = value == null ? "" : value;
        message.setText(messageText);
        message.setVisibility(messageText.isEmpty() ? GONE : VISIBLE);
        changed();
    }

    void setPlacement(int value) {
        placement = value;
        changed();
    }

    void setDim(boolean on) {
        dim = on;
        changed();
    }

    void setRing(boolean on) {
        ring = on;
        changed();
    }

    void setPointer(boolean on) {
        pointer = on;
        changed();
    }

    void setPaddingDp(float dp) {
        paddingDp = dp;
        changed();
    }

    /** NaN follows the default. */
    void setRadiusDp(float dp) {
        radiusDp = dp;
        changed();
    }

    void setMaxWidthDp(float dp) {
        maxWidthDp = dp;
        changed();
        requestLayout();
    }

    void setDismissible(boolean on) {
        dismissible = on;
        showClose();
    }

    boolean isDismissible() {
        return dismissible;
    }

    /** Asks the applier to send DISMISS, if the app handles it. */
    void requestDismiss() {
        if (dismissible && listener != null) {
            listener.onDismiss();
        }
    }

    boolean isShowing() {
        return getParent() != null;
    }

    /** Points the spotlight at a view, or at nothing. */
    void setTarget(View view) {
        if (view == target) {
            return;
        }
        releaseTarget();
        target = view;
        // The target is read out first, then the callout that describes it. Android has no
        // described-by relation, so the traversal order is the closest link.
        if (view != null) {
            view.setAccessibilityTraversalBefore(card.getId());
        }
        revealed = false;
        changed();
    }

    private void releaseTarget() {
        if (target != null) {
            target.setAccessibilityTraversalBefore(View.NO_ID);
        }
    }

    View target() {
        return target;
    }

    private void changed() {
        dirty = true;
        invalidate();
    }

    // Showing.

    /** Puts the overlay on top of {@code parent}. {@code anchor} supplies the safe insets. */
    void show(ViewGroup parent, View anchorView) {
        anchor = anchorView;
        if (getParent() == parent) {
            return;
        }
        hide();
        parent.addView(this, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        if (Build.VERSION.SDK_INT < 28 && !(titleText.isEmpty() && messageText.isEmpty())) {
            // The pane title does this on API 28 and later.
            final String spoken = titleText.isEmpty() ? messageText
                    : messageText.isEmpty() ? titleText : titleText + ". " + messageText;
            card.post(() -> card.announceForAccessibility(spoken));
        }
    }

    void hide() {
        ViewGroup parent = (ViewGroup) getParent();
        if (parent != null) {
            parent.removeView(this);
        }
    }

    /** Forgets the target and leaves. For a node that is gone. */
    void release() {
        hide();
        releaseTarget();
        target = null;
        listener = null;
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        observer = getViewTreeObserver();
        if (observer.isAlive()) {
            observer.addOnPreDrawListener(preDraw);
            observer.addOnGlobalLayoutListener(globalLayout);
        }
        dirty = true;
    }

    @Override
    protected void onDetachedFromWindow() {
        if (observer != null && observer.isAlive()) {
            observer.removeOnPreDrawListener(preDraw);
            observer.removeOnGlobalLayoutListener(globalLayout);
        }
        observer = null;
        super.onDetachedFromWindow();
    }

    // Layout.

    private void readInsets() {
        View a = anchor;
        int l = a == null ? 0 : a.getPaddingLeft();
        int t = a == null ? 0 : a.getPaddingTop();
        int r = a == null ? 0 : a.getPaddingRight();
        int b = a == null ? 0 : a.getPaddingBottom();
        if (l != insetL || t != insetT || r != insetR || b != insetB) {
            insetL = l;
            insetT = t;
            insetR = r;
            insetB = b;
            dirty = true;
            requestLayout();
        }
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int w = MeasureSpec.getSize(widthSpec);
        int h = MeasureSpec.getSize(heightSpec);
        setMeasuredDimension(w, h);
        readInsets();
        int margin = px(SpotlightMath.MARGIN_DP);
        int maxW = Math.max(0, Math.min(px(maxWidthDp), w - 2 * margin - insetL - insetR));
        int maxH = Math.max(0, h - 2 * margin - insetT - insetB);
        card.measure(MeasureSpec.makeMeasureSpec(maxW, MeasureSpec.AT_MOST),
                MeasureSpec.makeMeasureSpec(maxH, MeasureSpec.AT_MOST));
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        // The card is laid out at the origin and slid into place by its translation, so a
        // moving target never costs a layout pass.
        card.layout(0, 0, card.getMeasuredWidth(), card.getMeasuredHeight());
        dirty = true;
        update();
    }

    /** Reads the target and moves the hole, the callout and the arrow if anything changed. */
    private void update() {
        int w = getWidth();
        int h = getHeight();
        if (w == 0 || h == 0 || !isAttachedToWindow()) {
            return;
        }
        readInsets();
        View t = target;
        boolean has = false;
        float hx = 0;
        float hy = 0;
        float hw = 0;
        float hh = 0;
        float pad = paddingDp * density;
        if (t != null && t.isAttachedToWindow() && t.getWidth() > 0 && t.getHeight() > 0) {
            if (!revealed) {
                // Once per target: later scrolling is the user's.
                revealed = true;
                reveal.set(0, 0, t.getWidth(), t.getHeight());
                t.requestRectangleOnScreen(reveal, true);
            }
            if (t.isShown() && t.getGlobalVisibleRect(visible) && !visible.isEmpty()) {
                getLocationInWindow(origin);
                has = true;
                hx = visible.left - origin[0] - pad;
                hy = visible.top - origin[1] - pad;
                hw = visible.width() + 2 * pad;
                hh = visible.height() + 2 * pad;
            }
        }
        int cw = card.getMeasuredWidth();
        int ch = card.getMeasuredHeight();
        if (readExempt()) {
            dirty = true;
        }
        if (!dirty && has == lastHas && hx == lastHx && hy == lastHy && hw == lastHw
                && hh == lastHh && w == lastW && h == lastH && cw == lastCardW
                && ch == lastCardH) {
            return;
        }
        dirty = false;
        lastHas = has;
        lastHx = hx;
        lastHy = hy;
        lastHw = hw;
        lastHh = hh;
        lastW = w;
        lastH = h;
        lastCardW = cw;
        lastCardH = ch;

        float gap = SpotlightMath.gap(pointer, density, arrowDp, gapDp);
        float margin = px(SpotlightMath.MARGIN_DP);
        SpotlightMath.Placement p = SpotlightMath.place(
                insetL, insetT, w - insetL - insetR, h - insetT - insetB,
                has, hx, hy, hw, hh, cw, ch, placement, gap, margin);
        card.setTranslationX(p.x);
        card.setTranslationY(p.y);

        hasHole = has;
        float radius = 0;
        if (has) {
            hole.set(hx, hy, hx + hw, hy + hh);
            float own = Float.isNaN(radiusDp) ? Float.NaN : radiusDp * density;
            radius = SpotlightMath.holeRadius(own, pad, hw, hh, density);
        }
        holeRadius = radius;
        dimPath.reset();
        dimPath.setFillType(Path.FillType.EVEN_ODD);
        dimPath.addRect(0, 0, w, h, Path.Direction.CW);
        if (has) {
            dimPath.addRoundRect(hole, radius, radius, Path.Direction.CW);
        }
        // Exempt views are holes too. A difference, not more even-odd rectangles: one that
        // overlaps the hole would dim the overlap again.
        for (int i = 0; i + 3 < exemptUsed; i += 4) {
            holePath.reset();
            holePath.addRect(exemptRects[i], exemptRects[i + 1], exemptRects[i + 2],
                    exemptRects[i + 3], Path.Direction.CW);
            dimPath.op(holePath, Path.Op.DIFFERENCE);
        }

        arrowOn = pointer && has && p.side != SpotlightMath.CENTERED;
        arrowFill.reset();
        arrowLine.reset();
        if (arrowOn) {
            float reach = or(arrowDp, SpotlightMath.ARROW_REACH_DP) * density;
            float inset = px(or(calloutRadiusDp, SpotlightMath.CALLOUT_RADIUS_DP)) + reach + px(2);
            float[] c = SpotlightMath.arrowAt(p.x, p.y, cw, ch, hx + hw * 0.5f, hy + hh * 0.5f,
                    p.side, inset);
            buildArrow(c[0], c[1], p.side, reach);
        }
        invalidate();
    }

    /**
     * Reads the visible rectangle of every exempt view into {@code exemptRects}, in this view's
     * coordinates. Returns whether they differ from the last read.
     */
    private boolean readExempt() {
        int n = exempt.size();
        if (n == 0) {
            boolean was = exemptUsed != 0;
            exemptUsed = 0;
            return was;
        }
        if (exemptScratch.length < 4 * n) {
            exemptScratch = new float[4 * n];
        }
        getLocationInWindow(origin);
        int used = 0;
        for (int i = 0; i < n; i++) {
            View v = exempt.get(i);
            if (v.isAttachedToWindow() && v.isShown() && v.getGlobalVisibleRect(visible)
                    && !visible.isEmpty()) {
                exemptScratch[used++] = visible.left - origin[0];
                exemptScratch[used++] = visible.top - origin[1];
                exemptScratch[used++] = visible.right - origin[0];
                exemptScratch[used++] = visible.bottom - origin[1];
            }
        }
        boolean same = used == exemptUsed && SpotlightMath.sameRects(exemptRects, exemptScratch, used);
        if (!same) {
            float[] swap = exemptRects;
            exemptRects = exemptScratch;
            exemptScratch = swap.length >= 4 * n ? swap : new float[4 * n];
            exemptUsed = used;
        }
        return !same;
    }

    /** A triangle on the callout edge at (cx, cy), pointing toward the target. */
    private void buildArrow(float cx, float cy, int side, float reach) {
        // The unit vector from the callout toward the target.
        float ox = 0;
        float oy = 0;
        switch (side) {
            case SpotlightMath.BELOW: // The callout is below the target, so the arrow points up.
                oy = -1;
                break;
            case SpotlightMath.ABOVE:
                oy = 1;
                break;
            case SpotlightMath.END:
                ox = -1;
                break;
            default:
                ox = 1;
                break;
        }
        float px = -oy;
        float py = ox;
        float tipX = cx + ox * reach;
        float tipY = cy + oy * reach;
        float b1x = cx + px * reach;
        float b1y = cy + py * reach;
        float b2x = cx - px * reach;
        float b2y = cy - py * reach;
        // The fill reaches a little into the card, to cover the card's border under the arrow.
        float back = px(1) + 1f;
        arrowFill.moveTo(b1x - ox * back, b1y - oy * back);
        arrowFill.lineTo(b1x, b1y);
        arrowFill.lineTo(tipX, tipY);
        arrowFill.lineTo(b2x, b2y);
        arrowFill.lineTo(b2x - ox * back, b2y - oy * back);
        arrowFill.close();
        arrowLine.moveTo(b1x, b1y);
        arrowLine.lineTo(tipX, tipY);
        arrowLine.lineTo(b2x, b2y);
    }

    // Drawing.

    @Override
    protected void onDraw(Canvas canvas) {
        if (dim) {
            canvas.drawPath(dimPath, dimPaint);
        }
        if (hasHole && ring) {
            canvas.drawRoundRect(hole, holeRadius, holeRadius, ringPaint);
        }
    }

    @Override
    protected void dispatchDraw(Canvas canvas) {
        super.dispatchDraw(canvas);
        if (arrowOn) {
            // After the card, so the arrow covers the card's border where it meets it.
            canvas.drawPath(arrowFill, arrowFillPaint);
            canvas.drawPath(arrowLine, arrowLinePaint);
        }
    }

    // Touch.

    @Override
    public boolean dispatchTouchEvent(MotionEvent ev) {
        if (ev.getActionMasked() == MotionEvent.ACTION_DOWN) {
            float x = ev.getX();
            float y = ev.getY();
            float cx = card.getTranslationX();
            float cy = card.getTranslationY();
            boolean onCard = x >= cx && x < cx + card.getWidth()
                    && y >= cy && y < cy + card.getHeight();
            boolean inHole = hasHole && hole.contains(x, y);
            boolean inExempt = SpotlightMath.inAny(exemptRects, Math.max(exemptUsed, 0), x, y);
            route = SpotlightMath.route(onCard, inHole, dim, modal, inExempt);
            downX = x;
            downY = y;
        }
        switch (route) {
            case SpotlightMath.ROUTE_CALLOUT:
                return super.dispatchTouchEvent(ev);
            case SpotlightMath.ROUTE_PASS:
                // Not handled here. The view below, the target in the hole, gets the touch.
                return false;
            default:
                if (ev.getActionMasked() == MotionEvent.ACTION_UP && dismissible
                        && listener != null) {
                    float slop = ViewConfiguration.get(getContext()).getScaledTouchSlop();
                    if (Math.abs(ev.getX() - downX) <= slop && Math.abs(ev.getY() - downY) <= slop) {
                        listener.onDismiss();
                    }
                }
                return true;
        }
    }
}
