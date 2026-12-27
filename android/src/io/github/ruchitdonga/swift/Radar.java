package io.github.ruchitdonga.swift;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.os.SystemClock;
import android.view.View;

/** Rings that go out while we look for PCs. */
final class Radar extends View {
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final int color;
    private final float dp;

    Radar(Context c) {
        super(c);
        color = c.getColor(R.color.accent);
        dp = getResources().getDisplayMetrics().density;
        paint.setStrokeWidth(1.5f * dp);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }

    @Override
    protected void onDraw(Canvas c) {
        float x = getWidth() / 2f, y = getHeight() - 14 * dp, max = getHeight() - 20 * dp;
        // Switched off in the phone's settings: rings that stand still.
        boolean moves = ValueAnimator.areAnimatorsEnabled();
        float t = moves ? SystemClock.uptimeMillis() % 3000 / 3000f : 0.3f;
        paint.setStyle(Paint.Style.STROKE);
        for (int i = 0; i < 3; i++) {
            float f = (t + i / 3f) % 1;
            paint.setColor(color);
            paint.setAlpha((int) (200 * (1 - f) * Math.min(1, f * 6)));
            float r = 12 * dp + f * max;
            c.drawArc(x - r, y - r, x + r, y + r, 180, 180, false, paint);
        }
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(color);
        c.drawCircle(x, y, 6 * dp, paint);
        if (moves) postInvalidateOnAnimation();
    }
}
