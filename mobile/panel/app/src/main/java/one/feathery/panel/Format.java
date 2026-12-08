package one.feathery.panel;

import java.util.Locale;

/** Text for numbers and times. No Android dependency. */
final class Format {
    private static final Locale LOCALE = Locale.US;
    static final String NONE = "—";

    private Format() {
    }

    /** 61.2 -> "1:01"; 3725 -> "1:02:05"; null or negative -> "—". */
    static String clock(Double seconds) {
        if (seconds == null || seconds < 0) return NONE;
        long s = (long) Math.floor(seconds);
        long h = s / 3600;
        long m = (s % 3600) / 60;
        long sec = s % 60;
        if (h > 0) return String.format(LOCALE, "%d:%02d:%02d", h, m, sec);
        return String.format(LOCALE, "%d:%02d", m, sec);
    }

    /** "3 d 4 h", "2 h 15 min", "40 min". */
    static String duration(Double seconds) {
        if (seconds == null || seconds < 0) return NONE;
        long s = seconds.longValue();
        long d = s / 86400;
        long h = (s % 86400) / 3600;
        long m = (s % 3600) / 60;
        if (d > 0) return d + " d " + h + " h";
        if (h > 0) return h + " h " + m + " min";
        return m + " min";
    }

    /** File size: "512 KB", "1.4 GB". */
    static String size(long bytes) {
        if (bytes < 1024) return bytes + " B";
        String[] units = {"KB", "MB", "GB", "TB"};
        double v = bytes / 1024.0;
        int i = 0;
        while (v >= 1024 && i < units.length - 1) {
            v /= 1024;
            i++;
        }
        return String.format(LOCALE, v < 10 ? "%.1f %s" : "%.0f %s", v, units[i]);
    }

    static String percent(Double value) {
        return value == null ? NONE : Math.round(value) + "%";
    }

    static String degrees(Double value) {
        return value == null ? NONE : Math.round(value) + "°";
    }

    /** GB with one decimal place: 6.1 -> "6.1". */
    static String gigabytes(Double value) {
        return value == null ? NONE : String.format(LOCALE, "%.1f", value);
    }

    /** Fraction 0..1 of used over total; 0 when data is missing. */
    static float fraction(Double used, Double total) {
        if (used == null || total == null || total <= 0) return 0f;
        return (float) Math.max(0, Math.min(1, used / total));
    }

    /** "now", "5 min ago", "2 h ago", "3 d ago"; a time in the future counts as now. */
    static String ago(long epochSeconds, long nowSeconds) {
        if (epochSeconds <= 0) return "";
        long d = nowSeconds - epochSeconds;
        if (d < 60) return "now";
        if (d < 3600) return (d / 60) + " min ago";
        if (d < 86400) return (d / 3600) + " h ago";
        return (d / 86400) + " d ago";
    }
}
