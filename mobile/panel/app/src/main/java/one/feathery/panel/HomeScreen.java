package one.feathery.panel;

import android.view.View;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import org.json.JSONObject;

/** Home: the running game, PC meters, large shortcuts and the latest notifications. */
final class HomeScreen extends Screen {
    private final TextView game;
    private final TextView uptime;
    private final Meter cpu;
    private final Meter gpu;
    private final Meter ram;
    private final LinearLayout clip;
    private final LinearLayout notices;
    private PanelState state;

    HomeScreen(MainActivity app, Ui ui) {
        super(app, ui);
        LinearLayout root = Ui.row(app);
        root.setGravity(0);
        root.setPadding(ui.dp(16), ui.dp(16), ui.dp(16), ui.dp(16));

        LinearLayout left = Ui.column(app);
        LinearLayout hero = ui.card(app);
        hero.setBackground(ui.rect(ui.p.primaryContainer, 20));
        LinearLayout heroRow = Ui.row(app);
        heroRow.addView(ui.icon(app, Icons.SPORTS_ESPORTS, 34, ui.p.onPrimaryContainer, true));
        LinearLayout heroText = Ui.column(app);
        heroText.setPadding(ui.dp(14), 0, 0, 0);
        game = ui.label(app, "", 22, ui.p.onPrimaryContainer, true);
        uptime = ui.label(app, "", 14, ui.p.onPrimaryContainer, false);
        heroText.addView(game);
        heroText.addView(uptime, ui.below(4));
        heroRow.addView(heroText, new LinearLayout.LayoutParams(0, -2, 1));
        hero.addView(heroRow);
        left.addView(hero, new LinearLayout.LayoutParams(-1, -2));

        LinearLayout meters = Ui.row(app);
        cpu = new Meter("CPU", Icons.MEMORY);
        gpu = new Meter("GPU", Icons.DEVELOPER_BOARD);
        ram = new Meter("RAM", Icons.DNS);
        meters.addView(cpu.root, ui.weighted(1, 96, 10));
        meters.addView(gpu.root, ui.weighted(1, 96, 10));
        meters.addView(ram.root, ui.weighted(1, 96, 0));
        left.addView(meters, ui.below(10));

        LinearLayout grid = Ui.column(app);
        LinearLayout row1 = Ui.row(app);
        clip = tile(row1, Icons.VIDEOCAM, "Save clip",
                () -> app.send(app.api().replaySave()), false);
        tile(row1, Icons.BOLT, "Game mode", () -> app.admin("gamemode"), false);
        tile(row1, Icons.SPACE_DASHBOARD, "Workspace", () -> app.admin("workspace-next"), false);
        tile(row1, Icons.STOP, "Stop sounds", () -> app.send(app.api().soundboardStop()), true);
        LinearLayout row2 = Ui.row(app);
        tile(row2, Icons.LOCK, "Lock", () -> app.admin("lock"), false);
        tile(row2, Icons.MONITOR, "Turn off monitors", () -> app.admin("dpms-off"), false);
        tile(row2, Icons.WALLPAPER, "Next wallpaper",
                () -> app.link("POST", "/wallpaper/next", null), false);
        tile(row2, Icons.CONTRAST, "Light / dark", this::toggleTheme, true);
        grid.addView(row1, new LinearLayout.LayoutParams(-1, 0, 1));
        grid.addView(row2, ui.weightedBelow(10));
        left.addView(grid, ui.weightedBelow(10));
        root.addView(left, ui.weighted(2, -1, 16));

        LinearLayout right = ui.card(app);
        right.addView(ui.sectionTitle(app, "Notifications"));
        notices = Ui.column(app);
        android.widget.ScrollView scroll = ui.scroller(app);
        scroll.addView(notices);
        right.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1));
        root.addView(right, ui.weighted(1, -1, 0));
        addView(root, new FrameLayout.LayoutParams(-1, -1));
    }

    private LinearLayout tile(LinearLayout row, String icon, String label, Runnable action,
                              boolean last) {
        LinearLayout t = ui.tile(app, icon, label, ui.p.surfaceContainerHigh, ui.p.onSurface);
        t.setOnClickListener(v -> action.run());
        row.addView(t, ui.weighted(1, -1, last ? 0 : 10));
        return t;
    }

    private void toggleTheme() {
        boolean dark = state == null || state.palette.dark;
        JSONObject body = new JSONObject();
        try {
            body.put("value", dark ? "light" : "dark");
        } catch (org.json.JSONException e) {
            return;
        }
        app.link("POST", "/theme/light-dark", body);
    }

    @Override
    void bind(PanelState s) {
        state = s;
        game.setText(s.game != null ? s.game : "On the desktop");
        uptime.setText(s.pc.uptime == null ? "" : "Up for " + Format.duration(s.pc.uptime));
        cpu.set(s.pc.cpu, Format.percent(s.pc.cpu), Format.degrees(s.pc.cpuTemp));
        gpu.set(s.pc.gpu, Format.percent(s.pc.gpu), Format.degrees(s.pc.gpuTemp));
        Double ramPct = s.pc.ramTotal == null || s.pc.ramUsed == null ? null
                : 100 * Format.fraction(s.pc.ramUsed, s.pc.ramTotal) * 1.0;
        ram.set(ramPct, Format.gigabytes(s.pc.ramUsed) + " GB",
                "of " + Format.gigabytes(s.pc.ramTotal) + " GB");
        Ui.setLook(clip, s.replayActive);
        bindNotices(s);
    }

    private void bindNotices(PanelState s) {
        notices.removeAllViews();
        if (s.notifications.isEmpty()) {
            notices.addView(ui.label(app, "No notifications", 15, ui.p.onSurfaceVariant, false));
            return;
        }
        long now = System.currentTimeMillis() / 1000;
        for (PanelState.Notice n : s.notifications) {
            LinearLayout item = Ui.column(app);
            item.setBackground(ui.rect(ui.p.surfaceContainerHigh, 14));
            item.setPadding(ui.dp(12), ui.dp(10), ui.dp(12), ui.dp(10));
            item.addView(ui.label(app, n.app + " · " + Format.ago(n.time, now), 12,
                    ui.p.primary, true));
            TextView summary = ui.ellipsized(app, 15, ui.p.onSurface, true, 2);
            summary.setText(n.summary);
            item.addView(summary, ui.below(4));
            if (n.body != null && !n.body.isEmpty()) {
                TextView body = ui.ellipsized(app, 13, ui.p.onSurfaceVariant, false, 3);
                body.setText(n.body);
                item.addView(body, ui.below(2));
            }
            notices.addView(item, ui.below(notices.getChildCount() == 0 ? 0 : 8));
        }
    }

    /** Meter: icon, name, large value, detail and a bar. */
    private final class Meter {
        final LinearLayout root;
        final TextView value;
        final TextView detail;
        final View fill;
        final FrameLayout track;

        Meter(String name, String icon) {
            root = ui.card(app);
            LinearLayout top = Ui.row(app);
            top.addView(ui.icon(app, icon, 20, ui.p.onSurfaceVariant, false));
            TextView label = ui.label(app, name, 14, ui.p.onSurfaceVariant, true);
            label.setPadding(ui.dp(6), 0, 0, 0);
            top.addView(label, new LinearLayout.LayoutParams(0, -2, 1));
            detail = ui.label(app, "", 14, ui.p.onSurfaceVariant, false);
            top.addView(detail);
            root.addView(top);
            value = ui.label(app, "", 26, ui.p.onSurface, true);
            root.addView(value, ui.below(6));
            track = new FrameLayout(app);
            track.setBackground(ui.rect(Palette.withAlpha(ui.p.outline, 0.35f), 3));
            fill = new View(app);
            fill.setBackground(ui.rect(ui.p.primary, 3));
            track.addView(fill, new FrameLayout.LayoutParams(0, -1));
            root.addView(track, new LinearLayout.LayoutParams(-1, ui.dp(6)) {
                {
                    topMargin = ui.dp(8);
                }
            });
        }

        void set(Double percent, String main, String extra) {
            value.setText(main);
            detail.setText(extra);
            final float f = percent == null ? 0f : (float) Math.max(0, Math.min(1, percent / 100));
            track.post(() -> {
                fill.getLayoutParams().width = Math.round(track.getWidth() * f);
                fill.requestLayout();
            });
        }
    }
}
