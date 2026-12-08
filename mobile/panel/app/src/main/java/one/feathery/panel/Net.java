package one.feathery.panel;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.os.Handler;
import android.os.Looper;
import android.util.LruCache;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.IOException;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** One-off requests from the screens (what comes from Link through the PC, admin actions and
 * images), made off the UI thread with the response delivered back on it. Live state stays in
 * the {@link Poller} long poll. */
final class Net {
    /** Response on the UI thread: a value or an error message (one of the two is null). */
    interface Done<T> {
        void done(T value, String error);
    }

    /** Responses that are lists ([...]) arrive wrapped in {"items": [...]}. */
    static final String ITEMS = "items";
    private static final int JSON_TIMEOUT_MS = 20000;
    private static final int SLOW_TIMEOUT_MS = 90000;
    private static final int MAX_IMAGE = 8 << 20;

    private final HttpTransport transport;
    private final String token;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService pool = Executors.newFixedThreadPool(2);
    /** One eighth of what Android gives the app (on a Fire 7, about 16 MB, so 2 MB of thumbnails). */
    private final LruCache<String, Bitmap> images = new LruCache<String, Bitmap>(
            (int) (Runtime.getRuntime().maxMemory() / 8)) {
        @Override
        protected int sizeOf(String key, Bitmap value) {
            return value.getByteCount();
        }
    };

    Net(HttpTransport transport, String token) {
        this.transport = transport;
        this.token = token;
    }

    void shutdown() {
        pool.shutdownNow();
    }

    /** JSON request; `slow` for anything that runs ffmpeg or touches the system. */
    void json(final String method, final String path, final JSONObject body, final boolean slow,
              final Done<JSONObject> done) {
        pool.execute(() -> {
            JSONObject value = null;
            String error = null;
            try {
                Response r = transport.execute(new Request(method, path, token,
                        body == null ? null : body.toString(),
                        slow ? SLOW_TIMEOUT_MS : JSON_TIMEOUT_MS));
                if (r.status >= 400) {
                    error = r.errorMessage("The PC refused (" + r.status + ").");
                } else {
                    value = parse(r.body);
                }
            } catch (IOException e) {
                error = "No response from the PC.";
            }
            deliver(done, value, error);
        });
    }

    void get(String path, Done<JSONObject> done) {
        json("GET", path, null, false, done);
    }

    void post(String path, JSONObject body, Done<JSONObject> done) {
        json("POST", path, body == null ? new JSONObject() : body, false, done);
    }

    static JSONObject parse(String body) {
        String t = body == null ? "" : body.trim();
        try {
            if (t.isEmpty()) return new JSONObject();
            if (t.startsWith("[")) return new JSONObject().put(ITEMS, new JSONArray(t));
            return new JSONObject(t);
        } catch (Exception e) {
            return new JSONObject();
        }
    }

    /** Image downscaled to fit `maxPx` (on its longer side), cached in memory. */
    void image(final String path, final int maxPx, final Done<Bitmap> done) {
        final String key = maxPx + "|" + path;
        Bitmap hit = images.get(key);
        if (hit != null) {
            done.done(hit, null);
            return;
        }
        pool.execute(() -> {
            Bitmap value = null;
            String error = null;
            try {
                HttpTransport.Fetched f = transport.fetch(
                        new Request("GET", path, token, null, SLOW_TIMEOUT_MS), "image/*", MAX_IMAGE);
                if (f.status >= 400 || f.data == null) {
                    error = "No image.";
                } else {
                    value = decode(f.data, maxPx);
                    if (value == null) error = "Unreadable image.";
                    else images.put(key, value);
                }
            } catch (IOException e) {
                error = "No response from the PC.";
            }
            deliver(done, value, error);
        });
    }

    static int sampleSize(int width, int height, int maxPx) {
        int sample = 1;
        while (Math.max(width, height) / (sample * 2) >= maxPx) sample *= 2;
        return sample;
    }

    private static Bitmap decode(byte[] data, int maxPx) {
        BitmapFactory.Options bounds = new BitmapFactory.Options();
        bounds.inJustDecodeBounds = true;
        BitmapFactory.decodeByteArray(data, 0, data.length, bounds);
        if (bounds.outWidth <= 0) return null;
        BitmapFactory.Options opts = new BitmapFactory.Options();
        opts.inSampleSize = sampleSize(bounds.outWidth, bounds.outHeight, maxPx);
        return BitmapFactory.decodeByteArray(data, 0, data.length, opts);
    }

    /** URL and headers for the video player, which opens the connection itself. */
    void media(final String path, final Done<String> done) {
        pool.execute(() -> {
            String url = null;
            String error = null;
            try {
                url = transport.baseUrl() + path;
            } catch (IOException e) {
                error = "No response from the PC.";
            }
            deliver(done, url, error);
        });
    }

    Map<String, String> authHeaders() {
        Map<String, String> h = new HashMap<String, String>();
        h.put("Authorization", "Bearer " + token);
        return h;
    }

    private <T> void deliver(final Done<T> done, final T value, final String error) {
        main.post(() -> done.done(value, error));
    }
}
