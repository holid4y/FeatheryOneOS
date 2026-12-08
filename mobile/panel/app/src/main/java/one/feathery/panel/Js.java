package one.feathery.panel;

import org.json.JSONObject;

/** Lenient JSON reading: a missing or null field becomes null, never the string "null". */
final class Js {
    private Js() {
    }

    static String str(JSONObject o, String key) {
        if (o == null || o.isNull(key)) return null;
        return o.optString(key, null);
    }

    static Double dbl(JSONObject o, String key) {
        if (o == null || o.isNull(key)) return null;
        double v = o.optDouble(key, Double.NaN);
        return Double.isNaN(v) || Double.isInfinite(v) ? null : Double.valueOf(v);
    }

    static boolean bool(JSONObject o, String key, boolean fallback) {
        if (o == null || o.isNull(key)) return fallback;
        return o.optBoolean(key, fallback);
    }

    static long lng(JSONObject o, String key, long fallback) {
        if (o == null || o.isNull(key)) return fallback;
        return o.optLong(key, fallback);
    }

    /** Object built from key, value pairs: obj("volume", 50, "muted", true). */
    static JSONObject obj(Object... pairs) {
        JSONObject o = new JSONObject();
        try {
            for (int i = 0; i + 1 < pairs.length; i += 2) o.put((String) pairs[i], pairs[i + 1]);
        } catch (org.json.JSONException e) {
            throw new IllegalArgumentException(e);
        }
        return o;
    }
}
