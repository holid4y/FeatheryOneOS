package one.feathery.panel;

import android.graphics.Bitmap;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.List;

/** Audio: the current track up front (large cover art), the sound output, the master volume, the
 * volume of each app and the soundboard. */
final class AudioScreen extends Screen {
    private final ImageView art;
    private final TextView artIcon;
    private final TextView title;
    private final TextView artist;
    private final TextView time;
    private final TextView play;
    private final LinearLayout outputs;
    private final SeekBar master;
    private final LinearLayout apps;
    private final LinearLayout sounds;
    private String artPath;
    private List<PanelState.VolumeApp> boundApps;
    private List<PanelState.Slot> boundSlots;
    private PanelState.Media media;
    private long boundAt;

    AudioScreen(MainActivity app, Ui ui) {
        super(app, ui);
        LinearLayout root = Ui.row(app);
        root.setGravity(0);
        root.setPadding(ui.dp(16), ui.dp(16), ui.dp(16), ui.dp(16));

        LinearLayout now = ui.card(app);
        now.setGravity(Gravity.CENTER_HORIZONTAL);
        FrameLayout cover = new FrameLayout(app);
        cover.setBackground(ui.rect(ui.p.surfaceContainerHigh, 20));
        cover.setClipToOutline(true);
        artIcon = ui.icon(app, Icons.MUSIC_NOTE, 72, ui.p.onSurfaceVariant, true);
        cover.addView(artIcon, new FrameLayout.LayoutParams(-1, -1));
        art = new ImageView(app);
        art.setScaleType(ImageView.ScaleType.CENTER_CROP);
        cover.addView(art, new FrameLayout.LayoutParams(-1, -1));
        now.addView(cover, new LinearLayout.LayoutParams(ui.dp(220), ui.dp(220)));
        title = ui.ellipsized(app, 20, ui.p.onSurface, true, 2);
        title.setGravity(Gravity.CENTER);
        artist = ui.label(app, "", 15, ui.p.onSurfaceVariant, false);
        time = ui.label(app, "", 13, ui.p.onSurfaceVariant, false);
        artist.setGravity(Gravity.CENTER);
        time.setGravity(Gravity.CENTER);
        now.addView(title, ui.below(14));
        now.addView(artist, ui.below(6));
        now.addView(time, ui.below(6));
        LinearLayout controls = Ui.row(app);
        controls.setGravity(Gravity.CENTER);
        controls.addView(control(Icons.SKIP_PREVIOUS, Api.PREVIOUS, false), square(64));
        play = control(Icons.PLAY_ARROW, Api.PLAY_PAUSE, true);
        controls.addView(play, square(72));
        controls.addView(control(Icons.SKIP_NEXT, Api.NEXT, false), square(64));
        now.addView(controls, ui.below(12));
        root.addView(now, new LinearLayout.LayoutParams(ui.dp(300), -1));

        LinearLayout right = Ui.column(app);
        right.setPadding(ui.dp(16), 0, 0, 0);
        LinearLayout out = ui.card(app);
        out.addView(ui.sectionTitle(app, "Sound output"));
        outputs = Ui.row(app);
        HorizontalScrollView outScroll = new HorizontalScrollView(app);
        outScroll.setHorizontalScrollBarEnabled(false);
        outScroll.addView(outputs);
        out.addView(outScroll);
        LinearLayout masterRow = Ui.row(app);
        masterRow.addView(ui.icon(app, Icons.VOLUME_UP, 24, ui.p.onSurfaceVariant, false));
        master = ui.slider(app, 100);
        master.setOnSeekBarChangeListener(new Release(v -> setMaster(v)));
        masterRow.addView(master, new LinearLayout.LayoutParams(0, -2, 1));
        out.addView(masterRow, ui.below(8));
        right.addView(out, new LinearLayout.LayoutParams(-1, -2));

        LinearLayout lower = Ui.row(app);
        lower.setGravity(0);
        LinearLayout appsCard = ui.card(app);
        appsCard.addView(ui.sectionTitle(app, "Volume per app"));
        apps = Ui.column(app);
        android.widget.ScrollView appsScroll = ui.scroller(app);
        appsScroll.addView(apps);
        appsCard.addView(appsScroll, new LinearLayout.LayoutParams(-1, 0, 1));
        lower.addView(appsCard, ui.weighted(1, -1, 12));
        LinearLayout soundCard = ui.card(app);
        LinearLayout soundHead = Ui.row(app);
        TextView soundTitle = ui.sectionTitle(app, "Soundboard");
        soundHead.addView(soundTitle, new LinearLayout.LayoutParams(0, -2, 1));
        TextView stop = ui.iconButton(app, Icons.STOP, 40, ui.p.surfaceContainerHigh, ui.p.onSurface);
        stop.setOnClickListener(v -> app.send(app.api().soundboardStop()));
        soundHead.addView(stop, new LinearLayout.LayoutParams(ui.dp(40), ui.dp(40)));
        soundCard.addView(soundHead);
        sounds = Ui.column(app);
        android.widget.ScrollView soundScroll = ui.scroller(app);
        soundScroll.addView(sounds);
        soundCard.addView(soundScroll, new LinearLayout.LayoutParams(-1, 0, 1));
        lower.addView(soundCard, ui.weighted(1, -1, 0));
        right.addView(lower, ui.weightedBelow(12));
        root.addView(right, new LinearLayout.LayoutParams(0, -1, 1));
        addView(root, new FrameLayout.LayoutParams(-1, -1));
    }

    private TextView control(String icon, String action, boolean primary) {
        TextView b = ui.iconButton(app, icon, primary ? 72 : 64,
                primary ? ui.p.primary : ui.p.surfaceContainerHigh,
                primary ? ui.p.onPrimary : ui.p.onSurface);
        b.setOnClickListener(v -> app.send(app.api().media(action)));
        return b;
    }

    private LinearLayout.LayoutParams square(int dp) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(ui.dp(dp), ui.dp(dp));
        lp.leftMargin = ui.dp(6);
        lp.rightMargin = ui.dp(6);
        return lp;
    }

    @Override
    void shown() {
        loadOutputs();
    }

    private void loadOutputs() {
        net().get("/v1/link/audio", (o, error) -> {
            if (o == null) return;
            bindOutputs(o);
        });
    }

    private void bindOutputs(JSONObject o) {
        outputs.removeAllViews();
        JSONArray list = o.optJSONArray("outputs");
        for (int i = 0; list != null && i < list.length(); i++) {
            final JSONObject sink = list.optJSONObject(i);
            if (sink == null) continue;
            TextView chip = ui.chip(app, sink.optString("description", sink.optString("name")),
                    sink.optBoolean("default"));
            chip.setOnClickListener(v -> {
                JSONObject body = Js.obj("name", sink.optString("name"));
                net().post("/v1/link/audio/output", body, (r, e) -> {
                    if (r != null) bindOutputs(r);
                    else app.toast(e);
                });
            });
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, ui.dp(44));
            lp.rightMargin = ui.dp(8);
            outputs.addView(chip, lp);
        }
        if (!master.isPressed()) master.setProgress(o.optInt("volume", 0));
    }

    private void setMaster(int volume) {
        net().post("/v1/link/audio/volume", Js.obj("volume", volume), (r, e) -> {
            if (r == null) app.toast(e);
        });
    }

    @Override
    void bind(PanelState s) {
        media = s.media;
        boundAt = android.os.SystemClock.elapsedRealtime();
        boolean has = media != null;
        title.setText(has && media.title != null ? media.title : has ? "Untitled" : "Nothing playing");
        artist.setText(has ? (media.artist != null ? media.artist : media.player) : "");
        Ui.setIcon(play, has && media.isPlaying() ? Icons.PAUSE : Icons.PLAY_ARROW, true);
        loadArt(has ? media.artPath() : null);
        tick(boundAt);
        if (!s.volume.equals(boundApps)) {
            boundApps = s.volume;
            bindApps();
        }
        if (!s.soundboard.equals(boundSlots)) {
            boundSlots = s.soundboard;
            bindSounds();
        }
    }

    @Override
    void tick(long now) {
        if (media == null || media.length == null) {
            time.setText("");
            return;
        }
        double pos = media.position == null ? 0
                : media.position + (media.isPlaying() ? (now - boundAt) / 1000.0 : 0);
        time.setText(Format.clock(Math.min(pos, media.length)) + " / " + Format.clock(media.length));
    }

    private void loadArt(final String path) {
        if (path == null ? artPath == null : path.equals(artPath)) return;
        artPath = path;
        art.setImageDrawable(null);
        artIcon.setVisibility(View.VISIBLE);
        if (path == null) return;
        net().image(path, ui.dp(220), (Bitmap b, String e) -> {
            if (b == null || !path.equals(artPath)) return;
            art.setImageBitmap(b);
            artIcon.setVisibility(View.INVISIBLE);
        });
    }

    private void bindApps() {
        apps.removeAllViews();
        if (boundApps.isEmpty()) {
            apps.addView(ui.label(app, "No apps playing sound", 15, ui.p.onSurfaceVariant, false));
            return;
        }
        for (final PanelState.VolumeApp a : boundApps) {
            LinearLayout row = Ui.row(app);
            TextView mute = ui.iconButton(app, a.muted ? Icons.VOLUME_OFF : Icons.VOLUME_UP, 40,
                    a.muted ? ui.p.error : ui.p.surfaceContainerHigh,
                    a.muted ? Palette.onColor(ui.p.error) : ui.p.onSurface);
            mute.setOnClickListener(v -> app.send(app.api().volume(a.id, a.volume, !a.muted)));
            row.addView(mute, new LinearLayout.LayoutParams(ui.dp(40), ui.dp(40)));
            LinearLayout col = Ui.column(app);
            col.setPadding(ui.dp(10), 0, 0, 0);
            col.addView(ui.label(app, a.name + " · " + a.volume + "%", 14, ui.p.onSurface, true));
            SeekBar s = ui.slider(app, 150);
            s.setProgress(a.volume);
            s.setOnSeekBarChangeListener(new Release(v -> app.send(app.api().volume(a.id, v, null))));
            col.addView(s);
            row.addView(col, new LinearLayout.LayoutParams(0, -2, 1));
            apps.addView(row, ui.below(apps.getChildCount() == 0 ? 0 : 6));
        }
    }

    private void bindSounds() {
        sounds.removeAllViews();
        if (boundSlots.isEmpty()) {
            sounds.addView(ui.label(app, "No sounds configured", 15, ui.p.onSurfaceVariant, false));
            return;
        }
        LinearLayout row = null;
        for (int i = 0; i < boundSlots.size(); i++) {
            final PanelState.Slot slot = boundSlots.get(i);
            if (i % 2 == 0) {
                row = Ui.row(app);
                sounds.addView(row, ui.below(i == 0 ? 0 : 8));
            }
            TextView b = ui.textButton(app, slot.label, ui.p.surfaceContainerHigh, ui.p.onSurface, 14);
            b.setOnClickListener(v -> app.send(app.api().soundboardPlay(slot.slot)));
            row.addView(b, ui.weighted(1, 56, i % 2 == 0 ? 8 : 0));
        }
        if (boundSlots.size() % 2 == 1) row.addView(new View(app), ui.weighted(1, 56, 0));
    }

    /** Sends the value only on release (one request per gesture, not dozens). */
    static final class Release implements SeekBar.OnSeekBarChangeListener {
        interface Value {
            void set(int value);
        }

        private final Value value;

        Release(Value value) {
            this.value = value;
        }

        @Override
        public void onProgressChanged(SeekBar s, int progress, boolean fromUser) {
        }

        @Override
        public void onStartTrackingTouch(SeekBar s) {
        }

        @Override
        public void onStopTrackingTouch(SeekBar s) {
            value.set(s.getProgress());
        }
    }
}
