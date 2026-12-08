package one.feathery.panel;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.StateListDrawable;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.SeekBar;
import android.widget.TextView;

/** Drawing helpers: dp, fonts (Rubik and the Caelestia icons), text, cards and buttons with
 * touch and focus states, all using the PC palette colors. */
final class Ui {
    static final float DISABLED_ALPHA = 0.38f;

    private static Typeface regular;
    private static Typeface medium;
    private static Typeface icons;
    private static Typeface iconsFill;

    private final float density;
    final Palette p;

    Ui(Context context, Palette palette) {
        density = context.getResources().getDisplayMetrics().density;
        p = palette;
        loadFonts(context);
    }

    private static synchronized void loadFonts(Context c) {
        if (regular != null) return;
        try {
            regular = Typeface.createFromAsset(c.getAssets(), "fonts/rubik-regular.ttf");
            medium = Typeface.createFromAsset(c.getAssets(), "fonts/rubik-medium.ttf");
            icons = Typeface.createFromAsset(c.getAssets(), "fonts/icons.ttf");
            iconsFill = Typeface.createFromAsset(c.getAssets(), "fonts/icons-fill.ttf");
        } catch (RuntimeException e) {
            // No assets (tests): use the system fonts.
            regular = Typeface.DEFAULT;
            medium = Typeface.DEFAULT_BOLD;
            icons = Typeface.DEFAULT;
            iconsFill = Typeface.DEFAULT;
        }
    }

    int dp(float v) {
        return Math.round(v * density);
    }

    TextView text(Context c, float sp, int color, boolean bold) {
        TextView t = new TextView(c);
        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        t.setTextColor(color);
        t.setTypeface(bold ? medium : regular);
        t.setIncludeFontPadding(false);
        return t;
    }

    TextView ellipsized(Context c, float sp, int color, boolean bold, int maxLines) {
        TextView t = text(c, sp, color, bold);
        t.setMaxLines(maxLines);
        t.setEllipsize(TextUtils.TruncateAt.END);
        return t;
    }

    TextView label(Context c, CharSequence s, float sp, int color, boolean bold) {
        TextView t = ellipsized(c, sp, color, bold, 1);
        t.setText(s);
        return t;
    }

    /** Material Symbols icon (a code from {@link Icons}). */
    TextView icon(Context c, String code, float sizeDp, int color, boolean filled) {
        TextView t = new TextView(c);
        t.setTypeface(filled ? iconsFill : icons);
        t.setTextSize(TypedValue.COMPLEX_UNIT_PX, dp(sizeDp));
        t.setTextColor(color);
        t.setIncludeFontPadding(false);
        t.setGravity(Gravity.CENTER);
        t.setText(code);
        return t;
    }

    static void setIcon(TextView t, String code, boolean filled) {
        t.setTypeface(filled ? iconsFill : icons);
        t.setText(code);
    }

    GradientDrawable rect(int fill, float radiusDp) {
        GradientDrawable d = new GradientDrawable();
        d.setColor(fill);
        d.setCornerRadius(dp(radiusDp));
        return d;
    }

    /** Button background: normal color, lighter when pressed, primary-color outline on focus. */
    Drawable button(int fill, float radiusDp) {
        StateListDrawable s = new StateListDrawable();
        s.addState(new int[]{android.R.attr.state_pressed},
                rect(Palette.blend(fill, p.onSurface, 0.22f), radiusDp));
        GradientDrawable focused = rect(fill, radiusDp);
        focused.setStroke(dp(3), p.primary);
        s.addState(new int[]{android.R.attr.state_focused}, focused);
        s.addState(new int[]{}, rect(fill, radiusDp));
        return s;
    }

    /** Centered text that behaves like a button. */
    TextView textButton(Context c, CharSequence label, int fill, int textColor, float sp) {
        TextView t = ellipsized(c, sp, textColor, true, 2);
        t.setGravity(Gravity.CENTER);
        t.setText(label);
        t.setPadding(dp(16), dp(4), dp(16), dp(4));
        t.setMinHeight(dp(48));
        makeButton(t, fill);
        return t;
    }

    void makeButton(View v, int fill) {
        makeButton(v, fill, 16);
    }

    void makeButton(View v, int fill, float radiusDp) {
        v.setBackground(button(fill, radiusDp));
        v.setClickable(true);
        v.setFocusable(true);
    }

    /** Large panel button: icon on top, label below. */
    LinearLayout tile(Context c, String icon, CharSequence label, int fill, int fg) {
        LinearLayout box = new LinearLayout(c);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setGravity(Gravity.CENTER);
        box.setPadding(dp(8), dp(10), dp(8), dp(10));
        box.addView(icon(c, icon, 30, fg, true));
        TextView t = ellipsized(c, 14, fg, true, 2);
        t.setGravity(Gravity.CENTER);
        t.setText(label);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, -2);
        lp.topMargin = dp(6);
        box.addView(t, lp);
        makeButton(box, fill, 20);
        return box;
    }

    /** Icon-only round button. */
    TextView iconButton(Context c, String icon, float sizeDp, int fill, int fg) {
        TextView t = icon(c, icon, sizeDp * 0.5f, fg, true);
        makeButton(t, fill, sizeDp / 2);
        return t;
    }

    /** Card: a column with a surfaceContainer background and 20 dp corners. */
    LinearLayout card(Context c) {
        LinearLayout box = new LinearLayout(c);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setBackground(rect(p.surfaceContainer, 20));
        box.setPadding(dp(16), dp(14), dp(16), dp(14));
        return box;
    }

    TextView sectionTitle(Context c, CharSequence s) {
        TextView t = label(c, s, 14, p.primary, true);
        t.setPadding(0, 0, 0, dp(10));
        return t;
    }

    /** Selectable pill (game tabs, file roots, sound output). */
    TextView chip(Context c, CharSequence s, boolean selected) {
        TextView t = label(c, s, 15, selected ? p.onPrimary : p.onSurface, true);
        t.setGravity(Gravity.CENTER);
        t.setPadding(dp(16), 0, dp(16), 0);
        t.setMinHeight(dp(44));
        makeButton(t, selected ? p.primary : p.surfaceContainerHigh, 22);
        return t;
    }

    SeekBar slider(Context c, int max) {
        SeekBar s = new SeekBar(c);
        s.setMax(max);
        s.setProgressTintList(ColorStateList.valueOf(p.primary));
        s.setProgressBackgroundTintList(ColorStateList.valueOf(p.outline));
        s.setThumbTintList(ColorStateList.valueOf(p.primary));
        s.setPadding(dp(14), dp(12), dp(14), dp(12));
        return s;
    }

    ScrollView scroller(Context c) {
        ScrollView s = new ScrollView(c);
        s.setOverScrollMode(View.OVER_SCROLL_NEVER);
        s.setVerticalScrollBarEnabled(false);
        s.setFillViewport(true);
        return s;
    }

    static LinearLayout row(Context c) {
        LinearLayout r = new LinearLayout(c);
        r.setOrientation(LinearLayout.HORIZONTAL);
        r.setGravity(Gravity.CENTER_VERTICAL);
        return r;
    }

    static LinearLayout column(Context c) {
        LinearLayout r = new LinearLayout(c);
        r.setOrientation(LinearLayout.VERTICAL);
        return r;
    }

    /** Row LayoutParams with weight and right margin (simple grids). */
    LinearLayout.LayoutParams weighted(float weight, int heightDp, int gapDp) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0,
                heightDp < 0 ? heightDp : dp(heightDp), weight);
        lp.rightMargin = dp(gapDp);
        return lp;
    }

    /** Takes the rest of the column, with space above. */
    LinearLayout.LayoutParams weightedBelow(int gapDp) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, 0, 1);
        lp.topMargin = dp(gapDp);
        return lp;
    }

    LinearLayout.LayoutParams below(int gapDp) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, -2);
        lp.topMargin = dp(gapDp);
        return lp;
    }

    static void setLook(View v, boolean enabled) {
        v.setEnabled(enabled);
        v.setAlpha(enabled ? 1f : DISABLED_ALPHA);
    }
}
