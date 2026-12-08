package one.feathery.panel;

import android.graphics.Bitmap;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

/** The music bar, always at the bottom like a car head unit: cover art, track, controls and
 * progress as a thin line on top. Tapping the track opens the audio tab. */
final class MediaBar {
    final LinearLayout root;
    private final MainActivity app;
    private final Ui ui;
    private final ImageView art;
    private final TextView artIcon;
    private final TextView title;
    private final TextView artist;
    private final TextView play;
    private final TextView previous;
    private final TextView next;
    private final View progress;
    private final FrameLayout track;
    private PanelState.Media media;
    private long boundAt;
    private String artKey;

    MediaBar(MainActivity app, Ui ui, Runnable openAudio) {
        this.app = app;
        this.ui = ui;
        root = Ui.column(app);
        root.setBackgroundColor(ui.p.surfaceContainer);
        track = new FrameLayout(app);
        track.setBackgroundColor(Palette.withAlpha(ui.p.outline, 0.35f));
        progress = new View(app);
        progress.setBackgroundColor(ui.p.primary);
        track.addView(progress, new FrameLayout.LayoutParams(0, -1));
        root.addView(track, new LinearLayout.LayoutParams(-1, ui.dp(3)));

        LinearLayout row = Ui.row(app);
        row.setPadding(ui.dp(12), 0, ui.dp(12), 0);
        LinearLayout info = Ui.row(app);
        ui.makeButton(info, ui.p.surfaceContainer, 14);
        info.setOnClickListener(v -> openAudio.run());
        FrameLayout cover = new FrameLayout(app);
        cover.setBackground(ui.rect(ui.p.surfaceContainerHigh, 10));
        cover.setClipToOutline(true);
        artIcon = ui.icon(app, Icons.MUSIC_NOTE, 26, ui.p.onSurfaceVariant, true);
        cover.addView(artIcon, new FrameLayout.LayoutParams(-1, -1));
        art = new ImageView(app);
        art.setScaleType(ImageView.ScaleType.CENTER_CROP);
        cover.addView(art, new FrameLayout.LayoutParams(-1, -1));
        info.addView(cover, new LinearLayout.LayoutParams(ui.dp(52), ui.dp(52)));
        LinearLayout texts = Ui.column(app);
        texts.setPadding(ui.dp(14), 0, ui.dp(8), 0);
        title = ui.label(app, "", 17, ui.p.onSurface, true);
        artist = ui.label(app, "", 14, ui.p.onSurfaceVariant, false);
        texts.addView(title);
        texts.addView(artist, ui.below(4));
        info.addView(texts, new LinearLayout.LayoutParams(0, -2, 1));
        row.addView(info, new LinearLayout.LayoutParams(0, ui.dp(64), 1));

        previous = control(Icons.SKIP_PREVIOUS, Api.PREVIOUS, ui.p.surfaceContainer, ui.p.onSurface);
        play = control(Icons.PLAY_ARROW, Api.PLAY_PAUSE, ui.p.primary, ui.p.onPrimary);
        next = control(Icons.SKIP_NEXT, Api.NEXT, ui.p.surfaceContainer, ui.p.onSurface);
        row.addView(previous, square(56));
        row.addView(play, square(56));
        row.addView(next, square(56));
        root.addView(row, new LinearLayout.LayoutParams(-1, 0, 1));
    }

    private TextView control(String icon, String action, int fill, int fg) {
        TextView b = ui.iconButton(app, icon, 56, fill, fg);
        b.setOnClickListener(v -> app.send(app.api().media(action)));
        return b;
    }

    private LinearLayout.LayoutParams square(int sizeDp) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(ui.dp(sizeDp), ui.dp(sizeDp));
        lp.leftMargin = ui.dp(8);
        return lp;
    }

    void bind(PanelState s, long now) {
        media = s.media;
        boundAt = now;
        boolean has = media != null;
        title.setText(has && media.title != null ? media.title
                : app.getString(has ? R.string.no_title : R.string.nothing_playing));
        artist.setText(has ? (media.artist != null ? media.artist : media.player) : "");
        Ui.setIcon(play, has && media.isPlaying() ? Icons.PAUSE : Icons.PLAY_ARROW, true);
        Ui.setLook(play, has);
        Ui.setLook(previous, has && media.canPrevious);
        Ui.setLook(next, has && media.canNext);
        loadArt(has ? media.artPath() : null);
        tick(now);
    }

    private void loadArt(final String path) {
        if (path == null ? artKey == null : path.equals(artKey)) return;
        artKey = path;
        art.setImageDrawable(null);
        artIcon.setVisibility(View.VISIBLE);
        if (path == null) return;
        app.net().image(path, ui.dp(52), (Bitmap b, String error) -> {
            if (b == null || !path.equals(artKey)) return;
            art.setImageBitmap(b);
            artIcon.setVisibility(View.INVISIBLE);
        });
    }

    /** Advances the progress locally between two states (the PC does not send the position every
     * second). */
    void tick(long now) {
        float f = fraction(media, boundAt, now);
        progress.getLayoutParams().width = Math.round(track.getWidth() * f);
        progress.requestLayout();
    }

    static float fraction(PanelState.Media m, long boundAt, long now) {
        if (m == null || m.position == null || m.length == null || m.length <= 0) return 0f;
        double pos = m.position + (m.isPlaying() ? (now - boundAt) / 1000.0 : 0);
        return (float) Math.max(0, Math.min(1, pos / m.length));
    }
}
