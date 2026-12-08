package io.github.codefionn.schnellui;

/**
 * Placement rules of a Spotlight callout. A port of {@code place} and {@code arrow_at} in
 * crates/schnellui/src/widgets/spotlight.rs, so the retained, HTML and Android renderers put
 * the callout in the same spot. Pure Java so the rules can be tested on the JVM.
 *
 * <p>Every length is in one unit, pixels in the host. Only the dp constants carry a unit,
 * and the caller scales them.
 */
public final class SpotlightMath {
    private SpotlightMath() {}

    /** Placement codes of SPOT_PLACEMENT. They double as the side a callout sits on. */
    public static final int AUTO = 0;
    public static final int ABOVE = 1;
    public static final int BELOW = 2;
    public static final int START = 3;
    public static final int END = 4;
    /** The side of a callout with no target to sit beside. */
    public static final int CENTERED = 0;

    /** Room kept between the callout and the window edge. */
    public static final float MARGIN_DP = 12f;
    /** Space between the hole and a callout without an arrow. */
    public static final float GAP_DP = 8f;
    /** How far the arrow's tip sticks out of the callout's edge. */
    public static final float ARROW_REACH_DP = 7f;
    /** Air between the arrow's tip and the hole. */
    public static final float ARROW_AIR_DP = 4f;
    /** Largest corner radius of the callout. */
    public static final float CALLOUT_RADIUS_DP = 10f;
    /** Corner radius of the hole when the app sets none, before half the padding is added. */
    public static final float HOLE_RADIUS_DP = 8f;

    /** What a touch does. */
    public static final int ROUTE_CALLOUT = 0;
    public static final int ROUTE_PASS = 1;
    public static final int ROUTE_SWALLOW = 2;

    /** Where {@link #place} puts the callout: its top left corner and its side. */
    public static final class Placement {
        public final float x;
        public final float y;
        public final int side;

        Placement(float x, float y, int side) {
            this.x = x;
            this.y = y;
            this.side = side;
        }
    }

    /** The gap between hole and callout. */
    public static float gap(boolean pointer, float density) {
        return gap(pointer, density, Float.NaN, Float.NaN);
    }

    /**
     * The gap with the theme's tokens: {@code arrowDp} is how far the arrow's tip sticks out
     * and {@code gapDp} the space without an arrow. NaN keeps the default of each.
     */
    public static float gap(boolean pointer, float density, float arrowDp, float gapDp) {
        float reach = Float.isNaN(arrowDp) ? ARROW_REACH_DP : arrowDp;
        float plain = Float.isNaN(gapDp) ? GAP_DP : gapDp;
        return (pointer ? reach + ARROW_AIR_DP : plain) * density;
    }

    /**
     * The corner radius of the hole. {@code radius} is NaN when the app set none.
     * It never exceeds half the shorter side.
     */
    public static float holeRadius(float radius, float padding, float holeW, float holeH,
            float density) {
        float r = Float.isNaN(radius) ? HOLE_RADIUS_DP * density + padding * 0.5f : radius;
        return Math.max(0f, Math.min(r, Math.min(holeW, holeH) * 0.5f));
    }

    private static int opposite(int side) {
        switch (side) {
            case ABOVE:
                return BELOW;
            case BELOW:
                return ABOVE;
            case START:
                return END;
            default:
                return START;
        }
    }

    /**
     * Where a callout of {@code w} by {@code h} goes around the hole, inside the window less
     * {@code margin}. Auto tries below, above, end, then start, and the side with the most room
     * when none fits. An explicit side flips to the opposite one when it does not fit, and
     * otherwise follows the Auto order. The box is clamped into the window, and the near edge
     * wins when the callout is bigger than the room. Without a hole the callout is centred and
     * the side is {@link #CENTERED}.
     */
    public static Placement place(float winX, float winY, float winW, float winH,
            boolean hasHole, float holeX, float holeY, float holeW, float holeH,
            float w, float h, int wanted, float gap, float margin) {
        if (!hasHole) {
            return new Placement(winX + (winW - w) * 0.5f, winY + (winH - h) * 0.5f, CENTERED);
        }
        float innerL = winX + margin;
        float innerT = winY + margin;
        float innerR = winX + winW - margin;
        float innerB = winY + winH - margin;
        // A window narrower than twice the margin has no inner area. Keep it a point.
        innerR = Math.max(innerR, innerL);
        innerB = Math.max(innerB, innerT);
        float holeR = holeX + holeW;
        float holeB = holeY + holeH;
        float[] slack = new float[5];
        slack[BELOW] = innerB - (holeB + gap) - h;
        slack[ABOVE] = (holeY - gap) - innerT - h;
        slack[END] = innerR - (holeR + gap) - w;
        slack[START] = (holeX - gap) - innerL - w;
        int[] order = {BELOW, ABOVE, END, START};
        int side = 0;
        if (wanted != AUTO && slack[wanted] >= 0f) {
            side = wanted;
        } else if (wanted != AUTO && slack[opposite(wanted)] >= 0f) {
            side = opposite(wanted);
        } else {
            for (int s : order) {
                if (slack[s] >= 0f) {
                    side = s;
                    break;
                }
            }
            if (side == 0) {
                side = order[0];
                for (int s : order) {
                    if (slack[s] > slack[side]) {
                        side = s;
                    }
                }
            }
        }
        float centreX = holeX + holeW * 0.5f - w * 0.5f;
        float centreY = holeY + holeH * 0.5f - h * 0.5f;
        float x;
        float y;
        switch (side) {
            case BELOW:
                x = centreX;
                y = holeB + gap;
                break;
            case ABOVE:
                x = centreX;
                y = holeY - gap - h;
                break;
            case END:
                x = holeR + gap;
                y = centreY;
                break;
            default:
                x = holeX - gap - w;
                y = centreY;
                break;
        }
        x = Math.max(Math.min(x, innerR - w), innerL);
        y = Math.max(Math.min(y, innerB - h), innerT);
        return new Placement(x, y, side);
    }

    /**
     * The arrow's centre on the callout edge that faces the target, aimed at the hole's centre
     * and kept {@code inset} away from the callout's corners. Returns x and y.
     */
    public static float[] arrowAt(float calloutX, float calloutY, float calloutW, float calloutH,
            float holeCentreX, float holeCentreY, int side, float inset) {
        switch (side) {
            case BELOW:
                return new float[] {along(holeCentreX, calloutX, calloutW, inset), calloutY};
            case ABOVE:
                return new float[] {
                    along(holeCentreX, calloutX, calloutW, inset), calloutY + calloutH};
            case END:
                return new float[] {calloutX, along(holeCentreY, calloutY, calloutH, inset)};
            default:
                return new float[] {
                    calloutX + calloutW, along(holeCentreY, calloutY, calloutH, inset)};
        }
    }

    private static float along(float target, float start, float extent, float inset) {
        float lo = start + inset;
        float hi = start + extent - inset;
        if (lo > hi) {
            return start + extent * 0.5f;
        }
        return Math.max(lo, Math.min(target, hi));
    }

    /**
     * Where a touch that starts at a point goes. The callout gets its own touches. A touch
     * in the hole reaches the target underneath. Any other touch is swallowed while the dim is
     * on, and passes through when it is off.
     */
    public static int route(boolean onCallout, boolean inHole, boolean dim) {
        if (onCallout) {
            return ROUTE_CALLOUT;
        }
        if (inHole || !dim) {
            return ROUTE_PASS;
        }
        return ROUTE_SWALLOW;
    }

    /**
     * {@link #route(boolean, boolean, boolean)} for a spotlight that may be modal and that
     * lets elements marked above the spotlight through. The callout still comes first and an
     * exempt rectangle passes the touch on even to a modal spotlight. A modal one takes
     * every other touch, its hole included, dim or not.
     */
    public static int route(boolean onCallout, boolean inHole, boolean dim, boolean modal,
            boolean inExempt) {
        if (onCallout) {
            return ROUTE_CALLOUT;
        }
        if (inExempt) {
            return ROUTE_PASS;
        }
        if (modal) {
            return ROUTE_SWALLOW;
        }
        return route(false, inHole, dim);
    }

    /**
     * Whether (x, y) is inside any of the first {@code used} floats of {@code rects}, read as
     * left, top, right, bottom quadruples.
     */
    public static boolean inAny(float[] rects, int used, float x, float y) {
        for (int i = 0; i + 3 < used; i += 4) {
            if (x >= rects[i] && x < rects[i + 2] && y >= rects[i + 1] && y < rects[i + 3]) {
                return true;
            }
        }
        return false;
    }

    /** Whether the first {@code used} floats of two arrays are the same. */
    public static boolean sameRects(float[] a, float[] b, int used) {
        for (int i = 0; i < used; i++) {
            if (a[i] != b[i]) {
                return false;
            }
        }
        return true;
    }
}
