package one.feathery.panel;

import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;

import java.util.ArrayList;
import java.util.List;

/** Port, token and the PC's local network addresses, stored when pairing over USB: after that
 * the panel opens by itself and talks to the PC over Wi-Fi. */
final class Settings {
    static final int DEFAULT_PORT = 47810;
    private static final String KEY_PORT = "port";
    private static final String KEY_TOKEN = "token";
    private static final String KEY_HOSTS = "hosts";
    private static final String KEY_PALETTE = "palette";
    private static final String KEY_TAB = "tab";

    private final SharedPreferences prefs;

    Settings(Context context) {
        prefs = context.getSharedPreferences("painel", Context.MODE_PRIVATE);
    }

    int port() {
        int p = prefs.getInt(KEY_PORT, DEFAULT_PORT);
        return validPort(p) ? p : DEFAULT_PORT;
    }

    String token() {
        return prefs.getString(KEY_TOKEN, "");
    }

    boolean hasToken() {
        return token().length() > 0;
    }

    /** The PC's local network IPs, in the order the PC sent them (empty = cable only). */
    List<String> hosts() {
        return parseHosts(prefs.getString(KEY_HOSTS, ""));
    }

    /** Accepts only IPv4 addresses as text ("10.0.0.7,10.0.0.2"); anything else is dropped. */
    static List<String> parseHosts(String csv) {
        List<String> out = new ArrayList<String>();
        if (csv == null) return out;
        for (String part : csv.split(",")) {
            String h = part.trim();
            if (isIpv4(h) && !out.contains(h)) out.add(h);
        }
        return out;
    }

    static boolean isIpv4(String s) {
        String[] parts = s.split("\\.", -1);
        if (parts.length != 4) return false;
        for (String p : parts) {
            if (p.length() == 0 || p.length() > 3) return false;
            for (int i = 0; i < p.length(); i++) {
                if (p.charAt(i) < '0' || p.charAt(i) > '9') return false;
            }
            if (Integer.parseInt(p) > 255) return false;
        }
        return true;
    }

    /** Stores the "port" and "token" extras from the intent, if valid. Returns whether anything
     * changed. */
    boolean saveFrom(Intent intent) {
        if (intent == null) return false;
        SharedPreferences.Editor e = prefs.edit();
        boolean changed = false;
        if (intent.hasExtra(KEY_PORT)) {
            int p = intent.getIntExtra(KEY_PORT, 0);
            if (validPort(p) && p != port()) {
                e.putInt(KEY_PORT, p);
                changed = true;
            }
        }
        String t = intent.getStringExtra(KEY_TOKEN);
        if (t != null && t.length() > 0 && !t.equals(token())) {
            e.putString(KEY_TOKEN, t);
            changed = true;
        }
        if (intent.hasExtra(KEY_HOSTS)) {
            String joined = join(parseHosts(intent.getStringExtra(KEY_HOSTS)));
            if (!joined.equals(prefs.getString(KEY_HOSTS, ""))) {
                e.putString(KEY_HOSTS, joined);
                changed = true;
            }
        }
        if (changed) e.apply();
        return changed;
    }

    /** Address found by the network scan (the PC changed IP): goes in front of the others. */
    void addHost(String ip) {
        if (!isIpv4(ip)) return;
        List<String> hosts = new java.util.ArrayList<String>(hosts());
        hosts.remove(ip);
        hosts.add(0, ip);
        prefs.edit().putString(KEY_HOSTS, join(hosts)).apply();
    }

    /** The PC's last palette, so the offline screen already opens themed. */
    Palette palette() {
        String saved = prefs.getString(KEY_PALETTE, null);
        if (saved == null) return Palette.DEFAULT;
        try {
            return Palette.fromJson(new org.json.JSONObject(saved));
        } catch (org.json.JSONException e) {
            return Palette.DEFAULT;
        }
    }

    void savePalette(Palette p) {
        prefs.edit().putString(KEY_PALETTE, p.toJson().toString()).apply();
    }

    int tab() {
        return prefs.getInt(KEY_TAB, 0);
    }

    void saveTab(int tab) {
        prefs.edit().putInt(KEY_TAB, tab).apply();
    }

    private static String join(List<String> hosts) {
        StringBuilder b = new StringBuilder();
        for (String h : hosts) {
            if (b.length() > 0) b.append(',');
            b.append(h);
        }
        return b.toString();
    }

    static boolean validPort(int p) {
        return p > 0 && p < 65536;
    }
}
