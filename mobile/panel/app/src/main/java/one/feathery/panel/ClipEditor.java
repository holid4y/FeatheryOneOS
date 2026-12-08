package one.feathery.panel;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.RectF;
import android.net.Uri;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;
import android.widget.VideoView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/** Clip editor: preview, trimming by start and end on the frame strip, audio tracks (on/off,
 * volume, mix down), saving as a new clip (the PC runs ffmpeg) and moving to the trash. */
final class ClipEditor extends FrameLayout {
    private static final int FRAMES = 12;
    private static final long POLL_MS = 1000;
    private static final long PLAYHEAD_MS = 200;

    private final ClipsScreen screen;
    private final MainActivity app;
    private final Ui ui;
    private final String id;
    private final String base;
    private final VideoView video;
    private final TextView videoNote;
    private final TextView play;
    private final TrimBar trim;
    private final TextView range;
    private final LinearLayout tracksBox;
    private final TextView mix;
    private final TextView save;
    private final List<Track> tracks = new ArrayList<Track>();
    private double duration;
    private boolean mixOn;
    private boolean saving;
    private boolean released;

    private final Runnable playhead = new Runnable() {
        @Override
        public void run() {
            if (released || !video.isPlaying()) return;
            double pos = video.getCurrentPosition() / 1000.0;
            if (pos >= trim.end) {
                video.pause();
                video.seekTo((int) (trim.start * 1000));
                Ui.setIcon(play, Icons.PLAY_ARROW, true);
            }
            trim.setPlayhead(pos);
            postDelayed(this, PLAYHEAD_MS);
        }
    };

    ClipEditor(ClipsScreen screen, JSONObject clip) {
        super(screen.app);
        this.screen = screen;
        this.app = screen.app;
        this.ui = screen.ui;
        this.id = clip.optString("id");
        this.base = "/v1/link/clips/" + Uri.encode(id);
        setBackgroundColor(ui.p.surface);
        setClickable(true);

        LinearLayout root = Ui.column(app);
        root.setPadding(0, ui.dp(12), 0, ui.dp(12));
        LinearLayout head = Ui.row(app);
        TextView back = ui.iconButton(app, Icons.ARROW_BACK, 44, ui.p.surfaceContainerHigh, ui.p.onSurface);
        back.setOnClickListener(v -> screen.closeEditor());
        head.addView(back, new LinearLayout.LayoutParams(ui.dp(44), ui.dp(44)));
        TextView name = ui.label(app, clip.optString("name"), 17, ui.p.onSurface, true);
        name.setPadding(ui.dp(12), 0, ui.dp(12), 0);
        head.addView(name, new LinearLayout.LayoutParams(0, -2, 1));
        TextView trash = ui.iconButton(app, Icons.DELETE, 44, ui.p.surfaceContainerHigh, ui.p.error);
        trash.setOnClickListener(v -> askTrash());
        head.addView(trash, new LinearLayout.LayoutParams(ui.dp(44), ui.dp(44)));
        save = ui.textButton(app, "Save trim", ui.p.primary, ui.p.onPrimary, 15);
        save.setOnClickListener(v -> saveEdit());
        LinearLayout.LayoutParams saveLp = new LinearLayout.LayoutParams(-2, ui.dp(44));
        saveLp.leftMargin = ui.dp(10);
        head.addView(save, saveLp);
        root.addView(head);

        LinearLayout body = Ui.row(app);
        body.setGravity(0);
        LinearLayout left = Ui.column(app);
        FrameLayout stage = new FrameLayout(app);
        stage.setBackground(ui.rect(0xff000000, 16));
        stage.setClipToOutline(true);
        video = new VideoView(app);
        stage.addView(video, new FrameLayout.LayoutParams(-1, -1, Gravity.CENTER));
        videoNote = ui.label(app, "Preparing preview…", 15, 0xffffffff, false);
        videoNote.setGravity(Gravity.CENTER);
        stage.addView(videoNote, new FrameLayout.LayoutParams(-1, -1));
        left.addView(stage, new LinearLayout.LayoutParams(-1, 0, 1));
        LinearLayout timeline = Ui.row(app);
        play = ui.iconButton(app, Icons.PLAY_ARROW, 48, ui.p.primary, ui.p.onPrimary);
        play.setOnClickListener(v -> togglePlay());
        timeline.addView(play, new LinearLayout.LayoutParams(ui.dp(48), ui.dp(48)));
        trim = new TrimBar();
        LinearLayout.LayoutParams trimLp = new LinearLayout.LayoutParams(0, ui.dp(64), 1);
        trimLp.leftMargin = ui.dp(10);
        timeline.addView(trim, trimLp);
        left.addView(timeline, ui.below(10));
        range = ui.label(app, "", 14, ui.p.onSurfaceVariant, false);
        range.setGravity(Gravity.CENTER);
        left.addView(range, ui.below(6));
        body.addView(left, ui.weighted(2, -1, 14));

        LinearLayout side = ui.card(app);
        side.addView(ui.sectionTitle(app, "Audio tracks"));
        tracksBox = Ui.column(app);
        android.widget.ScrollView scroll = ui.scroller(app);
        scroll.addView(tracksBox);
        side.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1));
        mix = ui.chip(app, "Mix into one track", false);
        mix.setOnClickListener(v -> {
            mixOn = !mixOn;
            restyleMix();
        });
        side.addView(mix, ui.below(10));
        body.addView(side, ui.weighted(1, -1, 0));
        root.addView(body, ui.weightedBelow(12));
        addView(root, new FrameLayout.LayoutParams(-1, -1));

        video.setOnPreparedListener(mp -> {
            videoNote.setVisibility(View.GONE);
            video.seekTo((int) (trim.start * 1000));
        });
        video.setOnErrorListener((mp, what, extra) -> {
            videoNote.setVisibility(View.VISIBLE);
            videoNote.setText("Cannot play the preview here. Trimming still works.");
            return true;
        });
        video.setOnCompletionListener(mp -> Ui.setIcon(play, Icons.PLAY_ARROW, true));
        load();
    }

    private void load() {
        app.net().get(base, (meta, error) -> {
            if (released) return;
            if (meta == null) {
                videoNote.setText(error);
                return;
            }
            duration = meta.optDouble("duration", 0);
            trim.setRange(0, duration);
            bindTracks(meta.optJSONArray("tracks"));
            Ui.setLook(save, meta.optBoolean("editable"));
            loadFrames();
            startPreview();
        });
    }

    private void loadFrames() {
        app.net().image(base + "/frames?count=" + FRAMES + "&height=90", 4096, (b, e) -> {
            if (!released && b != null) trim.setFrames(b);
        });
    }

    /** The PC's lightweight preview (480p, all tracks mixed), generated once and cached there. */
    private void startPreview() {
        String path = base + "/preview";
        app.net().media(path, (url, error) -> {
            if (released) return;
            if (url == null) {
                videoNote.setText(error);
                return;
            }
            video.setVideoURI(Uri.parse(url), app.net().authHeaders());
        });
    }

    private void bindTracks(JSONArray list) {
        tracks.clear();
        tracksBox.removeAllViews();
        for (int i = 0; list != null && i < list.length(); i++) {
            JSONObject t = list.optJSONObject(i);
            if (t != null) tracks.add(new Track(t.optInt("index", i + 1), t.optString("label")));
        }
        if (tracks.isEmpty()) {
            tracksBox.addView(ui.label(app, "This clip has no audio.", 15, ui.p.onSurfaceVariant, false));
        }
        for (Track t : tracks) tracksBox.addView(t.row, ui.below(tracksBox.getChildCount() == 0 ? 0 : 10));
        mix.setVisibility(tracks.size() > 1 ? View.VISIBLE : View.GONE);
        restyleMix();
    }

    private void restyleMix() {
        mix.setTextColor(mixOn ? ui.p.onPrimary : ui.p.onSurface);
        ui.makeButton(mix, mixOn ? ui.p.primary : ui.p.surfaceContainerHigh, 22);
    }

    private void togglePlay() {
        if (video.isPlaying()) {
            video.pause();
            Ui.setIcon(play, Icons.PLAY_ARROW, true);
            return;
        }
        double pos = video.getCurrentPosition() / 1000.0;
        if (pos < trim.start || pos >= trim.end - 0.1) video.seekTo((int) (trim.start * 1000));
        video.start();
        Ui.setIcon(play, Icons.PAUSE, true);
        removeCallbacks(playhead);
        post(playhead);
    }

    private void trimmed() {
        range.setText(Format.clock(trim.start) + " to " + Format.clock(trim.end)
                + "  ·  " + Format.clock(trim.end - trim.start));
        if (!video.isPlaying()) video.seekTo((int) (trim.start * 1000));
    }

    private void saveEdit() {
        if (saving) return;
        JSONArray list = new JSONArray();
        for (Track t : tracks) {
            list.put(Js.obj("index", t.index, "enabled", t.enabled, "volume", t.volume.getProgress()));
        }
        JSONObject body = Js.obj("start", trim.start, "end", trim.end, "tracks", list, "mix", mixOn);
        saving = true;
        save.setText("Sending…");
        Ui.setLook(save, false);
        app.net().json("POST", base + "/edit", body, true, (job, error) -> {
            if (released) return;
            if (job == null) {
                done(error);
                return;
            }
            follow(job.optString("id"));
        });
    }

    private void follow(final String job) {
        app.net().get("/v1/link/edits/" + Uri.encode(job), (r, error) -> {
            if (released) return;
            if (r == null) {
                done(error);
                return;
            }
            String state = r.optString("state");
            if ("running".equals(state)) {
                save.setText("Saving " + Math.round(100 * r.optDouble("progress", 0)) + "%");
                postDelayed(() -> follow(job), POLL_MS);
            } else if ("done".equals(state)) {
                app.toast("New clip saved: " + r.optString("name"));
                screen.changed();
            } else {
                done(r.optString("error", "The trim failed."));
            }
        });
    }

    private void done(String error) {
        saving = false;
        save.setText("Save trim");
        Ui.setLook(save, true);
        if (error != null) app.toast(error);
    }

    private void askTrash() {
        app.overlay().confirm("Move to trash?", "The clip leaves the list and goes to the PC's trash.",
                "Trash", true, () -> app.net().post(base + "/trash", null, (r, error) -> {
                    if (r == null) {
                        app.toast(error);
                        return;
                    }
                    app.toast("Clip moved to trash.");
                    screen.changed();
                }));
    }

    void release() {
        released = true;
        removeCallbacks(playhead);
        video.stopPlayback();
    }

    /** One track: on/off switch and volume from 0 to 200%. */
    private final class Track {
        final int index;
        final LinearLayout row;
        final SeekBar volume;
        final TextView toggle;
        boolean enabled = true;

        Track(int index, String label) {
            this.index = index;
            row = Ui.column(app);
            LinearLayout top = Ui.row(app);
            toggle = ui.iconButton(app, Icons.VOLUME_UP, 36, ui.p.primary, ui.p.onPrimary);
            toggle.setOnClickListener(v -> {
                enabled = !enabled;
                restyle();
            });
            top.addView(toggle, new LinearLayout.LayoutParams(ui.dp(36), ui.dp(36)));
            final TextView name = ui.label(app, label + " · 100%", 14, ui.p.onSurface, true);
            name.setPadding(ui.dp(10), 0, 0, 0);
            top.addView(name, new LinearLayout.LayoutParams(0, -2, 1));
            row.addView(top);
            volume = ui.slider(app, 200);
            volume.setProgress(100);
            volume.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
                @Override
                public void onProgressChanged(SeekBar s, int v, boolean user) {
                    name.setText(label + " · " + v + "%");
                }

                @Override
                public void onStartTrackingTouch(SeekBar s) {
                }

                @Override
                public void onStopTrackingTouch(SeekBar s) {
                }
            });
            row.addView(volume);
        }

        void restyle() {
            Ui.setIcon(toggle, enabled ? Icons.VOLUME_UP : Icons.VOLUME_OFF, true);
            toggle.setTextColor(enabled ? ui.p.onPrimary : ui.p.onSurface);
            ui.makeButton(toggle, enabled ? ui.p.primary : ui.p.surfaceContainerHigh, 18);
            Ui.setLook(volume, enabled);
        }
    }

    /** The frame strip with the two trim handles and the preview position. */
    private final class TrimBar extends View {
        private static final double MIN_LENGTH = 1.0;
        final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        final Rect src = new Rect();
        final RectF dst = new RectF();
        Bitmap frames;
        double start;
        double end;
        double playhead = -1;
        int dragging = -1;
        final float handle = ui.dp(14);

        TrimBar() {
            super(app);
        }

        void setRange(double s, double e) {
            start = s;
            end = e;
            trimmed();
            invalidate();
        }

        void setFrames(Bitmap b) {
            frames = b;
            invalidate();
        }

        void setPlayhead(double pos) {
            playhead = pos;
            invalidate();
        }

        float x(double t) {
            float w = getWidth() - 2 * handle;
            return handle + (duration <= 0 ? 0 : (float) (t / duration) * w);
        }

        double time(float px) {
            float w = getWidth() - 2 * handle;
            return Math.max(0, Math.min(duration, (px - handle) / w * duration));
        }

        @Override
        protected void onDraw(Canvas c) {
            float h = getHeight();
            dst.set(handle, 0, getWidth() - handle, h);
            paint.setColor(ui.p.surfaceContainerHigh);
            c.drawRoundRect(dst, ui.dp(8), ui.dp(8), paint);
            if (frames != null) {
                src.set(0, 0, frames.getWidth(), frames.getHeight());
                c.drawBitmap(frames, src, dst, null);
            }
            if (duration <= 0) return;
            float a = x(start);
            float b = x(end);
            paint.setColor(Palette.withAlpha(0xff000000, 0.6f));
            c.drawRect(handle, 0, a, h, paint);
            c.drawRect(b, 0, getWidth() - handle, h, paint);
            paint.setColor(ui.p.primary);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(ui.dp(3));
            c.drawRect(a, ui.dp(1.5f), b, h - ui.dp(1.5f), paint);
            paint.setStyle(Paint.Style.FILL);
            dst.set(a - handle, 0, a, h);
            c.drawRoundRect(dst, ui.dp(4), ui.dp(4), paint);
            dst.set(b, 0, b + handle, h);
            c.drawRoundRect(dst, ui.dp(4), ui.dp(4), paint);
            if (playhead >= 0) {
                paint.setColor(0xffffffff);
                float p = x(playhead);
                c.drawRect(p - ui.dp(1), 0, p + ui.dp(1), h, paint);
            }
        }

        @Override
        public boolean onTouchEvent(MotionEvent e) {
            if (duration <= 0) return false;
            float px = e.getX();
            switch (e.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    dragging = Math.abs(px - x(start)) <= Math.abs(px - x(end)) ? 0 : 1;
                    getParent().requestDisallowInterceptTouchEvent(true);
                    // fall through: the handle jumps to where the finger touched
                case MotionEvent.ACTION_MOVE:
                    double t = time(px);
                    if (dragging == 0) start = Math.min(t, end - MIN_LENGTH);
                    else if (dragging == 1) end = Math.max(t, start + MIN_LENGTH);
                    start = Math.max(0, start);
                    end = Math.min(duration, end);
                    trimmed();
                    invalidate();
                    return true;
                case MotionEvent.ACTION_UP:
                case MotionEvent.ACTION_CANCEL:
                    dragging = -1;
                    return true;
                default:
                    return true;
            }
        }
    }
}
