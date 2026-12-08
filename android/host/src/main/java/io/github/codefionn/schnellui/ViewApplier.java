package io.github.codefionn.schnellui;

import android.app.Dialog;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.res.ColorStateList;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.graphics.Typeface;
import android.net.Uri;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.LayerDrawable;
import android.graphics.drawable.StateListDrawable;
import android.animation.StateListAnimator;
import android.os.Build;
import android.text.Editable;
import android.text.InputType;
import android.text.Layout;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.util.Log;
import android.util.TypedValue;
import android.content.res.TypedArray;
import android.view.Gravity;
import android.view.ContextThemeWrapper;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.ViewGroup;
import android.view.ViewParent;
import android.view.Window;
import android.view.accessibility.AccessibilityNodeInfo;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.CompoundButton;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.RadioButton;
import android.widget.ScrollView;
import android.widget.SeekBar;
import android.widget.Space;
import android.widget.Spinner;
import android.widget.Switch;
import android.widget.TableLayout;
import android.widget.TableRow;
import android.widget.TextView;

import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;

/**
 * Applies decoded ops to platform views. Keeps the id to view map and one {@link Node} per
 * view. Android does the layout, so the applier only translates props into view calls and
 * layout params. Must run on the main thread.
 */
public final class ViewApplier {
    private static final String TAG = "SchnellUI";

    /** Per-view state. Layout props are kept here because they depend on the parent. */
    private static final class Node {
        final int id;
        final int kind;
        final View view;
        /** Where children go. Null for leaf kinds. The inner layout for Scroll. */
        final ViewGroup content;
        /** The context the view was built with. Theme lookups for this node use it. */
        final Context ctx;

        /** The VISIBLE prop. For a Dialog the placeholder stays GONE, so this drives the window. */
        boolean visible = true;

        /** Size query. queryOn says whether it is set. showTarget is 0 for the parent, else
         * an ancestor id, kept as the raw u32 bits so every id stays valid. */
        boolean queryOn;
        int showTarget;
        float showMinW = Float.NaN;
        float showMaxW = Float.NaN;
        float showMinH = Float.NaN;
        float showMaxH = Float.NaN;
        /** Whether the size query currently matches. Combined with visible. */
        boolean queryOk = true;
        boolean queryPosted;
        /** The view that carries the layout listener, and the node id it belongs to. */
        View queryView;
        int queryViewId;
        View.OnLayoutChangeListener queryListener;

        float width = Float.NaN;
        float height = Float.NaN;
        float minW = Float.NaN;
        float minH = Float.NaN;
        float maxW = Float.NaN;
        float maxH = Float.NaN;
        float grow = 0;
        float basis = Float.NaN;
        boolean fill;
        final float[] pad = {Float.NaN, Float.NaN, Float.NaN, Float.NaN};
        final int[] defPad = new int[4];
        final int defMinW;
        final int defMinH;
        float defTextPx;

        int justify;
        int align;
        float gap;

        int textWrap;
        boolean ellipsis;
        int role = -1;

        float value;
        float min;
        float max = 100;
        float step;

        boolean ghost;
        Drawable solidBg;
        ColorStateList solidText;
        StateListAnimator solidAnim;

        /** Views at the start of content that the host owns. Rust indices skip them. */
        int hostViews;
        /** The TextView a ListItem owns as its first view. */
        TextView hostText;
        /** The window of a Dialog node. */
        Dialog dialog;
        /** The overlay of a Spotlight node, and the id of the node it points at. */
        SpotlightView spot;
        int spotTarget;
        String src;
        String href;
        String[] items = new String[0];
        boolean adapterSet;
        int selIndex = -1;
        /** The index the host last applied or the user last picked on a Dropdown. */
        int lastIndex = -1;
        boolean selected;
        Drawable baseBg;
        ColorStateList baseText;
        Typeface baseFace;

        Node(int id, int kind, View view, ViewGroup content, Context ctx) {
            this.ctx = ctx;
            this.id = id;
            this.kind = kind;
            this.view = view;
            this.content = content;
            defPad[0] = view.getPaddingLeft();
            defPad[1] = view.getPaddingTop();
            defPad[2] = view.getPaddingRight();
            defPad[3] = view.getPaddingBottom();
            defMinW = view.getMinimumWidth();
            this.defMinH = view.getMinimumHeight();
            if (view instanceof TextView) {
                this.defTextPx = ((TextView) view).getTextSize();
            }
        }
    }

    private final Context context;
    private final ViewGroup host;
    private final EventGate gate;
    private final float density;
    private final Map<Integer, Node> nodes = new HashMap<>();
    private final IdTree tree = new IdTree();
    private int rootId;
    private Button ghostTemplate;
    /** Live Dialog and Spotlight nodes. Zero lets refreshDialogs return at once. */
    private int overlayCount;
    /** Live Spotlight nodes, so REMOVE finds the ones that point at a removed node. */
    private final Set<Node> spotNodes = new HashSet<>();
    /** Nodes marked above the spotlights: cut out of every dim. */
    private final Set<Node> exemptNodes = new HashSet<>();
    private BackListener backListener;
    private boolean backWanted;
    /** Nodes with a size query, so reset and REMOVE find their listeners. */
    private final Set<Node> queryNodes = new HashSet<>();
    /** Contexts of CREATE_THEMED by theme code, built on first use. */
    private final Context[] themed = new Context[3];

    public ViewApplier(Context context, ViewGroup host, EventGate gate) {
        this.context = context;
        this.host = host;
        this.gate = gate;
        this.density = context.getResources().getDisplayMetrics().density;
    }

    /** Told when a spotlight that handles DISMISS appears or the last one goes. */
    public interface BackListener {
        void onBackInterest(boolean wanted);
    }

    public void setBackListener(BackListener listener) {
        backListener = listener;
    }

    /**
     * Sends DISMISS for the topmost spotlight that handles it, as back and Escape do.
     *
     * @return whether one took the key
     */
    public boolean dismissTopSpotlight() {
        ViewGroup parent = overlayParent();
        for (int i = parent.getChildCount() - 1; i >= 0; i--) {
            View v = parent.getChildAt(i);
            if (v instanceof SpotlightView && ((SpotlightView) v).isDismissible()) {
                ((SpotlightView) v).requestDismiss();
                return true;
            }
        }
        return false;
    }

    /** Drops every view and id. Call before applying a fresh full render. */
    public void reset() {
        for (Node n : nodes.values()) {
            dismissDialog(n);
            if (n.spot != null) {
                n.spot.release();
            }
        }
        spotNodes.clear();
        updateBack();
        for (Node n : new HashSet<>(queryNodes)) {
            unbindQuery(n);
        }
        queryNodes.clear();
        overlayCount = 0;
        host.removeAllViews();
        nodes.clear();
        tree.clear();
        rootId = 0;
    }

    /** Number of live nodes, for tests and diagnostics. */
    public int nodeCount() {
        return nodes.size();
    }

    /** Applies a buffer. A null buffer means nothing changed. */
    public void apply(byte[] buf) {
        if (buf == null) {
            return;
        }
        gate.begin();
        try {
            OpReader.read(buf, new Ops());
        } catch (DecodeException e) {
            Log.e(TAG, "bad op buffer: " + e.getMessage());
        } finally {
            gate.end();
        }
        resolveSpotTargets();
        refreshExempt();
    }

    // Ops.

    private final class Ops implements OpReader.Handler {
        @Override
        public void create(int id, int kind) {
            createNode(id, kind, context);
        }

        @Override
        public void createThemed(int id, int kind, int theme) {
            createNode(id, kind, themeContext(theme));
        }

        @Override
        public void setStr(int id, int prop, String value) {
            Node n = node(id);
            if (n != null) {
                setString(n, prop, value);
            }
        }

        @Override
        public void setF32(int id, int prop, float value) {
            Node n = node(id);
            if (n != null) {
                setNumber(n, prop, value);
            }
        }

        @Override
        public void setI32(int id, int prop, int value) {
            Node n = node(id);
            if (n != null && prop == Codes.PROP_SPOT_TARGET) {
                // A node id, like SHOW_TARGET.
                setSpotTarget(n, value);
            } else if (n != null && prop == Codes.PROP_SHOW_TARGET) {
                // A node id. The float path would round ids above 2^24.
                n.queryOn = true;
                n.showTarget = value;
                queryNodes.add(n);
                scheduleQuery(n);
            } else if (n != null && spotColorIndex(prop) >= 0) {
                // Packed ARGB: a float would round it.
                setSpotColor(n, prop, value);
            } else if (n != null) {
                setNumber(n, prop, value);
            }
        }

        @Override
        public void clear(int id, int prop) {
            Node n = node(id);
            if (n != null) {
                clearProp(n, prop);
            }
        }

        @Override
        public void insert(int parent, int child, int index) {
            insertNode(parent, child, index);
        }

        @Override
        public void remove(int id) {
            removeNode(id);
        }

        @Override
        public void setRoot(int id) {
            setRootNode(id);
        }
    }

    private Node node(int id) {
        Node n = nodes.get(id);
        if (n == null) {
            Log.w(TAG, "op names unknown id " + id);
        }
        return n;
    }

    /** The context for a theme code of CREATE_THEMED. An unknown code uses the default. */
    private Context themeContext(int theme) {
        int res;
        if (theme == Codes.THEME_LIGHT) {
            res = android.R.style.Theme_DeviceDefault_Light;
        } else if (theme == Codes.THEME_DARK) {
            res = android.R.style.Theme_DeviceDefault;
        } else {
            Log.w(TAG, "unknown theme " + theme + ", using the activity theme");
            return context;
        }
        if (themed[theme] == null) {
            themed[theme] = new ContextThemeWrapper(context, res);
        }
        return themed[theme];
    }

    private void createNode(int id, int kind, Context cx) {
        if (id == 0 || nodes.containsKey(id)) {
            Log.w(TAG, "CREATE with bad or reused id " + id);
            return;
        }
        View view;
        ViewGroup content = null;
        int hostViews = 0;
        TextView hostText = null;
        Dialog dialog = null;
        SpotlightView spot = null;
        switch (kind) {
            case Codes.KIND_ROW: {
                FlexLinearLayout l = new FlexLinearLayout(cx, LinearLayout.HORIZONTAL);
                view = l;
                content = l;
                break;
            }
            case Codes.KIND_COLUMN: {
                FlexLinearLayout l = new FlexLinearLayout(cx, LinearLayout.VERTICAL);
                view = l;
                content = l;
                break;
            }
            case Codes.KIND_STACK: {
                FrameLayout f = new FrameLayout(cx);
                view = f;
                content = f;
                break;
            }
            case Codes.KIND_SCROLL: {
                ScrollView s = new ScrollView(cx);
                s.setFillViewport(true);
                s.setVerticalScrollBarEnabled(false);
                FlexLinearLayout inner = new FlexLinearLayout(cx, LinearLayout.VERTICAL);
                s.addView(inner, new FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.WRAP_CONTENT));
                view = s;
                content = inner;
                break;
            }
            case Codes.KIND_TEXT: {
                view = new TextView(cx);
                break;
            }
            case Codes.KIND_BUTTON:
                view = new Button(cx);
                break;
            case Codes.KIND_CHECKBOX:
                view = new CheckBox(cx);
                break;
            case Codes.KIND_SLIDER:
                view = new SeekBar(cx);
                break;
            case Codes.KIND_TEXT_INPUT: {
                EditText e = new EditText(cx);
                e.setInputType(InputType.TYPE_CLASS_TEXT);
                // No full-screen editor in landscape: it would cover the whole app.
                e.setImeOptions(android.view.inputmethod.EditorInfo.IME_ACTION_DONE
                        | android.view.inputmethod.EditorInfo.IME_FLAG_NO_EXTRACT_UI);
                view = e;
                break;
            }
            case Codes.KIND_SPACER:
                view = new Space(cx);
                break;
            case Codes.KIND_SWITCH:
                view = new Switch(cx);
                break;
            case Codes.KIND_RADIO:
                view = new RadioButton(cx);
                break;
            case Codes.KIND_DROPDOWN:
                view = new Spinner(cx, Spinner.MODE_DROPDOWN);
                break;
            case Codes.KIND_PROGRESS: {
                ProgressBar p = new ProgressBar(cx, null,
                        android.R.attr.progressBarStyleHorizontal);
                p.setIndeterminate(false);
                view = p;
                break;
            }
            case Codes.KIND_LOADING: {
                ProgressBar p = new ProgressBar(cx);
                p.setIndeterminate(true);
                view = p;
                break;
            }
            case Codes.KIND_TEXT_AREA: {
                EditText e = new EditText(cx);
                e.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE);
                e.setImeOptions(android.view.inputmethod.EditorInfo.IME_FLAG_NO_EXTRACT_UI);
                e.setSingleLine(false);
                e.setMinLines(3);
                e.setGravity(Gravity.TOP | Gravity.START);
                view = e;
                break;
            }
            case Codes.KIND_IMAGE: {
                ImageView iv = new ImageView(cx);
                iv.setAdjustViewBounds(true);
                iv.setScaleType(ImageView.ScaleType.FIT_CENTER);
                view = iv;
                break;
            }
            case Codes.KIND_DIVIDER: {
                View v = new View(cx);
                v.setBackground(themeDrawable(cx, android.R.attr.listDivider));
                view = v;
                break;
            }
            case Codes.KIND_BADGE: {
                TextView t = new TextView(cx);
                int accent = themeColor(cx, android.R.attr.colorAccent, 0xFF2196F3);
                GradientDrawable pill = new GradientDrawable();
                pill.setColor(accent);
                pill.setCornerRadius(px(100));
                t.setBackground(pill);
                t.setTextColor(Contrast.textOn(accent));
                t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
                t.setSingleLine(true);
                t.setPadding(px(8), px(2), px(8), px(2));
                view = t;
                break;
            }
            case Codes.KIND_LINK: {
                TextView t = new TextView(cx);
                ColorStateList link = themeColors(cx, android.R.attr.textColorLink);
                t.setTextColor(link != null ? link
                        : ColorStateList.valueOf(themeColor(cx, android.R.attr.colorAccent, 0xFF2196F3)));
                t.setPaintFlags(t.getPaintFlags() | android.graphics.Paint.UNDERLINE_TEXT_FLAG);
                t.setClickable(true);
                view = t;
                break;
            }
            case Codes.KIND_DIALOG: {
                view = new View(cx);
                // GONE so the placeholder takes no gap or spread slot in its parent.
                view.setVisibility(View.GONE);
                HostDialog d = new HostDialog(cx, id);
                ScrollView sv = new ScrollView(cx);
                FlexLinearLayout inner = new FlexLinearLayout(cx, LinearLayout.VERTICAL);
                inner.setPadding(px(24), px(24), px(24), px(24));
                // The window has no title strip. The host draws the title as the first view,
                // and it stays GONE while TEXT is empty.
                TextView title = new TextView(cx);
                title.setTextAppearance(android.R.style.TextAppearance_DeviceDefault_DialogWindowTitle);
                title.setPadding(0, 0, 0, px(16));
                title.setVisibility(View.GONE);
                inner.addView(title, new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.WRAP_CONTENT));
                hostText = title;
                hostViews = 1;
                sv.addView(inner, new FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.WRAP_CONTENT));
                d.setContentView(sv);
                dialog = d;
                content = inner;
                break;
            }
            case Codes.KIND_SPOTLIGHT: {
                // A placeholder like a Dialog's. The overlay goes on top of the activity's
                // content while the node is shown, and the children live in its callout.
                view = new View(cx);
                view.setVisibility(View.GONE);
                spot = new SpotlightView(cx,
                        themeColor(cx, android.R.attr.colorAccent, 0xFF2196F3),
                        themeColor(cx, android.R.attr.colorBackground, Color.WHITE));
                content = spot.content();
                hostText = spot.titleView();
                hostViews = 2; // The title and the message.
                break;
            }
            case Codes.KIND_TAB_BAR: {
                HorizontalScrollView hs = new HorizontalScrollView(cx);
                hs.setHorizontalScrollBarEnabled(false);
                LinearLayout inner = new LinearLayout(cx);
                inner.setOrientation(LinearLayout.HORIZONTAL);
                hs.addView(inner, new FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.WRAP_CONTENT,
                        ViewGroup.LayoutParams.WRAP_CONTENT));
                view = hs;
                content = inner;
                break;
            }
            case Codes.KIND_TAB:
                view = new Button(cx, null, android.R.attr.borderlessButtonStyle);
                break;
            case Codes.KIND_TABLE: {
                TableLayout t = new TableLayout(cx);
                view = t;
                content = t;
                break;
            }
            case Codes.KIND_TABLE_ROW: {
                TableRow r = new TableRow(cx);
                r.setGravity(Gravity.CENTER_VERTICAL);
                r.setMinimumHeight(px(48));
                view = r;
                content = r;
                break;
            }
            case Codes.KIND_THEME_PROVIDER: {
                FlexLinearLayout l = new FlexLinearLayout(cx, LinearLayout.VERTICAL);
                l.setPadding(px(10), px(10), px(10), px(10));
                GradientDrawable bg = new GradientDrawable();
                bg.setColor(themeColor(cx, android.R.attr.colorBackground, Color.WHITE));
                bg.setCornerRadius(px(8));
                l.setBackground(bg);
                view = l;
                content = l;
                break;
            }
            case Codes.KIND_LIST_ITEM: {
                LinearLayout l = new LinearLayout(cx);
                l.setOrientation(LinearLayout.HORIZONTAL);
                l.setGravity(Gravity.CENTER_VERTICAL);
                l.setMinimumHeight(px(48));
                l.setPadding(px(16), 0, px(16), 0);
                TextView t = new TextView(cx);
                t.setVisibility(View.GONE);
                l.addView(t, new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.WRAP_CONTENT,
                        ViewGroup.LayoutParams.WRAP_CONTENT));
                hostText = t;
                hostViews = 1;
                view = l;
                content = l;
                break;
            }
            default:
                Log.w(TAG, "unknown view kind " + kind + " for id " + id + ", skipped");
                return;
        }
        Node n = new Node(id, kind, view, content, cx);
        n.hostViews = hostViews;
        n.hostText = hostText;
        n.dialog = dialog;
        n.spot = spot;
        if (dialog != null) {
            overlayCount++;
        }
        if (spot != null) {
            overlayCount++;
            spotNodes.add(n);
            spot.setListener(() -> emit(id, Codes.EVENT_DISMISS, 0, 0f, null));
        }
        if (kind == Codes.KIND_LIST_ITEM || kind == Codes.KIND_TAB_BAR
                || kind == Codes.KIND_TABLE_ROW) {
            n.align = 1; // Children center on the cross axis.
        }
        nodes.put(id, n);
        tree.create(id);
        initKind(n);
    }

    /** Sets the doc defaults that differ from the platform defaults, and the listeners. */
    private void initKind(final Node n) {
        final int id = n.id;
        switch (n.kind) {
            case Codes.KIND_TEXT:
                applyTextFlags(n);
                break;
            case Codes.KIND_BUTTON: {
                Button b = (Button) n.view;
                n.solidBg = b.getBackground();
                n.solidText = b.getTextColors();
                n.solidAnim = b.getStateListAnimator();
                b.setOnClickListener(v -> emit(id, Codes.EVENT_CLICK, 0, 0f, null));
                break;
            }
            case Codes.KIND_CHECKBOX:
                ((CheckBox) n.view).setOnCheckedChangeListener(
                        (b, checked) ->
                                emit(id, Codes.EVENT_TOGGLE, checked ? 1 : 0, 0f, null));
                break;
            case Codes.KIND_SLIDER: {
                SeekBar s = (SeekBar) n.view;
                syncSlider(n);
                s.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
                    @Override
                    public void onProgressChanged(SeekBar bar, int progress, boolean fromUser) {
                        if (fromUser) {
                            // Rust records the reported value, so keep ours in step.
                            float v = SliderMath.valueFor(progress, n.min, n.max, n.step);
                            n.value = v;
                            emit(id, Codes.EVENT_CHANGE, 0, v, null);
                        }
                    }

                    @Override
                    public void onStartTrackingTouch(SeekBar bar) {}

                    @Override
                    public void onStopTrackingTouch(SeekBar bar) {}
                });
                break;
            }
            case Codes.KIND_PROGRESS:
                syncSlider(n);
                break;
            case Codes.KIND_SWITCH:
                ((Switch) n.view).setOnCheckedChangeListener(
                        (b, checked) ->
                                emit(id, Codes.EVENT_TOGGLE, checked ? 1 : 0, 0f, null));
                break;
            case Codes.KIND_RADIO:
                // A click on a checked RadioButton still arrives here, so it is not a
                // checked-change listener.
                n.view.setOnClickListener(v -> emit(id, Codes.EVENT_CLICK, 0, 0f, null));
                break;
            case Codes.KIND_DROPDOWN:
                ((Spinner) n.view).setOnItemSelectedListener(
                        new AdapterView.OnItemSelectedListener() {
                            @Override
                            public void onItemSelected(AdapterView<?> parent, View v, int pos,
                                    long rowId) {
                                // The Spinner reports host changes from its next layout pass.
                                if (!Items.isUserPick(pos, n.lastIndex)) {
                                    return;
                                }
                                n.lastIndex = pos;
                                n.selIndex = pos;
                                emit(id, Codes.EVENT_SELECT, pos, 0f, null);
                            }

                            @Override
                            public void onNothingSelected(AdapterView<?> parent) {}
                        });
                break;
            case Codes.KIND_LINK:
                n.view.setOnClickListener(v -> {
                    emit(id, Codes.EVENT_CLICK, 0, 0f, null);
                    openHref(n.href);
                });
                break;
            case Codes.KIND_TAB: {
                Button b = (Button) n.view;
                n.baseBg = b.getBackground();
                n.baseText = b.getTextColors();
                n.baseFace = b.getTypeface();
                b.setOnClickListener(v -> emit(id, Codes.EVENT_CLICK, 0, 0f, null));
                break;
            }
            case Codes.KIND_LIST_ITEM:
            case Codes.KIND_TABLE_ROW:
                n.view.setClickable(true);
                n.view.setOnClickListener(v -> emit(id, Codes.EVENT_CLICK, 0, 0f, null));
                applyListBackground(n);
                break;
            case Codes.KIND_TEXT_INPUT:
            case Codes.KIND_TEXT_AREA:
                ((EditText) n.view).addTextChangedListener(new TextWatcher() {
                    @Override
                    public void beforeTextChanged(CharSequence s, int a, int b, int c) {}

                    @Override
                    public void onTextChanged(CharSequence s, int a, int b, int c) {}

                    @Override
                    public void afterTextChanged(Editable e) {
                        emit(id, Codes.EVENT_INPUT, 0, 0f, e.toString());
                    }
                });
                break;
            default:
                break;
        }
    }

    /** Sends an event unless ops are being applied, then applies the diff that returns. */
    private void emit(int id, int event, int i, float f, String s) {
        byte[] diff = gate.fire(id, event, i, f, s);
        if (diff != null) {
            apply(diff);
        }
    }

    private void insertNode(int parent, int child, int index) {
        Node p = node(parent);
        Node c = node(child);
        if (p == null || c == null) {
            return;
        }
        if (p.content == null) {
            Log.w(TAG, "INSERT into a leaf view, id " + parent);
            return;
        }
        for (int a = parent; a != 0; a = tree.parentOf(a)) {
            if (a == child) {
                Log.w(TAG, "INSERT would make " + child + " its own ancestor");
                return;
            }
        }
        ViewGroup old = (ViewGroup) c.view.getParent();
        if (old != null) {
            old.removeView(c.view);
        }
        if (rootId == child) {
            rootId = 0;
        }
        int at = tree.insert(parent, child, index);
        at = Math.min(at + p.hostViews, p.content.getChildCount());
        applyLayout(c);
        p.content.addView(c.view, at);
        if (p.content instanceof FlexLinearLayout) {
            // Gap dividers and spread depend on the child list. Nothing else to do.
            p.content.requestLayout();
        }
        refreshDialogs(child);
        if (c.queryOn) {
            scheduleQuery(c); // SHOW_TARGET 0 follows the node to its new parent.
        }
    }

    private void removeNode(int id) {
        Node n = node(id);
        if (n == null) {
            return;
        }
        ViewGroup old = (ViewGroup) n.view.getParent();
        if (old != null) {
            old.removeView(n.view);
        }
        if (rootId == id) {
            rootId = 0;
        }
        java.util.List<Integer> goneIds = tree.remove(id);
        Set<Integer> goneSet = new HashSet<>(goneIds);
        for (int gone : goneIds) {
            Node g = nodes.remove(gone);
            exemptNodes.remove(g);
            if (g != null) {
                if (g.dialog != null) {
                    overlayCount--;
                }
                dismissDialog(g);
                if (g.spot != null) {
                    overlayCount--;
                    spotNodes.remove(g);
                    g.spot.release();
                }
            }
        }
        if (!spotNodes.isEmpty()) {
            for (Node s : spotNodes) {
                if (goneSet.contains(s.spotTarget)) {
                    s.spotTarget = 0;
                    s.spot.setTarget(null); // Rust points it elsewhere, or clears it, next.
                }
            }
        }
        updateBack();
        if (!queryNodes.isEmpty()) {
            // A query ends with its node, and with its target.
            for (Node q : new HashSet<>(queryNodes)) {
                if (goneSet.contains(q.id) || (q.queryView != null && goneSet.contains(q.queryViewId))) {
                    unbindQuery(q);
                    queryNodes.remove(q);
                }
            }
        }
    }

    private void setRootNode(int id) {
        Node n = node(id);
        if (n == null) {
            return;
        }
        ViewGroup old = (ViewGroup) n.view.getParent();
        if (old != null) {
            old.removeView(n.view);
        }
        tree.detach(id);
        host.removeAllViews();
        int oldRoot = rootId;
        rootId = id;
        applyLayout(n);
        host.addView(n.view);
        if (oldRoot != 0 && oldRoot != id) {
            refreshDialogs(oldRoot); // No longer under the root, so its dialogs close.
        }
        refreshDialogs(id);
    }

    // Dialogs.

    /** Shows the dialogs in the subtree that are under the root and dismisses the others. */
    private void refreshDialogs(int id) {
        if (overlayCount == 0) {
            return;
        }
        Node n = nodes.get(id);
        if (n == null) {
            return;
        }
        if (n.dialog != null) {
            if (tree.isUnder(id, rootId) && n.visible && n.queryOk) {
                showDialog(n);
            } else {
                dismissDialog(n);
            }
        }
        if (n.spot != null) {
            if (tree.isUnder(id, rootId) && n.visible && n.queryOk) {
                n.spot.show(overlayParent(), host);
            } else {
                n.spot.hide();
            }
            updateBack();
        }
        for (int child : tree.childrenOf(id)) {
            refreshDialogs(child);
        }
    }

    /** Where spotlights go: the activity's content frame, above the container. */
    private ViewGroup overlayParent() {
        ViewParent p = host.getParent();
        return p instanceof ViewGroup ? (ViewGroup) p : host;
    }

    /** Tells the listener when the first dismissible spotlight shows or the last one goes. */
    private void updateBack() {
        boolean want = false;
        for (Node s : spotNodes) {
            if (s.spot.isShowing() && s.spot.isDismissible()) {
                want = true;
                break;
            }
        }
        if (want != backWanted) {
            backWanted = want;
            if (backListener != null) {
                backListener.onBackInterest(want);
            }
        }
    }

    /**
     * Points spotlights at their target views once the buffer is applied. Rust sends the
     * target after every node, but a host must not rely on the order of the ops, so a target
     * that did not exist yet is found here.
     */
    private void resolveSpotTargets() {
        for (Node s : spotNodes) {
            if (s.spotTarget != 0 && s.spot.target() == null) {
                setSpotTarget(s, s.spotTarget);
            }
        }
    }

    private void setSpotTarget(Node n, int id) {
        if (n.spot == null) {
            skipProp(n, Codes.PROP_SPOT_TARGET);
            return;
        }
        n.spotTarget = id;
        Node t = id == 0 ? null : nodes.get(id);
        n.spot.setTarget(t == null ? null : queryTargetView(t));
    }

    private void showDialog(Node n) {
        if (n.dialog == null || n.dialog.isShowing()) {
            return;
        }
        try {
            n.dialog.show();
        } catch (RuntimeException e) {
            Log.w(TAG, "cannot show dialog " + n.id + ": " + e);
        }
    }

    /** Closes the window without any event. Only the app closes a dialog. */
    private void dismissDialog(Node n) {
        if (n.dialog == null || !n.dialog.isShowing()) {
            return;
        }
        try {
            n.dialog.dismiss();
        } catch (RuntimeException e) {
            Log.w(TAG, "cannot dismiss dialog " + n.id + ": " + e);
        }
    }

    /** A window that sends DISMISS on back and on an outside tap, and never closes itself. */
    private final class HostDialog extends Dialog {
        private final int id;

        HostDialog(Context context, int id) {
            super(context);
            this.id = id;
            requestWindowFeature(Window.FEATURE_NO_TITLE);
            setCancelable(false);
        }

        @Override
        public void onBackPressed() {
            emit(id, Codes.EVENT_DISMISS, 0, 0f, null);
        }

        @Override
        public boolean onTouchEvent(MotionEvent ev) {
            int action = ev.getAction();
            boolean outside = action == MotionEvent.ACTION_OUTSIDE;
            if (action == MotionEvent.ACTION_DOWN && getWindow() != null) {
                View decor = getWindow().getDecorView();
                int slop = ViewConfiguration.get(getContext()).getScaledWindowTouchSlop();
                int x = (int) ev.getX();
                int y = (int) ev.getY();
                outside = x < -slop || y < -slop
                        || x > decor.getWidth() + slop || y > decor.getHeight() + slop;
            }
            if (outside) {
                emit(id, Codes.EVENT_DISMISS, 0, 0f, null);
                return true;
            }
            return super.onTouchEvent(ev);
        }
    }

    // Props.

    private void setString(Node n, int prop, String value) {
        switch (prop) {
            case Codes.PROP_TEXT:
                setText(n, value);
                break;
            case Codes.PROP_A11Y_LABEL:
                setLabel(n, value);
                break;
            case Codes.PROP_ITEMS:
                setItems(n, value);
                break;
            case Codes.PROP_SRC:
                setSrc(n, value);
                break;
            case Codes.PROP_SPOT_MESSAGE:
                if (n.spot != null) {
                    n.spot.setMessage(value);
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_HREF:
                if (n.kind == Codes.KIND_LINK) {
                    n.href = value;
                } else {
                    skipProp(n, Codes.PROP_HREF);
                }
                break;
            default:
                Log.w(TAG, "unknown string prop " + prop + ", skipped");
        }
    }

    private void setText(Node n, String value) {
        if (n.kind == Codes.KIND_SPOTLIGHT) {
            n.spot.setTitle(value);
            return;
        }
        if (n.kind == Codes.KIND_DIALOG) {
            // The window title serves accessibility. The visible title is the host view.
            n.dialog.setTitle(value.isEmpty() ? null : value);
            n.hostText.setText(value);
            n.hostText.setVisibility(value.isEmpty() ? View.GONE : View.VISIBLE);
            return;
        }
        TextView t = n.kind == Codes.KIND_LIST_ITEM ? n.hostText
                : n.view instanceof TextView ? (TextView) n.view : null;
        if (t == null) {
            skipProp(n, Codes.PROP_TEXT);
            return;
        }
        if (value.contentEquals(t.getText())) {
            return;
        }
        t.setText(value);
        if (t instanceof EditText) {
            ((EditText) t).setSelection(t.length());
        }
        if (n.kind == Codes.KIND_LIST_ITEM) {
            t.setVisibility(value.isEmpty() ? View.GONE : View.VISIBLE);
        }
    }

    private void setItems(Node n, String value) {
        if (n.kind == Codes.KIND_TABLE_ROW) {
            setCells(n, Items.split(value));
            return;
        }
        if (n.kind != Codes.KIND_DROPDOWN) {
            skipProp(n, Codes.PROP_ITEMS);
            return;
        }
        String[] items = Items.split(value);
        if (n.adapterSet && Arrays.equals(items, n.items)) {
            return;
        }
        n.items = items;
        n.adapterSet = true;
        ArrayAdapter<String> a = new ArrayAdapter<>(n.ctx,
                android.R.layout.simple_spinner_item, items);
        a.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);
        ((Spinner) n.view).setAdapter(a);
        syncSpinner(n);
    }

    /**
     * Shows the selected option. Records the index first, because the Spinner reports the
     * change from its next layout pass and the listener compares against it.
     */
    private void syncSpinner(Node n) {
        Spinner sp = (Spinner) n.view;
        int want = Items.effectiveIndex(n.selIndex, n.items.length);
        n.lastIndex = want;
        if (want >= 0 && sp.getSelectedItemPosition() != want) {
            sp.setSelection(want, false);
        }
    }

    /** Rebuilds the host-owned cells of a TableRow. Rust children stay after them. */
    private void setCells(Node n, String[] items) {
        if (Arrays.equals(items, n.items)) {
            return;
        }
        n.items = items;
        ViewGroup row = n.content;
        row.removeViews(0, n.hostViews);
        for (int i = 0; i < items.length; i++) {
            TextView cell = new TextView(n.ctx);
            cell.setText(items[i]);
            cell.setPadding(px(12), 0, px(12), 0);
            row.addView(cell, i, new TableRow.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        }
        n.hostViews = items.length;
    }

    private void setSrc(Node n, String value) {
        if (n.kind != Codes.KIND_IMAGE) {
            skipProp(n, Codes.PROP_SRC);
            return;
        }
        if (Objects.equals(n.src, value)) {
            return;
        }
        n.src = value;
        Bitmap bmp = decodeImage(value);
        ImageView iv = (ImageView) n.view;
        if (bmp == null) {
            iv.setImageDrawable(null);
        } else {
            iv.setImageBitmap(bmp);
        }
    }

    /** Decodes an SRC value. Logs and returns null when it fails or the scheme is unknown. */
    private Bitmap decodeImage(String src) {
        int kind = ImageSrc.classify(src);
        if (kind == ImageSrc.NONE) {
            return null;
        }
        Bitmap bmp = null;
        try {
            if (kind == ImageSrc.DATA) {
                byte[] bytes = ImageSrc.decodeData(src);
                if (bytes != null) {
                    bmp = BitmapFactory.decodeByteArray(bytes, 0, bytes.length);
                }
            } else if (kind == ImageSrc.FILE) {
                bmp = BitmapFactory.decodeFile(src);
            } else if (kind == ImageSrc.ASSET) {
                String name = ImageSrc.assetName(src);
                if (name != null) {
                    try (InputStream in = context.getAssets().open(name)) {
                        bmp = BitmapFactory.decodeStream(in);
                    }
                }
            } else {
                Log.w(TAG, "image SRC scheme is not supported, shows nothing");
                return null;
            }
        } catch (IOException | RuntimeException e) {
            Log.w(TAG, "image SRC failed: " + e);
        }
        if (bmp == null) {
            Log.w(TAG, "image SRC could not be decoded, shows nothing");
        }
        return bmp;
    }

    private void openHref(String href) {
        if (!HrefPolicy.allowed(href)) {
            Log.w(TAG, "link HREF is not http, https or mailto, not opened");
            return;
        }
        try {
            Intent i = new Intent(Intent.ACTION_VIEW, Uri.parse(href));
            if (!(context instanceof android.app.Activity)) {
                i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            }
            context.startActivity(i);
        } catch (ActivityNotFoundException | SecurityException e) {
            Log.w(TAG, "no activity opens the link: " + e);
        }
    }

    // Theme lookups take the node's context. A themed node ignores the activity's theme,
    // and the other nodes follow the system dark mode.

    private int themeColor(Context c, int attr, int fallback) {
        android.util.TypedValue tv = new android.util.TypedValue();
        if (!c.getTheme().resolveAttribute(attr, tv, true)) {
            return fallback;
        }
        if (tv.resourceId != 0) {
            return c.getColor(tv.resourceId);
        }
        return tv.data;
    }

    private ColorStateList themeColors(Context c, int attr) {
        TypedArray a = c.getTheme().obtainStyledAttributes(new int[] {attr});
        try {
            return a.getColorStateList(0);
        } finally {
            a.recycle();
        }
    }

    private Drawable themeDrawable(Context c, int attr) {
        TypedArray a = c.getTheme().obtainStyledAttributes(new int[] {attr});
        try {
            return a.getDrawable(0);
        } finally {
            a.recycle();
        }
    }

    private Drawable copyOf(Drawable d) {
        Drawable.ConstantState cs = d == null ? null : d.getConstantState();
        return cs == null ? new ColorDrawable(Color.TRANSPARENT)
                : cs.newDrawable(context.getResources());
    }

    /** Tab: selected state, bold text and an accent underline. */
    private void applyTabSelected(Node n, boolean on) {
        if (n.selected == on) {
            return;
        }
        n.selected = on;
        Button b = (Button) n.view;
        b.setSelected(on);
        b.setTypeface(Typeface.create(n.baseFace == null ? Typeface.DEFAULT : n.baseFace,
                on ? Typeface.BOLD : Typeface.NORMAL));
        if (on) {
            int accent = themeColor(n.ctx, android.R.attr.colorAccent, 0xFF2196F3);
            GradientDrawable bar = new GradientDrawable();
            bar.setColor(accent);
            LayerDrawable ld = new LayerDrawable(new Drawable[] {copyOf(n.baseBg), bar});
            ld.setLayerHeight(1, px(2));
            ld.setLayerGravity(1, Gravity.BOTTOM | Gravity.FILL_HORIZONTAL);
            b.setBackground(ld);
            b.setTextColor(accent);
        } else {
            b.setBackground(copyOf(n.baseBg));
            b.setTextColor(n.baseText);
        }
        applyPadding(n);
    }

    /** ListItem: ripple when enabled, a highlight when activated. */
    private void applyListBackground(Node n) {
        StateListDrawable states = new StateListDrawable();
        states.addState(new int[] {android.R.attr.state_activated}, new ColorDrawable(
                themeColor(n.ctx, android.R.attr.colorControlHighlight, 0x33888888)));
        states.addState(new int[0], new ColorDrawable(Color.TRANSPARENT));
        Drawable ripple = n.view.isEnabled()
                ? themeDrawable(n.ctx, android.R.attr.selectableItemBackground) : null;
        n.view.setBackground(ripple == null ? states
                : new LayerDrawable(new Drawable[] {states, ripple}));
        applyPadding(n);
    }

    /** The view that shows the node. A Dialog's own view is a placeholder, so it is the content. */
    private static View face(Node n) {
        if (n.kind == Codes.KIND_SPOTLIGHT) {
            return n.content; // The callout card.
        }
        return n.kind == Codes.KIND_DIALOG ? (View) n.content.getParent() : n.view;
    }

    private void setLabel(Node n, String value) {
        View v = face(n);
        v.setContentDescription(value);
        if (v instanceof EditText) {
            ((EditText) v).setHint(value);
        }
    }

    private void clearProp(Node n, int prop) {
        switch (prop) {
            case Codes.PROP_WIDTH:
            case Codes.PROP_HEIGHT:
            case Codes.PROP_MIN_WIDTH:
            case Codes.PROP_MIN_HEIGHT:
            case Codes.PROP_MAX_WIDTH:
            case Codes.PROP_MAX_HEIGHT:
            case Codes.PROP_BASIS:
            case Codes.PROP_PAD_LEFT:
            case Codes.PROP_PAD_TOP:
            case Codes.PROP_PAD_RIGHT:
            case Codes.PROP_PAD_BOTTOM:
            case Codes.PROP_TEXT_SIZE:
                setNumber(n, prop, Float.NaN);
                break;
            case Codes.PROP_VISIBLE:
            case Codes.PROP_ENABLED:
                setNumber(n, prop, 1);
                break;
            case Codes.PROP_MAX:
                setNumber(n, prop, 100);
                break;
            case Codes.PROP_SHOW_TARGET:
                clearQuery(n);
                break;
            case Codes.PROP_SPOT_TARGET:
                setSpotTarget(n, 0);
                break;
            case Codes.PROP_SPOT_MESSAGE:
                setString(n, prop, "");
                break;
            case Codes.PROP_SPOT_PLACEMENT:
            case Codes.PROP_SPOT_DISMISSIBLE:
                setNumber(n, prop, 0);
                break;
            case Codes.PROP_SPOT_DIM:
            case Codes.PROP_SPOT_RING:
            case Codes.PROP_SPOT_POINTER:
                setNumber(n, prop, 1);
                break;
            case Codes.PROP_SPOT_PADDING:
                setNumber(n, prop, 6);
                break;
            case Codes.PROP_SPOT_RADIUS:
                setNumber(n, prop, Float.NaN);
                break;
            case Codes.PROP_SPOT_MAX_WIDTH:
                setNumber(n, prop, 320);
                break;
            case Codes.PROP_SPOT_SCRIM:
            case Codes.PROP_SPOT_RING_COLOR:
            case Codes.PROP_SPOT_SURFACE:
            case Codes.PROP_SPOT_TEXT:
            case Codes.PROP_SPOT_BORDER:
                if (n.spot != null) {
                    n.spot.clearColor(spotColorIndex(prop));
                }
                break;
            case Codes.PROP_SPOT_RING_WIDTH:
            case Codes.PROP_SPOT_CALLOUT_RADIUS:
            case Codes.PROP_SPOT_CALLOUT_PADDING:
            case Codes.PROP_SPOT_ARROW:
            case Codes.PROP_SPOT_GAP:
                setNumber(n, prop, Float.NaN);
                break;
            case Codes.PROP_SPOT_SHADOW:
                setNumber(n, prop, -1);
                break;
            case Codes.PROP_SPOT_MODAL:
            case Codes.PROP_SPOT_DIALOG:
            case Codes.PROP_ABOVE_SPOTLIGHT:
                setNumber(n, prop, 0);
                break;
            case Codes.PROP_SHOW_MIN_W:
            case Codes.PROP_SHOW_MAX_W:
            case Codes.PROP_SHOW_MIN_H:
            case Codes.PROP_SHOW_MAX_H:
                setNumber(n, prop, Float.NaN);
                break;
            case Codes.PROP_ROLE:
            case Codes.PROP_SELECTED_INDEX:
                setNumber(n, prop, -1);
                break;
            case Codes.PROP_TEXT:
            case Codes.PROP_ITEMS:
                setString(n, prop, "");
                break;
            case Codes.PROP_SRC:
                setSrc(n, null);
                break;
            case Codes.PROP_HREF:
                if (n.kind == Codes.KIND_LINK) {
                    n.href = null;
                }
                break;
            case Codes.PROP_A11Y_LABEL:
                setLabel(n, null);
                break;
            case Codes.PROP_FILL:
            case Codes.PROP_GROW:
            case Codes.PROP_JUSTIFY:
            case Codes.PROP_ALIGN:
            case Codes.PROP_GAP:
            case Codes.PROP_WRAP:
            case Codes.PROP_SCROLLBAR:
            case Codes.PROP_TEXT_WRAP:
            case Codes.PROP_TEXT_ALIGN:
            case Codes.PROP_ELLIPSIS:
            case Codes.PROP_CHECKED:
            case Codes.PROP_VALUE:
            case Codes.PROP_MIN:
            case Codes.PROP_STEP:
            case Codes.PROP_PASSWORD:
            case Codes.PROP_APPEARANCE:
            case Codes.PROP_SELECTED:
                setNumber(n, prop, 0);
                break;
            default:
                Log.w(TAG, "unknown prop " + prop + " in CLEAR, skipped");
        }
    }

    /** Float, integer, enum and bool props all arrive here. NaN means "unset". */
    private void setNumber(Node n, int prop, float v) {
        boolean on = v != 0;
        switch (prop) {
            case Codes.PROP_WIDTH:
                n.width = v;
                applyLayout(n);
                break;
            case Codes.PROP_HEIGHT:
                n.height = v;
                applyLayout(n);
                break;
            case Codes.PROP_MIN_WIDTH:
                n.minW = v;
                applyLayout(n);
                break;
            case Codes.PROP_MIN_HEIGHT:
                n.minH = v;
                applyLayout(n);
                break;
            case Codes.PROP_MAX_WIDTH:
                n.maxW = v;
                applyLayout(n);
                break;
            case Codes.PROP_MAX_HEIGHT:
                n.maxH = v;
                applyLayout(n);
                break;
            case Codes.PROP_FILL:
                n.fill = on;
                applyLayout(n);
                break;
            case Codes.PROP_GROW:
                n.grow = v;
                applyLayout(n);
                break;
            case Codes.PROP_BASIS:
                n.basis = v;
                applyLayout(n);
                break;
            case Codes.PROP_PAD_LEFT:
            case Codes.PROP_PAD_TOP:
            case Codes.PROP_PAD_RIGHT:
            case Codes.PROP_PAD_BOTTOM:
                n.pad[prop - Codes.PROP_PAD_LEFT] = v;
                applyPadding(n);
                break;
            case Codes.PROP_VISIBLE: {
                n.visible = on;
                applyShown(n);
                break;
            }
            case Codes.PROP_SHOW_TARGET:
                n.queryOn = true;
                n.showTarget = (int) v;
                queryNodes.add(n);
                scheduleQuery(n);
                break;
            case Codes.PROP_SPOT_PLACEMENT:
            case Codes.PROP_SPOT_DIM:
            case Codes.PROP_SPOT_RING:
            case Codes.PROP_SPOT_POINTER:
            case Codes.PROP_SPOT_PADDING:
            case Codes.PROP_SPOT_RADIUS:
            case Codes.PROP_SPOT_MAX_WIDTH:
            case Codes.PROP_SPOT_DISMISSIBLE:
            case Codes.PROP_SPOT_RING_WIDTH:
            case Codes.PROP_SPOT_CALLOUT_RADIUS:
            case Codes.PROP_SPOT_CALLOUT_PADDING:
            case Codes.PROP_SPOT_ARROW:
            case Codes.PROP_SPOT_GAP:
            case Codes.PROP_SPOT_SHADOW:
            case Codes.PROP_SPOT_MODAL:
            case Codes.PROP_SPOT_DIALOG:
                setSpotNumber(n, prop, v);
                break;
            case Codes.PROP_ABOVE_SPOTLIGHT:
                if (on) {
                    exemptNodes.add(n);
                } else {
                    exemptNodes.remove(n);
                }
                break;
            case Codes.PROP_SHOW_MIN_W:
                n.showMinW = v;
                scheduleQuery(n);
                break;
            case Codes.PROP_SHOW_MAX_W:
                n.showMaxW = v;
                scheduleQuery(n);
                break;
            case Codes.PROP_SHOW_MIN_H:
                n.showMinH = v;
                scheduleQuery(n);
                break;
            case Codes.PROP_SHOW_MAX_H:
                n.showMaxH = v;
                scheduleQuery(n);
                break;
            case Codes.PROP_ENABLED:
                if (face(n).isEnabled() != on) {
                    face(n).setEnabled(on);
                    if (n.kind == Codes.KIND_DIALOG) {
                        n.content.setEnabled(on);
                    }
                    if (n.kind == Codes.KIND_LIST_ITEM || n.kind == Codes.KIND_TABLE_ROW) {
                        applyListBackground(n);
                    }
                }
                break;
            case Codes.PROP_JUSTIFY:
                if (isLinear(n)) {
                    n.justify = (int) v;
                    applyContainer(n);
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_ALIGN:
                if (n.kind == Codes.KIND_ROW || n.kind == Codes.KIND_COLUMN
                        || n.kind == Codes.KIND_STACK) {
                    n.align = (int) v;
                    relayoutChildren(n);
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_GAP:
                if (isLinear(n)) {
                    n.gap = v;
                    applyContainer(n);
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_WRAP:
                // Hosts may ignore WRAP for now.
                break;
            case Codes.PROP_SCROLLBAR:
                if (n.kind == Codes.KIND_SCROLL) {
                    n.view.setVerticalScrollBarEnabled(on);
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_TEXT_SIZE:
                if (n.view instanceof TextView) {
                    TextView t = (TextView) n.view;
                    if (Float.isNaN(v)) {
                        t.setTextSize(TypedValue.COMPLEX_UNIT_PX, n.defTextPx);
                    } else {
                        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, v);
                    }
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_TEXT_WRAP:
                if (n.kind == Codes.KIND_TEXT) {
                    n.textWrap = (int) v;
                    applyTextFlags(n);
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_TEXT_ALIGN:
                if (n.kind == Codes.KIND_TEXT) {
                    applyTextAlign((TextView) n.view, (int) v);
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_ELLIPSIS:
                if (n.kind == Codes.KIND_TEXT) {
                    n.ellipsis = on;
                    applyTextFlags(n);
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_ROLE:
                n.role = (int) v;
                applyRole(n);
                break;
            case Codes.PROP_CHECKED:
                if (n.view instanceof CompoundButton) {
                    CompoundButton c = (CompoundButton) n.view;
                    if (c.isChecked() != on) {
                        c.setChecked(on);
                    }
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_VALUE:
            case Codes.PROP_MIN:
            case Codes.PROP_MAX:
            case Codes.PROP_STEP:
                if (n.kind == Codes.KIND_SLIDER
                        || (n.kind == Codes.KIND_PROGRESS && prop != Codes.PROP_STEP)) {
                    if (prop == Codes.PROP_VALUE) {
                        n.value = v;
                    } else if (prop == Codes.PROP_MIN) {
                        n.min = v;
                    } else if (prop == Codes.PROP_MAX) {
                        n.max = v;
                    } else {
                        n.step = v;
                    }
                    syncSlider(n);
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_SELECTED_INDEX:
                if (n.kind == Codes.KIND_DROPDOWN) {
                    n.selIndex = (int) v;
                    syncSpinner(n);
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_SELECTED:
                if (n.kind == Codes.KIND_TAB) {
                    applyTabSelected(n, on);
                } else if (n.kind == Codes.KIND_LIST_ITEM || n.kind == Codes.KIND_TABLE_ROW) {
                    if (n.view.isActivated() != on) {
                        n.view.setActivated(on);
                    }
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_PASSWORD:
                if (n.kind == Codes.KIND_TEXT_INPUT) {
                    applyPassword((EditText) n.view, on);
                } else {
                    skipProp(n, prop);
                }
                break;
            case Codes.PROP_APPEARANCE:
                if (n.kind == Codes.KIND_BUTTON) {
                    applyAppearance(n, v != 0);
                } else {
                    skipProp(n, prop);
                }
                break;
            default:
                Log.w(TAG, "unknown prop " + prop + ", skipped");
        }
    }

    private void setSpotNumber(Node n, int prop, float v) {
        if (n.spot == null) {
            skipProp(n, prop);
            return;
        }
        switch (prop) {
            case Codes.PROP_SPOT_PLACEMENT:
                n.spot.setPlacement((int) v);
                break;
            case Codes.PROP_SPOT_DIM:
                n.spot.setDim(v != 0);
                break;
            case Codes.PROP_SPOT_RING:
                n.spot.setRing(v != 0);
                break;
            case Codes.PROP_SPOT_POINTER:
                n.spot.setPointer(v != 0);
                break;
            case Codes.PROP_SPOT_PADDING:
                n.spot.setPaddingDp(v);
                break;
            case Codes.PROP_SPOT_RADIUS:
                n.spot.setRadiusDp(v);
                break;
            case Codes.PROP_SPOT_MAX_WIDTH:
                n.spot.setMaxWidthDp(v);
                break;
            case Codes.PROP_SPOT_RING_WIDTH:
                n.spot.setRingWidthDp(v);
                break;
            case Codes.PROP_SPOT_CALLOUT_RADIUS:
                n.spot.setCalloutRadiusDp(v);
                break;
            case Codes.PROP_SPOT_CALLOUT_PADDING:
                n.spot.setCalloutPaddingDp(v);
                break;
            case Codes.PROP_SPOT_ARROW:
                n.spot.setArrowDp(v);
                break;
            case Codes.PROP_SPOT_GAP:
                n.spot.setGapDp(v);
                break;
            case Codes.PROP_SPOT_SHADOW:
                n.spot.setShadow((int) v);
                break;
            case Codes.PROP_SPOT_MODAL:
                n.spot.setModal(v != 0);
                break;
            case Codes.PROP_SPOT_DIALOG:
                n.spot.setDialog(v != 0);
                break;
            default:
                n.spot.setDismissible(v != 0);
                updateBack();
                break;
        }
    }

    /** The colour token a prop sets, or -1 for a prop that is not a colour. */
    private static int spotColorIndex(int prop) {
        switch (prop) {
            case Codes.PROP_SPOT_SCRIM:
                return SpotlightView.C_SCRIM;
            case Codes.PROP_SPOT_RING_COLOR:
                return SpotlightView.C_RING;
            case Codes.PROP_SPOT_SURFACE:
                return SpotlightView.C_SURFACE;
            case Codes.PROP_SPOT_TEXT:
                return SpotlightView.C_TEXT;
            case Codes.PROP_SPOT_BORDER:
                return SpotlightView.C_BORDER;
            default:
                return -1;
        }
    }

    private void setSpotColor(Node n, int prop, int argb) {
        if (n.spot == null) {
            skipProp(n, prop);
            return;
        }
        n.spot.setColor(spotColorIndex(prop), argb);
    }

    /** Hands every spotlight the views marked above the spotlights. */
    private void refreshExempt() {
        if (spotNodes.isEmpty()) {
            return;
        }
        List<View> views = new ArrayList<>();
        for (Node e : exemptNodes) {
            if (e.view != null) {
                views.add(e.view);
            }
        }
        for (Node s : spotNodes) {
            s.spot.setExempt(views);
        }
    }

    private void skipProp(Node n, int prop) {
        Log.w(TAG, "prop " + prop + " does not apply to kind " + n.kind + ", skipped");
    }

    private static boolean isLinear(Node n) {
        return n.kind == Codes.KIND_ROW || n.kind == Codes.KIND_COLUMN;
    }

    // Prop helpers.

    private int px(float dp) {
        return Math.round(dp * density);
    }

    private void applyPadding(Node n) {
        int[] p = new int[4];
        for (int i = 0; i < 4; i++) {
            p[i] = Float.isNaN(n.pad[i]) ? n.defPad[i] : px(n.pad[i]);
        }
        n.view.setPadding(p[0], p[1], p[2], p[3]);
    }

    private void applyTextFlags(Node n) {
        TextView t = (TextView) n.view;
        boolean noWrap = n.textWrap == 0;
        t.setMaxLines(noWrap ? 1 : Integer.MAX_VALUE);
        t.setHorizontallyScrolling(noWrap && !n.ellipsis);
        t.setEllipsize(n.ellipsis ? TextUtils.TruncateAt.END : null);
    }

    private void applyTextAlign(TextView t, int align) {
        int h;
        switch (align) {
            case 1:
                h = Gravity.CENTER_HORIZONTAL;
                break;
            case 2:
                h = Gravity.END;
                break;
            default:
                h = Gravity.START;
        }
        t.setGravity(h | Gravity.TOP);
        if (Build.VERSION.SDK_INT >= 26) {
            t.setJustificationMode(align == 3
                    ? Layout.JUSTIFICATION_MODE_INTER_WORD
                    : Layout.JUSTIFICATION_MODE_NONE);
        }
    }

    private void applyPassword(EditText e, boolean password) {
        int want = InputType.TYPE_CLASS_TEXT
                | (password ? InputType.TYPE_TEXT_VARIATION_PASSWORD : 0);
        if (e.getInputType() == want) {
            return;
        }
        e.setInputType(want);
        // Switching the input type resets the typeface to monospace for passwords.
        e.setTypeface(android.graphics.Typeface.DEFAULT);
    }

    private void applyRole(final Node n) {
        if (n.role < 0) {
            if (Build.VERSION.SDK_INT >= 28) {
                n.view.setAccessibilityHeading(false);
            }
            n.view.setAccessibilityDelegate(null);
            return;
        }
        final boolean heading = Roles.isHeading(n.role);
        final String cls = Roles.className(n.role);
        if (Build.VERSION.SDK_INT >= 28) {
            n.view.setAccessibilityHeading(heading);
        }
        if (cls == null && !heading) {
            n.view.setAccessibilityDelegate(null);
            return;
        }
        n.view.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View v, AccessibilityNodeInfo info) {
                super.onInitializeAccessibilityNodeInfo(v, info);
                if (cls != null) {
                    info.setClassName(cls);
                }
                if (heading && Build.VERSION.SDK_INT >= 28) {
                    info.setHeading(true);
                }
            }
        });
    }

    /** Pushes slider state onto the SeekBar. Equal values are not set again. */
    private void syncSlider(Node n) {
        ProgressBar s = (ProgressBar) n.view; // A SeekBar is a ProgressBar.
        boolean bar = n.kind == Codes.KIND_PROGRESS;
        int max = bar ? ProgressMath.max(n.min, n.max)
                : SliderMath.positions(n.min, n.max, n.step);
        if (s.getMax() != max) {
            s.setMax(max);
        }
        int progress = bar ? ProgressMath.progress(n.value, n.min, n.max)
                : SliderMath.progressFor(n.value, n.min, n.max, n.step);
        if (s.getProgress() != progress) {
            s.setProgress(progress);
        }
    }

    private void applyAppearance(Node n, boolean ghost) {
        if (n.ghost == ghost) {
            return;
        }
        n.ghost = ghost;
        Button b = (Button) n.view;
        if (ghost) {
            Button ghostTemplate = n.ctx == context ? this.ghostTemplate : null;
            if (ghostTemplate == null) {
                ghostTemplate = new Button(n.ctx, null, android.R.attr.borderlessButtonStyle);
                if (n.ctx == context) {
                    this.ghostTemplate = ghostTemplate;
                }
            }
            Drawable bg = ghostTemplate.getBackground();
            Drawable.ConstantState cs = bg == null ? null : bg.getConstantState();
            if (cs != null) {
                b.setBackground(cs.newDrawable(context.getResources()));
            } else {
                b.setBackgroundColor(Color.TRANSPARENT);
            }
            b.setTextColor(ghostTemplate.getTextColors());
            b.setStateListAnimator(null);
            n.defPad[0] = ghostTemplate.getPaddingLeft();
            n.defPad[1] = ghostTemplate.getPaddingTop();
            n.defPad[2] = ghostTemplate.getPaddingRight();
            n.defPad[3] = ghostTemplate.getPaddingBottom();
        } else {
            b.setBackground(n.solidBg);
            b.setTextColor(n.solidText);
            b.setStateListAnimator(n.solidAnim);
            Button plain = new Button(n.ctx);
            n.defPad[0] = plain.getPaddingLeft();
            n.defPad[1] = plain.getPaddingTop();
            n.defPad[2] = plain.getPaddingRight();
            n.defPad[3] = plain.getPaddingBottom();
        }
        applyPadding(n);
    }

    // Size queries.

    /** The view whose content box a query measures. A Dialog measures its content. */
    private static View queryTargetView(Node t) {
        return t.kind == Codes.KIND_DIALOG || t.kind == Codes.KIND_SPOTLIGHT ? t.content : t.view;
    }

    /** Shows or hides the node from VISIBLE and its size query. */
    private void applyShown(Node n) {
        if (n.kind == Codes.KIND_DIALOG || n.kind == Codes.KIND_SPOTLIGHT) {
            refreshDialogs(n.id);
            return;
        }
        int want = n.visible && n.queryOk ? View.VISIBLE : View.GONE;
        if (n.view.getVisibility() != want) {
            n.view.setVisibility(want);
        }
    }

    /** Turns the query off. The node follows VISIBLE alone again. */
    private void clearQuery(Node n) {
        n.queryOn = false;
        n.showTarget = 0;
        unbindQuery(n);
        queryNodes.remove(n);
        if (!n.queryOk) {
            n.queryOk = true;
            applyShown(n);
        }
    }

    private void unbindQuery(Node n) {
        if (n.queryView != null && n.queryListener != null) {
            n.queryView.removeOnLayoutChangeListener(n.queryListener);
        }
        n.queryView = null;
        n.queryViewId = 0;
    }

    /** Puts the layout listener on the current target. Returns the target view or null. */
    private View bindQuery(final Node n) {
        int targetId = n.showTarget == 0 ? tree.parentOf(n.id) : n.showTarget;
        Node t = targetId == 0 ? null : nodes.get(targetId);
        View tv = t == null ? null : queryTargetView(t);
        if (tv != n.queryView) {
            unbindQuery(n);
            if (tv != null) {
                if (n.queryListener == null) {
                    n.queryListener = (v, l, tp, r, b, ol, ot, or, ob) -> scheduleQuery(n);
                }
                tv.addOnLayoutChangeListener(n.queryListener);
                queryNodes.add(n);
                n.queryView = tv;
                n.queryViewId = targetId;
            }
        }
        return tv;
    }

    /** Checks the query once after the current pass, never inside a layout pass. */
    private void scheduleQuery(final Node n) {
        if (!n.queryOn || n.queryPosted) {
            return;
        }
        n.queryPosted = true;
        n.view.post(() -> {
            n.queryPosted = false;
            if (nodes.get(n.id) == n && n.queryOn) {
                evaluateQuery(n);
            }
        });
    }

    private void evaluateQuery(Node n) {
        View tv = bindQuery(n);
        boolean ok = true;
        if (tv != null) {
            boolean laid = tv.isLaidOut();
            float w = (tv.getWidth() - tv.getPaddingLeft() - tv.getPaddingRight()) / density;
            float h = (tv.getHeight() - tv.getPaddingTop() - tv.getPaddingBottom()) / density;
            ok = SizeQuery.matches(laid, w, h,
                    n.showMinW, n.showMaxW, n.showMinH, n.showMaxH);
        }
        if (ok != n.queryOk) {
            n.queryOk = ok;
            applyShown(n);
        }
    }

    // Containers and layout.

    private void applyContainer(Node n) {
        if (!(n.content instanceof FlexLinearLayout)) {
            return;
        }
        FlexLinearLayout l = (FlexLinearLayout) n.content;
        boolean horizontal = l.getOrientation() == LinearLayout.HORIZONTAL;
        int main;
        switch (n.justify) {
            case 1:
                main = horizontal ? Gravity.CENTER_HORIZONTAL : Gravity.CENTER_VERTICAL;
                break;
            case 2:
                main = horizontal ? Gravity.END : Gravity.BOTTOM;
                break;
            default:
                main = horizontal ? Gravity.START : Gravity.TOP;
        }
        l.setGravity(main);
        l.setSpaceMode(n.justify >= 3 && n.justify <= 5 ? n.justify : 0);
        int gap = px(Math.max(0, n.gap));
        if (gap > 0) {
            GradientDrawable d = new GradientDrawable();
            d.setSize(gap, gap);
            l.setDividerDrawable(d);
            l.setShowDividers(LinearLayout.SHOW_DIVIDER_MIDDLE);
        } else {
            l.setShowDividers(LinearLayout.SHOW_DIVIDER_NONE);
            l.setDividerDrawable(null);
        }
    }

    private void relayoutChildren(Node n) {
        for (int child : tree.childrenOf(n.id)) {
            Node c = nodes.get(child);
            if (c != null) {
                applyLayout(c);
            }
        }
    }

    /** Computes layout params from the node's props and its current parent. */
    private void applyLayout(Node n) {
        if (n.minW != n.minW) {
            n.view.setMinimumWidth(n.defMinW);
        } else {
            n.view.setMinimumWidth(px(n.minW));
        }
        if (n.minH != n.minH) {
            n.view.setMinimumHeight(n.defMinH);
        } else {
            n.view.setMinimumHeight(px(n.minH));
        }
        int parentId = tree.parentOf(n.id);
        Node p = parentId == 0 ? null : nodes.get(parentId);
        if (p == null && n.id != rootId) {
            return; // Detached. INSERT or SET_ROOT will call this again.
        }
        ViewGroup content = p == null ? null : p.content;
        ViewGroup.LayoutParams lp;
        if (content instanceof LinearLayout) {
            lp = linearParams(n, p, (LinearLayout) content);
        } else {
            lp = frameParams(n, p);
        }
        n.view.setLayoutParams(lp);
    }

    /** Width of a Slider or TextInput that has no WIDTH, MIN_WIDTH, FILL or GROW. */
    private static final float DEFAULT_FIELD_WIDTH_DP = 160f;

    private static float clampMax(float v, float max) {
        return Float.isNaN(max) ? v : Math.min(v, max);
    }

    private int size(Node n, boolean horizontalAxis, boolean main, boolean stretch) {
        if (n.kind == Codes.KIND_DIALOG || n.kind == Codes.KIND_SPOTLIGHT) {
            return 0; // A placeholder. The window or the overlay is separate.
        }
        float explicit = horizontalAxis ? n.width : n.height;
        float max = horizontalAxis ? n.maxW : n.maxH;
        if (main) {
            if (!Float.isNaN(n.basis)) {
                return px(clampMax(n.basis, max));
            }
            if (!Float.isNaN(explicit)) {
                return px(clampMax(explicit, max));
            }
            if (n.grow > 0) {
                return 0;
            }
        } else if (!Float.isNaN(explicit)) {
            return px(clampMax(explicit, max));
        }
        if (n.kind == Codes.KIND_DIVIDER) {
            return horizontalAxis ? ViewGroup.LayoutParams.MATCH_PARENT : px(1);
        }
        if (n.fill || stretch) {
            return ViewGroup.LayoutParams.MATCH_PARENT;
        }
        boolean slim = n.kind == Codes.KIND_SLIDER || n.kind == Codes.KIND_TEXT_INPUT
                || n.kind == Codes.KIND_TEXT_AREA || n.kind == Codes.KIND_PROGRESS;
        if (horizontalAxis && slim && Float.isNaN(n.minW)) {
            // A wrap-content SeekBar is as wide as its thumb, and an empty EditText is
            // a sliver. Both get a usable width until the app sets one.
            return px(clampMax(DEFAULT_FIELD_WIDTH_DP, max));
        }
        return ViewGroup.LayoutParams.WRAP_CONTENT;
    }

    private LinearLayout.LayoutParams linearParams(Node n, Node p, LinearLayout ll) {
        boolean horizontal = ll.getOrientation() == LinearLayout.HORIZONTAL;
        // Scroll's own ALIGN does not apply, so its inner layout always aligns to the start.
        int align = p.kind == Codes.KIND_SCROLL ? 0 : p.align;
        boolean stretch = align == 3;
        int w = size(n, true, horizontal, !horizontal && stretch);
        int h = size(n, false, !horizontal, horizontal && stretch);
        LinearLayout.LayoutParams lp = ll instanceof TableLayout ? new TableLayout.LayoutParams(w, h)
                : ll instanceof TableRow ? new TableRow.LayoutParams(w, h)
                : new LinearLayout.LayoutParams(w, h);
        lp.weight = n.grow > 0 ? n.grow : 0;
        if (align == 1) {
            lp.gravity = horizontal ? Gravity.CENTER_VERTICAL : Gravity.CENTER_HORIZONTAL;
        } else if (align == 2) {
            lp.gravity = horizontal ? Gravity.BOTTOM : Gravity.END;
        } else {
            lp.gravity = horizontal ? Gravity.TOP : Gravity.START;
        }
        return lp;
    }

    private FrameLayout.LayoutParams frameParams(Node n, Node p) {
        int align = p == null ? 0 : p.align;
        boolean stretch = align == 3;
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(
                size(n, true, false, stretch), size(n, false, false, stretch));
        if (align == 1) {
            lp.gravity = Gravity.CENTER;
        } else if (align == 2) {
            lp.gravity = Gravity.BOTTOM | Gravity.END;
        } else {
            lp.gravity = Gravity.TOP | Gravity.START;
        }
        return lp;
    }
}
