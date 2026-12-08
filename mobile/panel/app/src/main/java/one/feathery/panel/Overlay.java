package one.feathery.panel;

import android.view.Gravity;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

/** Boxes drawn over the panel (confirm, type a name, pick an option), using the PC's palette
 * instead of the Android 5 dialogs. One at a time. */
final class Overlay {
    interface Pick {
        void pick(int index);
    }

    private final MainActivity app;
    private final FrameLayout host;
    private Ui ui;
    private View current;

    Overlay(MainActivity app, FrameLayout host, Ui ui) {
        this.app = app;
        this.host = host;
        this.ui = ui;
    }

    void restyle(Ui ui) {
        this.ui = ui;
        dismiss();
    }

    boolean isShowing() {
        return current != null;
    }

    void dismiss() {
        if (current == null) return;
        hideKeyboard(current);
        host.removeView(current);
        current = null;
    }

    /** Shows any view centered, over a dimmed backdrop that closes when tapped. */
    void show(View content, int widthDp) {
        dismiss();
        FrameLayout scrim = new FrameLayout(app);
        scrim.setBackgroundColor(Palette.withAlpha(0xFF000000, 0.55f));
        scrim.setClickable(true);
        scrim.setOnClickListener(v -> dismiss());
        content.setClickable(true);
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(ui.dp(widthDp), -2,
                Gravity.CENTER);
        scrim.addView(content, lp);
        host.addView(scrim, new FrameLayout.LayoutParams(-1, -1));
        current = scrim;
    }

    /** Asks before something that cannot be undone. */
    void confirm(String title, String body, String ok, boolean danger, Runnable onOk) {
        LinearLayout box = box(title, body);
        LinearLayout buttons = Ui.row(app);
        buttons.setGravity(Gravity.END);
        TextView cancel = ui.textButton(app, "Cancel", ui.p.surfaceContainerHigh,
                ui.p.onSurface, 16);
        cancel.setOnClickListener(v -> dismiss());
        int fill = danger ? ui.p.error : ui.p.primary;
        TextView go = ui.textButton(app, ok, fill, Palette.onColor(fill), 16);
        go.setOnClickListener(v -> {
            dismiss();
            onOk.run();
        });
        buttons.addView(cancel, new LinearLayout.LayoutParams(-2, ui.dp(52)));
        LinearLayout.LayoutParams gp = new LinearLayout.LayoutParams(-2, ui.dp(52));
        gp.leftMargin = ui.dp(12);
        buttons.addView(go, gp);
        box.addView(buttons, ui.below(20));
        show(box, 520);
    }

    /** Asks for some text (rename, new folder). Empty input is ignored. */
    void askText(String title, String initial, String ok, Net.Done<String> done) {
        LinearLayout box = box(title, null);
        final EditText field = new EditText(app);
        field.setText(initial);
        field.setSingleLine(true);
        field.setTextColor(ui.p.onSurface);
        field.setTextSize(18);
        field.setBackground(ui.rect(ui.p.surfaceContainerHigh, 12));
        field.setPadding(ui.dp(14), ui.dp(12), ui.dp(14), ui.dp(12));
        field.setImeOptions(EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        box.addView(field, ui.below(4));
        LinearLayout buttons = Ui.row(app);
        buttons.setGravity(Gravity.END);
        TextView cancel = ui.textButton(app, "Cancel", ui.p.surfaceContainerHigh,
                ui.p.onSurface, 16);
        cancel.setOnClickListener(v -> dismiss());
        TextView go = ui.textButton(app, ok, ui.p.primary, ui.p.onPrimary, 16);
        Runnable submit = () -> {
            String text = field.getText().toString().trim();
            if (text.isEmpty()) return;
            dismiss();
            done.done(text, null);
        };
        go.setOnClickListener(v -> submit.run());
        field.setOnEditorActionListener((v, id, e) -> {
            submit.run();
            return true;
        });
        buttons.addView(cancel, new LinearLayout.LayoutParams(-2, ui.dp(52)));
        LinearLayout.LayoutParams gp = new LinearLayout.LayoutParams(-2, ui.dp(52));
        gp.leftMargin = ui.dp(12);
        buttons.addView(go, gp);
        box.addView(buttons, ui.below(20));
        show(box, 560);
        field.requestFocus();
        field.selectAll();
        field.post(() -> ((InputMethodManager) app.getSystemService(MainActivity.INPUT_METHOD_SERVICE))
                .showSoftInput(field, InputMethodManager.SHOW_IMPLICIT));
    }

    /** A list of options; the chosen one is passed to `pick`. */
    void menu(String title, String[] options, String[] icons, Pick pick) {
        LinearLayout box = box(title, null);
        for (int i = 0; i < options.length; i++) {
            final int index = i;
            LinearLayout item = Ui.row(app);
            item.setPadding(ui.dp(12), 0, ui.dp(12), 0);
            if (icons != null && icons[i] != null) {
                item.addView(ui.icon(app, icons[i], 24, ui.p.onSurfaceVariant, false),
                        new LinearLayout.LayoutParams(ui.dp(36), -2));
            }
            item.addView(ui.label(app, options[i], 17, ui.p.onSurface, false));
            ui.makeButton(item, ui.p.surfaceContainerHigh, 14);
            item.setOnClickListener(v -> {
                dismiss();
                pick.pick(index);
            });
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, ui.dp(56));
            lp.topMargin = ui.dp(6);
            box.addView(item, lp);
        }
        show(box, 440);
    }

    private LinearLayout box(String title, String body) {
        LinearLayout box = Ui.column(app);
        box.setBackground(ui.rect(ui.p.surfaceContainer, 24));
        box.setPadding(ui.dp(24), ui.dp(22), ui.dp(24), ui.dp(20));
        TextView t = ui.ellipsized(app, 22, ui.p.onSurface, true, 2);
        t.setText(title);
        box.addView(t);
        if (body != null && !body.isEmpty()) {
            TextView b = ui.text(app, 16, ui.p.onSurfaceVariant, false);
            b.setText(body);
            b.setLineSpacing(0, 1.2f);
            box.addView(b, ui.below(12));
        }
        return box;
    }

    private void hideKeyboard(View v) {
        InputMethodManager imm =
                (InputMethodManager) app.getSystemService(MainActivity.INPUT_METHOD_SERVICE);
        imm.hideSoftInputFromWindow(v.getWindowToken(), 0);
    }
}
