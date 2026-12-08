package one.feathery.panel;

import org.json.JSONObject;

/** The PC theme colors (Material 3), in Android ARGB format. */
final class Palette extends Value {
    final boolean dark;
    final int primary;
    final int onPrimary;
    final int primaryContainer;
    final int onPrimaryContainer;
    final int surface;
    final int surfaceContainer;
    final int surfaceContainerHigh;
    final int onSurface;
    final int onSurfaceVariant;
    final int outline;
    final int error;
    /** Derived (not sent in the state): danger button background, its text and the lightest
     * surface. */
    final int errorContainer;
    final int onErrorContainer;
    final int surfaceContainerHighest;

    /** Neutral dark, used until the first state arrives. */
    static final Palette DEFAULT = new Palette(true, 0xFFBDC5EB, 0xFF272F4D, 0xFF3D4565,
            0xFFDCE1FF, 0xFF131315, 0xFF1F1F22, 0xFF2A2A2C, 0xFFE4E2E5, 0xFFC6C6CE, 0xFF909098,
            0xFFFFB4AB);

    private Palette(boolean dark, int primary, int onPrimary, int primaryContainer,
                    int onPrimaryContainer, int surface, int surfaceContainer,
                    int surfaceContainerHigh, int onSurface, int onSurfaceVariant, int outline,
                    int error) {
        this.dark = dark;
        this.primary = primary;
        this.onPrimary = onPrimary;
        this.primaryContainer = primaryContainer;
        this.onPrimaryContainer = onPrimaryContainer;
        this.surface = surface;
        this.surfaceContainer = surfaceContainer;
        this.surfaceContainerHigh = surfaceContainerHigh;
        this.onSurface = onSurface;
        this.onSurfaceVariant = onSurfaceVariant;
        this.outline = outline;
        this.error = error;
        errorContainer = blend(surfaceContainerHigh, error, 0.3f);
        onErrorContainer = blend(error, onSurface, 0.5f);
        surfaceContainerHighest = blend(surfaceContainerHigh, onSurface, 0.08f);
    }

    @Override
    Object[] fields() {
        return new Object[]{dark, primary, onPrimary, primaryContainer, onPrimaryContainer,
                surface, surfaceContainer, surfaceContainerHigh, onSurface, onSurfaceVariant,
                outline, error};
    }

    /** Missing or invalid fields fall back to the default; never crashes the panel. */
    static Palette fromJson(JSONObject o) {
        if (o == null) return DEFAULT;
        Palette d = DEFAULT;
        int primaryContainer = hex(Js.str(o, "primaryContainer"), d.primaryContainer);
        return new Palette(
                !"light".equals(Js.str(o, "mode")),
                hex(Js.str(o, "primary"), d.primary),
                hex(Js.str(o, "onPrimary"), d.onPrimary),
                primaryContainer,
                hex(Js.str(o, "onPrimaryContainer"), onColor(primaryContainer)),
                hex(Js.str(o, "surface"), d.surface),
                hex(Js.str(o, "surfaceContainer"), d.surfaceContainer),
                hex(Js.str(o, "surfaceContainerHigh"), d.surfaceContainerHigh),
                hex(Js.str(o, "onSurface"), d.onSurface),
                hex(Js.str(o, "onSurfaceVariant"), d.onSurfaceVariant),
                hex(Js.str(o, "outline"), d.outline),
                hex(Js.str(o, "error"), d.error));
    }

    /** Same format as the state, to store the last palette on the tablet. */
    JSONObject toJson() {
        JSONObject o = new JSONObject();
        try {
            o.put("mode", dark ? "dark" : "light");
            o.put("primary", hex(primary));
            o.put("onPrimary", hex(onPrimary));
            o.put("primaryContainer", hex(primaryContainer));
            o.put("onPrimaryContainer", hex(onPrimaryContainer));
            o.put("surface", hex(surface));
            o.put("surfaceContainer", hex(surfaceContainer));
            o.put("surfaceContainerHigh", hex(surfaceContainerHigh));
            o.put("onSurface", hex(onSurface));
            o.put("onSurfaceVariant", hex(onSurfaceVariant));
            o.put("outline", hex(outline));
            o.put("error", hex(error));
        } catch (org.json.JSONException e) {
            throw new IllegalStateException(e);
        }
        return o;
    }

    static String hex(int argb) {
        return String.format("#%08x", argb);
    }

    /** Accepts #rgb, #rrggbb and #aarrggbb. */
    static int hex(String s, int fallback) {
        if (s == null || s.length() < 2 || s.charAt(0) != '#') return fallback;
        String h = s.substring(1);
        try {
            if (h.length() == 3) {
                StringBuilder b = new StringBuilder();
                for (int i = 0; i < 3; i++) b.append(h.charAt(i)).append(h.charAt(i));
                h = b.toString();
            }
            if (h.length() == 6) return 0xFF000000 | (int) Long.parseLong(h, 16);
            if (h.length() == 8) return (int) Long.parseLong(h, 16);
        } catch (NumberFormatException e) {
            // falls through to the fallback below
        }
        return fallback;
    }

    /** Black or white, whichever contrasts more with the background. */
    static int onColor(int bg) {
        double r = ((bg >> 16) & 0xFF) / 255.0;
        double g = ((bg >> 8) & 0xFF) / 255.0;
        double b = (bg & 0xFF) / 255.0;
        double luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        return luminance > 0.5 ? 0xFF000000 : 0xFFFFFFFF;
    }

    /** Blends a into b: t = 0 gives a, t = 1 gives b. The result is opaque. */
    static int blend(int a, int b, float t) {
        int r = Math.round(((a >> 16) & 0xFF) * (1 - t) + ((b >> 16) & 0xFF) * t);
        int g = Math.round(((a >> 8) & 0xFF) * (1 - t) + ((b >> 8) & 0xFF) * t);
        int bl = Math.round((a & 0xFF) * (1 - t) + (b & 0xFF) * t);
        return 0xFF000000 | (r << 16) | (g << 8) | bl;
    }

    static int withAlpha(int color, float alpha) {
        return (Math.round(alpha * 255) << 24) | (color & 0x00FFFFFF);
    }
}
