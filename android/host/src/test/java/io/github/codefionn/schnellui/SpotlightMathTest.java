package io.github.codefionn.schnellui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

/** The same cases as the tests of place and arrow_at in widgets/spotlight.rs. */
public class SpotlightMathTest {
    private static final float EPS = 1e-4f;
    private static final float W = 800f;
    private static final float H = 600f;
    private static final float CW = 200f;
    private static final float CH = 100f;
    private static final float GAP = 11f;
    private static final float MARGIN = 12f;

    private static SpotlightMath.Placement at(float x, float y, float w, float h, int wanted) {
        return SpotlightMath.place(0, 0, W, H, true, x, y, w, h, CW, CH, wanted, GAP, MARGIN);
    }

    @Test
    public void autoPrefersBelowThenFlipsAtEachWindowEdge() {
        assertEquals(SpotlightMath.BELOW, at(350, 250, 100, 40, SpotlightMath.AUTO).side);
        assertEquals(SpotlightMath.ABOVE, at(350, 540, 100, 40, SpotlightMath.AUTO).side);
        // No room above or below: beside it, at the end first.
        assertEquals(SpotlightMath.END, at(100, 10, 100, 580, SpotlightMath.AUTO).side);
        assertEquals(SpotlightMath.START, at(600, 10, 100, 580, SpotlightMath.AUTO).side);
        assertEquals(SpotlightMath.START, at(690, 10, 100, 580, SpotlightMath.AUTO).side);
    }

    @Test
    public void anExplicitSideFlipsOnlyWhenItDoesNotFit() {
        assertEquals(SpotlightMath.ABOVE, at(350, 250, 100, 40, SpotlightMath.ABOVE).side);
        assertEquals(SpotlightMath.BELOW, at(350, 10, 100, 40, SpotlightMath.ABOVE).side);
        assertEquals(SpotlightMath.START, at(740, 250, 50, 40, SpotlightMath.END).side);
    }

    @Test
    public void whenNothingFitsTheSideWithTheMostRoomWins() {
        // A callout bigger than any gap around a hole in the middle of the window.
        SpotlightMath.Placement p = SpotlightMath.place(0, 0, 300, 300, true, 100, 100, 100, 100,
                280, 280, SpotlightMath.AUTO, GAP, MARGIN);
        // The slacks tie, so the first side in the Auto order stays, pinned to the near edges.
        assertEquals(SpotlightMath.BELOW, p.side);
        assertEquals(MARGIN, p.x, EPS);
        assertEquals(MARGIN, p.y, EPS);
    }

    @Test
    public void theCalloutIsCentredOnTheHoleAcrossTheSide() {
        SpotlightMath.Placement below = at(350, 250, 100, 40, SpotlightMath.AUTO);
        assertEquals(400f - CW / 2, below.x, EPS);
        assertEquals(290f + GAP, below.y, EPS);
        SpotlightMath.Placement end = at(100, 10, 100, 580, SpotlightMath.AUTO);
        assertEquals(200f + GAP, end.x, EPS);
        assertEquals(300f - CH / 2, end.y, EPS);
    }

    @Test
    public void theCalloutStaysInsideTheWindowMargin() {
        SpotlightMath.Placement corner = at(0, 0, 30, 30, SpotlightMath.AUTO);
        assertTrue(corner.x >= MARGIN && corner.y >= MARGIN);
        SpotlightMath.Placement far = at(780, 580, 20, 20, SpotlightMath.AUTO);
        assertTrue(far.x + CW <= W - MARGIN + 0.01f);
        assertTrue(far.y + CH <= H - MARGIN + 0.01f);
    }

    @Test
    public void aWindowOffsetMovesTheBox() {
        SpotlightMath.Placement p = SpotlightMath.place(10, 20, W, H, true, 360, 270, 100, 40,
                CW, CH, SpotlightMath.AUTO, GAP, MARGIN);
        SpotlightMath.Placement q = at(350, 250, 100, 40, SpotlightMath.AUTO);
        assertEquals(q.x + 10, p.x, EPS);
        assertEquals(q.y + 20, p.y, EPS);
    }

    @Test
    public void aMissingTargetCentresTheCallout() {
        SpotlightMath.Placement p = SpotlightMath.place(0, 0, W, H, false, 0, 0, 0, 0, CW, CH,
                SpotlightMath.AUTO, GAP, MARGIN);
        assertEquals(SpotlightMath.CENTERED, p.side);
        assertEquals(300f, p.x, EPS);
        assertEquals(250f, p.y, EPS);
    }

    @Test
    public void theArrowAimsAtTheTargetAndKeepsOffTheCorners() {
        float inset = 8f + SpotlightMath.ARROW_REACH_DP + 2f;
        float[] a = SpotlightMath.arrowAt(100, 100, 200, 100, 200, 30, SpotlightMath.BELOW, inset);
        assertEquals(200f, a[0], EPS);
        assertEquals(100f, a[1], EPS);
        a = SpotlightMath.arrowAt(100, 100, 200, 100, 10, 30, SpotlightMath.BELOW, inset);
        assertEquals(100f + inset, a[0], EPS);
        a = SpotlightMath.arrowAt(100, 100, 200, 100, 20, 140, SpotlightMath.START, inset);
        assertEquals(300f, a[0], EPS);
        assertEquals(140f, a[1], EPS);
        a = SpotlightMath.arrowAt(100, 100, 200, 100, 20, 140, SpotlightMath.END, inset);
        assertEquals(100f, a[0], EPS);
        a = SpotlightMath.arrowAt(100, 100, 200, 100, 150, 30, SpotlightMath.ABOVE, inset);
        assertEquals(200f, a[1], EPS);
        // A callout too small for the insets takes the middle.
        a = SpotlightMath.arrowAt(0, 0, 20, 20, 500, 500, SpotlightMath.BELOW, inset);
        assertEquals(10f, a[0], EPS);
    }

    @Test
    public void holeRadiusFollowsTheAppOrTheDefaultAndFitsTheHole() {
        assertEquals(4f, SpotlightMath.holeRadius(4f, 6f, 100, 40, 2f), EPS);
        assertEquals(16f + 3f, SpotlightMath.holeRadius(Float.NaN, 6f, 100, 80, 2f), EPS);
        assertEquals(20f, SpotlightMath.holeRadius(99f, 6f, 100, 40, 2f), EPS);
        assertEquals(0f, SpotlightMath.holeRadius(-3f, 0f, 100, 40, 1f), EPS);
    }

    @Test
    public void gapLeavesRoomForTheArrow() {
        assertEquals(22f, SpotlightMath.gap(true, 2f), EPS);
        assertEquals(16f, SpotlightMath.gap(false, 2f), EPS);
    }

    @Test
    public void touchesReachTheTargetThroughTheHoleAndStopAtTheDim() {
        assertEquals(SpotlightMath.ROUTE_CALLOUT, SpotlightMath.route(true, false, true));
        assertEquals(SpotlightMath.ROUTE_CALLOUT, SpotlightMath.route(true, true, true));
        assertEquals(SpotlightMath.ROUTE_PASS, SpotlightMath.route(false, true, true));
        assertEquals(SpotlightMath.ROUTE_SWALLOW, SpotlightMath.route(false, false, true));
        assertEquals(SpotlightMath.ROUTE_PASS, SpotlightMath.route(false, false, false));
    }

    @Test
    public void theGapFollowsTheArrowAndGapTokens() {
        assertEquals(11f * 2, SpotlightMath.gap(true, 2f), EPS);
        assertEquals(8f * 2, SpotlightMath.gap(false, 2f), EPS);
        // Tokens: the arrow's reach plus the air, or the plain gap.
        assertEquals((12f + SpotlightMath.ARROW_AIR_DP) * 2, SpotlightMath.gap(true, 2f, 12f, 20f),
                EPS);
        assertEquals(20f * 2, SpotlightMath.gap(false, 2f, 12f, 20f), EPS);
        assertEquals(11f, SpotlightMath.gap(true, 1f, Float.NaN, 20f), EPS);
        assertEquals(20f, SpotlightMath.gap(false, 1f, 12f, 20f), EPS);
    }

    @Test
    public void aModalSpotlightTakesTheHoleToo() {
        // A plain one lets the hole through and swallows the rest under a dim.
        assertEquals(SpotlightMath.ROUTE_PASS,
                SpotlightMath.route(false, true, true, false, false));
        assertEquals(SpotlightMath.ROUTE_SWALLOW,
                SpotlightMath.route(false, false, true, false, false));
        // A modal one swallows the hole, dim or not.
        assertEquals(SpotlightMath.ROUTE_SWALLOW,
                SpotlightMath.route(false, true, true, true, false));
        assertEquals(SpotlightMath.ROUTE_SWALLOW,
                SpotlightMath.route(false, false, false, true, false));
        // The callout is first for both.
        assertEquals(SpotlightMath.ROUTE_CALLOUT,
                SpotlightMath.route(true, false, true, true, true));
    }

    @Test
    public void anExemptRectangleLetsTheTouchThroughEvenWhenModal() {
        assertEquals(SpotlightMath.ROUTE_PASS,
                SpotlightMath.route(false, false, true, false, true));
        assertEquals(SpotlightMath.ROUTE_PASS,
                SpotlightMath.route(false, false, true, true, true));
        float[] rects = {10, 20, 50, 60, 100, 100, 120, 130, 7, 7, 8, 8};
        // Only the first two quadruples are in use: the third is stale scratch.
        assertTrue(SpotlightMath.inAny(rects, 8, 10, 20));
        assertTrue(SpotlightMath.inAny(rects, 8, 49.9f, 59.9f));
        assertTrue(SpotlightMath.inAny(rects, 8, 110, 120));
        assertEquals(false, SpotlightMath.inAny(rects, 8, 50, 60));
        assertEquals(false, SpotlightMath.inAny(rects, 8, 7.5f, 7.5f));
        assertEquals(false, SpotlightMath.inAny(rects, 0, 10, 20));
        assertTrue(SpotlightMath.sameRects(rects, rects.clone(), 12));
        float[] other = rects.clone();
        other[5] = 101;
        assertEquals(false, SpotlightMath.sameRects(rects, other, 8));
        assertTrue(SpotlightMath.sameRects(rects, other, 5));
    }
}
