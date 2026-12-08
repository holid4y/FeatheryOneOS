package one.feathery.panel;

import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;

/** The whole panel: tab rail on the left (clock, tabs, microphone), the tab in the middle and
 * the music bar at the bottom. Each tab is only created the first time it appears. */
final class Shell {
    static final int HOME = 0;
    static final int AUDIO = 1;
    static final int CLIPS = 2;
    static final int FILES = 3;
    static final int SYSTEM = 4;

    private static final String[] NAMES = {"Home", "Audio", "Clips", "Files", "System"};
    private static final String[] ICONS = {Icons.HOME, Icons.MUSIC_NOTE, Icons.MOVIE, Icons.FOLDER,
            Icons.TUNE};

    final LinearLayout root;
    private final MainActivity app;
    private final Ui ui;
    private final FrameLayout content;
    private final Screen[] screens = new Screen[NAMES.length];
    private final LinearLayout[] tabs = new LinearLayout[NAMES.length];
    private final TextView clock;
    private final TextView mic;
    private final MediaBar bar;
    private final SimpleDateFormat clockFormat = new SimpleDateFormat("HH:mm", Locale.US);
    private int current = -1;
    private PanelState state;

    Shell(MainActivity app, Ui ui, int tab) {
        this.app = app;
        this.ui = ui;
        root = Ui.row(app);
        root.setGravity(Gravity.NO_GRAVITY);
        root.setBackgroundColor(ui.p.surface);

        LinearLayout rail = Ui.column(app);
        rail.setGravity(Gravity.CENTER_HORIZONTAL);
        rail.setPadding(0, ui.dp(14), 0, ui.dp(14));
        clock = ui.label(app, "", 22, ui.p.onSurface, true);
        clock.setGravity(android.view.Gravity.CENTER);
        rail.addView(clock, new LinearLayout.LayoutParams(-1, -2));
        LinearLayout items = Ui.column(app);
        items.setGravity(Gravity.CENTER);
        for (int i = 0; i < NAMES.length; i++) {
            tabs[i] = railItem(i);
            items.addView(tabs[i], new LinearLayout.LayoutParams(ui.dp(80), ui.dp(72)));
        }
        rail.addView(items, new LinearLayout.LayoutParams(-2, 0, 1));
        mic = ui.iconButton(app, Icons.MIC, 56, ui.p.surfaceContainerHigh, ui.p.onSurface);
        mic.setOnClickListener(v -> toggleMic());
        rail.addView(mic, new LinearLayout.LayoutParams(ui.dp(56), ui.dp(56)));
        root.addView(rail, new LinearLayout.LayoutParams(ui.dp(96), -1));

        LinearLayout main = Ui.column(app);
        content = new FrameLayout(app);
        main.addView(content, new LinearLayout.LayoutParams(-1, 0, 1));
        bar = new MediaBar(app, ui, () -> select(AUDIO));
        main.addView(bar.root, new LinearLayout.LayoutParams(-1, ui.dp(72)));
        root.addView(main, new LinearLayout.LayoutParams(0, -1, 1));
        select(tab >= 0 && tab < NAMES.length ? tab : HOME);
        tickClock();
    }

    private LinearLayout railItem(final int index) {
        LinearLayout item = Ui.column(app);
        item.setGravity(Gravity.CENTER);
        TextView icon = ui.icon(app, ICONS[index], 26, ui.p.onSurfaceVariant, false);
        icon.setTag("icon");
        item.addView(icon, new LinearLayout.LayoutParams(ui.dp(60), ui.dp(34)));
        TextView label = ui.label(app, NAMES[index], 13, ui.p.onSurfaceVariant, true);
        label.setTag("label");
        label.setGravity(android.view.Gravity.CENTER);
        item.addView(label, ui.below(4));
        item.setClickable(true);
        item.setOnClickListener(v -> select(index));
        return item;
    }

    void select(int index) {
        if (index == current) return;
        current = index;
        app.settings().saveTab(index);
        for (int i = 0; i < tabs.length; i++) {
            boolean on = i == index;
            TextView icon = (TextView) tabs[i].findViewWithTag("icon");
            TextView label = (TextView) tabs[i].findViewWithTag("label");
            Ui.setIcon(icon, ICONS[i], on);
            icon.setTextColor(on ? ui.p.onPrimaryContainer : ui.p.onSurfaceVariant);
            icon.setBackground(on ? ui.rect(ui.p.primaryContainer, 17) : null);
            label.setTextColor(on ? ui.p.onSurface : ui.p.onSurfaceVariant);
        }
        Screen s = screen(index);
        for (Screen other : screens) {
            if (other != null) other.setVisibility(other == s ? View.VISIBLE : View.GONE);
        }
        if (state != null) s.bind(state);
        s.shown();
    }

    private Screen screen(int index) {
        if (screens[index] == null) {
            Screen s;
            switch (index) {
                case AUDIO:
                    s = new AudioScreen(app, ui);
                    break;
                case CLIPS:
                    s = new ClipsScreen(app, ui);
                    break;
                case FILES:
                    s = new FilesScreen(app, ui);
                    break;
                case SYSTEM:
                    s = new SystemScreen(app, ui);
                    break;
                default:
                    s = new HomeScreen(app, ui);
            }
            screens[index] = s;
            content.addView(s, new FrameLayout.LayoutParams(-1, -1));
        }
        return screens[index];
    }

    void bind(PanelState s, long now) {
        state = s;
        bar.bind(s, now);
        boolean muted = Boolean.TRUE.equals(s.micMuted);
        Ui.setIcon(mic, muted ? Icons.MIC_OFF : Icons.MIC, true);
        mic.setBackground(ui.button(muted ? ui.p.error : ui.p.surfaceContainerHigh, 28));
        mic.setTextColor(muted ? Palette.onColor(ui.p.error) : ui.p.onSurface);
        Ui.setLook(mic, s.micMuted != null);
        screens[current].bind(s);
    }

    private void toggleMic() {
        if (state == null || state.micMuted == null) return;
        app.send(app.api().mic(!state.micMuted));
    }

    void tick(long now) {
        bar.tick(now);
        tickClock();
        screens[current].tick(now);
    }

    private void tickClock() {
        clock.setText(clockFormat.format(new Date()));
    }

    /** Back: the tab first (detail, parent folder), then Home. */
    boolean back() {
        if (screens[current].back()) return true;
        if (current != HOME) {
            select(HOME);
            return true;
        }
        return false;
    }
}
