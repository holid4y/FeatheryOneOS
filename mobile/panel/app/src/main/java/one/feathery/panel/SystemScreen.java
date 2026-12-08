package one.feathery.panel;

import android.graphics.Bitmap;
import android.net.Uri;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.LinkedHashMap;
import java.util.Map;

/** System: power, updates, snapshot, appearance and wallpapers (through the Link), the PC's
 * admin actions and open windows (through the featheryd panel) and the versions. */
final class SystemScreen extends Screen {
    private static final long UPDATE_POLL_MS = 3000;
    private static final int WALL_W = 176;
    private static final int WALL_H = 99;

    private final LinearLayout admin;
    private final LinearLayout windows;
    private final TextView updateText;
    private final TextView updateRun;
    private final TextView snapshotText;
    private final LinearLayout lightDark;
    private final LinearLayout paletteMode;
    private final LinearLayout walls;
    private final TextView versions;
    private boolean updateRunning;

    private final Runnable updatePoll = new Runnable() {
        @Override
        public void run() {
            if (isShown() && updateRunning) loadUpdate();
        }
    };

    SystemScreen(MainActivity app, Ui ui) {
        super(app, ui);
        LinearLayout root = Ui.row(app);
        root.setGravity(0);
        root.setPadding(ui.dp(16), ui.dp(16), ui.dp(16), ui.dp(16));

        LinearLayout left = Ui.column(app);
        LinearLayout power = ui.card(app);
        power.addView(ui.sectionTitle(app, "Power"));
        LinearLayout powerRow = Ui.row(app);
        powerButton(powerRow, Icons.POWER_SETTINGS_NEW, "Shut down", "poweroff", false);
        powerButton(powerRow, Icons.RESTART_ALT, "Restart", "reboot", false);
        powerButton(powerRow, Icons.DESKTOP_WINDOWS, "Windows", "windows", true);
        power.addView(powerRow, new LinearLayout.LayoutParams(-1, ui.dp(84)));
        left.addView(power);

        LinearLayout update = ui.card(app);
        update.addView(ui.sectionTitle(app, "Updates"));
        updateText = ui.ellipsized(app, 14, ui.p.onSurface, false, 4);
        update.addView(updateText);
        LinearLayout updateRow = Ui.row(app);
        TextView check = ui.textButton(app, "Check", ui.p.surfaceContainerHigh, ui.p.onSurface, 14);
        check.setOnClickListener(v -> net().post("/v1/link/system/update/check", null, (r, e) -> {
            if (e != null) app.toast(e);
            loadUpdate();
        }));
        updateRow.addView(check, ui.weighted(1, 48, 8));
        updateRun = ui.textButton(app, "Update", ui.p.primary, ui.p.onPrimary, 14);
        updateRun.setOnClickListener(v -> confirmed("/v1/link/system/update", "Update the system?", "Update",
                false, this::loadUpdate));
        updateRow.addView(updateRun, ui.weighted(1, 48, 0));
        update.addView(updateRow, ui.below(10));
        left.addView(update, ui.below(12));

        LinearLayout snap = ui.card(app);
        snap.addView(ui.sectionTitle(app, "System snapshot"));
        LinearLayout snapRow = Ui.row(app);
        snapshotText = ui.ellipsized(app, 14, ui.p.onSurfaceVariant, false, 2);
        snapRow.addView(snapshotText, new LinearLayout.LayoutParams(0, -2, 1));
        TextView snapNow = ui.textButton(app, "Create now", ui.p.surfaceContainerHigh, ui.p.onSurface, 14);
        snapNow.setOnClickListener(v -> confirmed("/v1/link/system/snapshot", "Create a snapshot?", "Create",
                false, this::loadSnapshots));
        snapRow.addView(snapNow, new LinearLayout.LayoutParams(-2, ui.dp(48)));
        snap.addView(snapRow);
        left.addView(snap, ui.below(12));

        LinearLayout look = ui.card(app);
        look.addView(ui.sectionTitle(app, "Appearance"));
        lightDark = Ui.row(app);
        look.addView(lightDark);
        paletteMode = Ui.row(app);
        look.addView(paletteMode, ui.below(8));
        walls = Ui.row(app);
        HorizontalScrollView wallScroll = new HorizontalScrollView(app);
        wallScroll.setHorizontalScrollBarEnabled(false);
        wallScroll.addView(walls);
        look.addView(wallScroll, ui.below(12));
        left.addView(look, ui.below(12));
        versions = ui.ellipsized(app, 13, ui.p.onSurfaceVariant, false, 3);
        versions.setPadding(ui.dp(4), 0, ui.dp(4), 0);
        left.addView(versions, ui.below(12));
        ScrollView leftScroll = ui.scroller(app);
        leftScroll.addView(left);
        root.addView(leftScroll, ui.weighted(1, -1, 16));

        LinearLayout right = Ui.column(app);
        LinearLayout adminCard = ui.card(app);
        admin = Ui.column(app);
        adminCard.addView(admin);
        right.addView(adminCard);
        LinearLayout winCard = ui.card(app);
        LinearLayout winHead = Ui.row(app);
        winHead.addView(ui.sectionTitle(app, "Open windows"), new LinearLayout.LayoutParams(0, -2, 1));
        TextView refresh = ui.iconButton(app, Icons.REFRESH, 40, ui.p.surfaceContainerHigh, ui.p.onSurface);
        refresh.setOnClickListener(v -> loadAdmin());
        winHead.addView(refresh, new LinearLayout.LayoutParams(ui.dp(40), ui.dp(40)));
        winCard.addView(winHead);
        windows = Ui.column(app);
        winCard.addView(windows);
        right.addView(winCard, ui.below(12));
        ScrollView rightScroll = ui.scroller(app);
        rightScroll.addView(right);
        root.addView(rightScroll, ui.weighted(1, -1, 0));
        addView(root, new FrameLayout.LayoutParams(-1, -1));
    }

    private void powerButton(LinearLayout row, String icon, String label, final String action, boolean last) {
        LinearLayout t = ui.tile(app, icon, label, ui.p.surfaceContainerHigh, ui.p.onSurface);
        t.setOnClickListener(v -> confirmed("/v1/link/actions/" + action, label + "?", label, true, null));
        row.addView(t, ui.weighted(1, -1, last ? 0 : 8));
    }

    @Override
    void shown() {
        loadAdmin();
        loadUpdate();
        loadSnapshots();
        loadTheme();
        loadWalls();
        net().get("/v1/link/system/versions", (o, e) -> {
            if (o == null) return;
            versions.setText(o.optString("system") + "  ·  kernel " + o.optString("kernel")
                    + "  ·  Hyprland " + o.optString("hyprland") + "  ·  Mesa " + o.optString("mesa"));
        });
    }

    /** Action with the Link's two-step confirmation: the summary comes from the PC and the nonce
     * is valid for 30 s. */
    private void confirmed(final String base, final String title, final String ok, final boolean danger,
                           final Runnable after) {
        net().post(base + "/prepare", null, (prep, error) -> {
            if (prep == null) {
                app.toast(error);
                return;
            }
            StringBuilder body = new StringBuilder();
            JSONArray summary = prep.optJSONArray("summary");
            for (int i = 0; summary != null && i < summary.length(); i++) {
                if (body.length() > 0) body.append("\n\n");
                body.append(summary.optString(i));
            }
            final String nonce = prep.optString("nonce");
            app.overlay().confirm(title, body.toString(), ok, danger,
                    () -> net().json("POST", base + "/execute", Js.obj("nonce", nonce), true, (r, e) -> {
                        if (e != null) app.toast(e);
                        if (after != null) after.run();
                    }));
        });
    }

    private void loadUpdate() {
        net().get("/v1/link/system/update", (o, e) -> {
            if (o == null) {
                updateText.setText(e);
                return;
            }
            updateRunning = o.optBoolean("running");
            JSONObject check = o.optJSONObject("check");
            JSONObject system = o.optJSONObject("system");
            StringBuilder t = new StringBuilder();
            if (updateRunning) {
                t.append("Updating: ").append(o.optString("step", o.optString("phase")));
            } else if (check != null && check.optBoolean("running")) {
                t.append("Checking for updates…");
                updateRunning = true;
            } else {
                int packages = check == null ? 0 : check.optInt("packages");
                JSONArray apps = o.optJSONArray("available");
                int desktop = apps == null ? 0 : apps.length();
                t.append(packages == 0 && desktop == 0 ? "Everything is up to date."
                        : packages + " packages and " + desktop + " desktop components to update.");
                if (system != null && system.optBoolean("reboot_required")) {
                    t.append("\nThe PC needs to restart to finish.");
                }
                if (!o.isNull("error")) t.append("\n").append(o.optString("error"));
            }
            updateText.setText(t);
            Ui.setLook(updateRun, !updateRunning);
            removeCallbacks(updatePoll);
            if (updateRunning) postDelayed(updatePoll, UPDATE_POLL_MS);
        });
    }

    private void loadSnapshots() {
        net().get("/v1/link/system/snapshots", (o, e) -> {
            if (o == null) {
                snapshotText.setText(e);
                return;
            }
            JSONArray items = o.optJSONArray(Net.ITEMS);
            int n = items == null ? 0 : items.length();
            JSONObject last = n == 0 ? null : items.optJSONObject(n - 1);
            snapshotText.setText(n + " saved" + (last == null ? ""
                    : "\nlast: " + Format.ago(last.optLong("created"), System.currentTimeMillis() / 1000)));
        });
    }

    private void loadTheme() {
        net().get("/v1/link/theme", (o, e) -> {
            if (o == null) return;
            Map<String, String> ld = new LinkedHashMap<String, String>();
            ld.put("auto", "Automatic");
            ld.put("light", "Light");
            ld.put("dark", "Dark");
            choices(lightDark, ld, o.optString("light_dark"), "/v1/link/theme/light-dark", "value");
            Map<String, String> pm = new LinkedHashMap<String, String>();
            pm.put("dynamic", "Wallpaper colors");
            pm.put("fixed", "Fixed color");
            choices(paletteMode, pm, o.optString("palette_mode"), "/v1/link/theme/palette", "mode");
        });
    }

    private void choices(LinearLayout row, Map<String, String> options, String current, final String path,
                         final String field) {
        row.removeAllViews();
        int i = 0;
        for (final Map.Entry<String, String> option : options.entrySet()) {
            TextView chip = ui.chip(app, option.getValue(), option.getKey().equals(current));
            chip.setOnClickListener(v -> net().post(path, Js.obj(field, option.getKey()), (r, e) -> {
                if (e != null) app.toast(e);
                loadTheme();
            }));
            row.addView(chip, ui.weighted(1, 44, ++i < options.size() ? 8 : 0));
        }
    }

    private void loadWalls() {
        net().get("/v1/link/appearance/wallpapers", (o, e) -> {
            walls.removeAllViews();
            if (o == null) {
                walls.addView(ui.label(app, e, 14, ui.p.onSurfaceVariant, false));
                return;
            }
            String current = o.optString("current");
            JSONArray items = o.optJSONArray("items");
            for (int i = 0; items != null && i < items.length(); i++) {
                JSONObject w = items.optJSONObject(i);
                if (w != null && !w.optBoolean("adult")) addWall(w, w.optString("id").equals(current));
            }
        });
    }

    private void addWall(final JSONObject w, boolean current) {
        final String id = w.optString("id");
        FrameLayout box = new FrameLayout(app);
        box.setBackground(ui.rect(current ? ui.p.primary : ui.p.surfaceContainerHigh, 12));
        int pad = ui.dp(current ? 3 : 0);
        box.setPadding(pad, pad, pad, pad);
        final ImageView image = new ImageView(app);
        image.setScaleType(ImageView.ScaleType.CENTER_CROP);
        image.setClipToOutline(true);
        image.setBackground(ui.rect(ui.p.surfaceContainerHigh, 10));
        box.addView(image, new FrameLayout.LayoutParams(-1, -1));
        if (w.optBoolean("preview")) {
            net().image("/v1/link/appearance/wallpapers/" + Uri.encode(id) + "/preview", ui.dp(WALL_W),
                    (Bitmap b, String e) -> {
                        if (b != null) image.setImageBitmap(b);
                    });
        }
        box.setOnClickListener(v -> net().json("POST", "/v1/link/appearance/wallpapers/" + Uri.encode(id) + "/apply",
                null, true, (r, e) -> {
                    if (e != null) app.toast(e);
                    loadWalls();
                }));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(ui.dp(WALL_W), ui.dp(WALL_H));
        lp.rightMargin = ui.dp(10);
        walls.addView(box, lp);
    }

    private void loadAdmin() {
        net().get("/v1/admin", (o, e) -> {
            admin.removeAllViews();
            windows.removeAllViews();
            if (o == null) {
                admin.addView(ui.label(app, e, 14, ui.p.onSurfaceVariant, false));
                return;
            }
            bindActions(o.optJSONArray("actions"));
            bindWindows(o.optJSONArray("windows"));
        });
    }

    private void bindActions(JSONArray actions) {
        String group = null;
        LinearLayout row = null;
        int inRow = 0;
        for (int i = 0; actions != null && i < actions.length(); i++) {
            final JSONObject a = actions.optJSONObject(i);
            if (a == null) continue;
            if (!a.optString("group").equals(group)) {
                if (row != null) pad(row, inRow);
                group = a.optString("group");
                admin.addView(ui.sectionTitle(app, group), ui.below(admin.getChildCount() == 0 ? 0 : 6));
                row = null;
            }
            if (row == null || inRow == 3) {
                row = Ui.row(app);
                admin.addView(row, ui.below(admin.getChildCount() <= 1 ? 0 : 8));
                inRow = 0;
            }
            boolean danger = a.optBoolean("danger");
            LinearLayout t = ui.tile(app, Icons.byName(a.optString("icon")), a.optString("label"),
                    danger ? ui.p.errorContainer : ui.p.surfaceContainerHigh,
                    danger ? ui.p.onErrorContainer : ui.p.onSurface);
            t.setOnClickListener(v -> runAdmin(a));
            row.addView(t, ui.weighted(1, 100, ++inRow < 3 ? 8 : 0));
        }
        if (row != null) pad(row, inRow);
    }

    /** Fills out the last row so the buttons keep their width. */
    private void pad(LinearLayout row, int used) {
        for (int i = used; i < 3; i++) row.addView(new View(app), ui.weighted(1, 100, i < 2 ? 8 : 0));
    }

    private void runAdmin(final JSONObject a) {
        final Runnable go = () -> app.admin(a.optString("id"));
        if (a.isNull("confirm")) go.run();
        else app.overlay().confirm(a.optString("label") + "?", a.optString("confirm"), "Confirm",
                a.optBoolean("danger"), go);
    }

    private void bindWindows(JSONArray list) {
        if (list == null || list.length() == 0) {
            windows.addView(ui.label(app, "No open windows", 15, ui.p.onSurfaceVariant, false));
            return;
        }
        for (int i = 0; i < list.length(); i++) {
            final JSONObject w = list.optJSONObject(i);
            if (w == null) continue;
            LinearLayout row = Ui.row(app);
            row.setBackground(ui.rect(ui.p.surfaceContainerHigh, 14));
            row.setPadding(ui.dp(12), ui.dp(6), ui.dp(6), ui.dp(6));
            LinearLayout text = Ui.column(app);
            text.addView(ui.label(app, w.optString("title"), 14, ui.p.onSurface, true));
            text.addView(ui.label(app, w.optString("class") + "  ·  workspace " + w.optInt("workspace"), 12,
                    ui.p.onSurfaceVariant, false), ui.below(2));
            row.addView(text, new LinearLayout.LayoutParams(0, -2, 1));
            TextView close = ui.iconButton(app, Icons.CLOSE, 40, ui.p.surfaceContainerHighest, ui.p.onSurface);
            close.setOnClickListener(v -> window(w, "window-close", false));
            row.addView(close, new LinearLayout.LayoutParams(ui.dp(40), ui.dp(40)));
            TextView kill = ui.iconButton(app, Icons.CANCEL, 40, ui.p.errorContainer, ui.p.onErrorContainer);
            kill.setOnClickListener(v -> window(w, "window-kill", true));
            LinearLayout.LayoutParams killLp = new LinearLayout.LayoutParams(ui.dp(40), ui.dp(40));
            killLp.leftMargin = ui.dp(6);
            row.addView(kill, killLp);
            windows.addView(row, ui.below(i == 0 ? 0 : 6));
        }
    }

    private void window(final JSONObject w, final String id, boolean kill) {
        final Runnable go = () -> net().post("/v1/admin/run", Js.obj("id", id, "address", w.optString("address")),
                (r, e) -> {
                    if (e != null) app.toast(e);
                    loadAdmin();
                });
        if (!kill) {
            go.run();
            return;
        }
        app.overlay().confirm("Force close?", w.optString("title")
                + "\n\nThe program is terminated immediately and unsaved work is lost.", "Force", true, go);
    }
}
