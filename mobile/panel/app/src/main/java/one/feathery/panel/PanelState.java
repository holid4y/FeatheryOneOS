package one.feathery.panel;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** PC state as featheryd returns it from GET /v1/state. Immutable. */
final class PanelState {
    final long version;
    final Palette palette;
    final Pc pc;
    final String game;
    final Media media;
    final Boolean micMuted;
    final boolean replayActive;
    final List<VolumeApp> volume;
    final List<Slot> soundboard;
    final List<Notice> notifications;

    private PanelState(long version, Palette palette, Pc pc, String game, Media media,
                       Boolean micMuted, boolean replayActive, List<VolumeApp> volume,
                       List<Slot> soundboard, List<Notice> notifications) {
        this.version = version;
        this.palette = palette;
        this.pc = pc;
        this.game = game;
        this.media = media;
        this.micMuted = micMuted;
        this.replayActive = replayActive;
        this.volume = volume;
        this.soundboard = soundboard;
        this.notifications = notifications;
    }

    /** Only the version is required; anything else missing becomes null or an empty list. */
    static PanelState parse(String text) throws JSONException {
        JSONObject o = new JSONObject(text);
        long version = o.getLong("version");
        JSONObject game = o.optJSONObject("game");
        JSONObject mic = o.optJSONObject("mic");
        JSONObject replay = o.optJSONObject("replay");
        return new PanelState(
                version,
                Palette.fromJson(o.optJSONObject("palette")),
                Pc.from(o.optJSONObject("pc")),
                Js.str(game, "name"),
                Media.from(o.optJSONObject("media")),
                mic == null || mic.isNull("muted") ? null : Boolean.valueOf(mic.optBoolean("muted")),
                Js.bool(replay, "active", false),
                VolumeApp.list(o.optJSONArray("volume")),
                Slot.list(o.optJSONArray("soundboard")),
                Notice.list(o.optJSONArray("notifications")));
    }

    static final class Pc extends Value {
        final Double cpu;
        final Double ramUsed;
        final Double ramTotal;
        final Double gpu;
        final Double gpuTemp;
        final Double cpuTemp;
        final Double uptime;

        private Pc(JSONObject o) {
            cpu = Js.dbl(o, "cpu");
            ramUsed = Js.dbl(o, "ramUsed");
            ramTotal = Js.dbl(o, "ramTotal");
            gpu = Js.dbl(o, "gpu");
            gpuTemp = Js.dbl(o, "gpuTemp");
            cpuTemp = Js.dbl(o, "cpuTemp");
            uptime = Js.dbl(o, "uptime");
        }

        static Pc from(JSONObject o) {
            return o == null ? null : new Pc(o);
        }

        @Override
        Object[] fields() {
            return new Object[]{cpu, ramUsed, ramTotal, gpu, gpuTemp, cpuTemp, uptime};
        }
    }

    static final class Media extends Value {
        final String player;
        final String title;
        final String artist;
        final String status;
        final Double position;
        final Double length;
        final boolean canNext;
        final boolean canPrevious;
        /** Cover art key (changes with the track); the image comes from {@link #artPath()}. */
        final String art;

        private Media(JSONObject o) {
            player = Js.str(o, "player");
            title = Js.str(o, "title");
            artist = Js.str(o, "artist");
            status = Js.str(o, "status");
            position = Js.dbl(o, "position");
            length = Js.dbl(o, "length");
            canNext = Js.bool(o, "canNext", false);
            canPrevious = Js.bool(o, "canPrevious", false);
            art = Js.str(o, "art");
        }

        String artPath() {
            return art == null ? null : "/v1/media/art?k=" + art;
        }

        static Media from(JSONObject o) {
            return o == null ? null : new Media(o);
        }

        boolean isPlaying() {
            return "playing".equalsIgnoreCase(status);
        }

        @Override
        Object[] fields() {
            return new Object[]{player, title, artist, status, position, length, canNext,
                    canPrevious, art};
        }
    }

    static final class VolumeApp extends Value {
        final String id;
        final String name;
        final int volume;
        final boolean muted;

        private VolumeApp(String id, JSONObject o) {
            this.id = id;
            String n = Js.str(o, "name");
            name = n == null || n.isEmpty() ? id : n;
            volume = Math.max(0, Math.min(150, (int) Math.round(Js.dbl(o, "volume") == null
                    ? 0 : Js.dbl(o, "volume"))));
            muted = Js.bool(o, "muted", false);
        }

        static List<VolumeApp> list(JSONArray a) {
            List<VolumeApp> out = new ArrayList<>();
            if (a == null) return Collections.unmodifiableList(out);
            for (int i = 0; i < a.length(); i++) {
                JSONObject o = a.optJSONObject(i);
                String id = Js.str(o, "id");
                if (id != null) out.add(new VolumeApp(id, o));
            }
            return Collections.unmodifiableList(out);
        }

        @Override
        Object[] fields() {
            return new Object[]{id, name, volume, muted};
        }
    }

    static final class Slot extends Value {
        final String slot;
        final String label;

        private Slot(String slot, JSONObject o) {
            this.slot = slot;
            String l = Js.str(o, "label");
            label = l == null || l.isEmpty() ? slot : l;
        }

        static List<Slot> list(JSONArray a) {
            List<Slot> out = new ArrayList<>();
            if (a == null) return Collections.unmodifiableList(out);
            for (int i = 0; i < a.length(); i++) {
                JSONObject o = a.optJSONObject(i);
                String slot = Js.str(o, "slot");
                if (slot != null) out.add(new Slot(slot, o));
            }
            return Collections.unmodifiableList(out);
        }

        @Override
        Object[] fields() {
            return new Object[]{slot, label};
        }
    }

    static final class Notice extends Value {
        final long id;
        final String app;
        final String summary;
        final String body;
        /** Seconds since the Unix epoch. */
        final long time;

        private Notice(JSONObject o) {
            id = Js.lng(o, "id", 0);
            app = Js.str(o, "app");
            summary = Js.str(o, "summary");
            body = Js.str(o, "body");
            time = Js.lng(o, "time", 0);
        }

        static List<Notice> list(JSONArray a) {
            List<Notice> out = new ArrayList<>();
            if (a == null) return Collections.unmodifiableList(out);
            for (int i = 0; i < a.length(); i++) {
                JSONObject o = a.optJSONObject(i);
                if (o != null) out.add(new Notice(o));
            }
            return Collections.unmodifiableList(out);
        }

        @Override
        Object[] fields() {
            return new Object[]{id, app, summary, body, time};
        }
    }
}
