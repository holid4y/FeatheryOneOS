package one.feathery.panel;

import android.content.Context;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

/** The screen shown when there is no connection: what to do and when it retries. */
final class OfflineView {
    enum Reason {NO_REPLY, UNAUTHORIZED, UNPAIRED}

    private final Context ctx;
    private final LinearLayout root;
    private final TextView status;
    private final TextView hint;
    private Reason reason = Reason.NO_REPLY;
    private TextView title;
    private long retryAtMs;

    OfflineView(Context context, Palette p) {
        ctx = context;
        Ui ui = new Ui(context, p);
        root = new LinearLayout(context);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setGravity(Gravity.CENTER);
        root.setBackgroundColor(p.surface);
        root.setPadding(ui.dp(48), ui.dp(24), ui.dp(48), ui.dp(24));
        TextView title = ui.text(context, 32, p.onSurface, true);
        title.setGravity(Gravity.CENTER);
        this.title = title;
        status = ui.text(context, 20, p.onSurfaceVariant, false);
        status.setGravity(Gravity.CENTER);
        hint = ui.text(context, 16, p.onSurfaceVariant, false);
        hint.setGravity(Gravity.CENTER);
        root.addView(title, new LinearLayout.LayoutParams(-1, -2));
        LinearLayout.LayoutParams sp = new LinearLayout.LayoutParams(-1, -2);
        sp.topMargin = ui.dp(16);
        root.addView(status, sp);
        LinearLayout.LayoutParams hp = new LinearLayout.LayoutParams(-1, -2);
        hp.topMargin = ui.dp(8);
        root.addView(hint, hp);
    }

    View root() {
        return root;
    }

    /** retryAtMs is in SystemClock.elapsedRealtime() terms. */
    void show(Reason reason, long retryAtMs, long nowMs) {
        this.reason = reason;
        this.retryAtMs = retryAtMs;
        render(nowMs);
    }

    void tick(long nowMs) {
        render(nowMs);
    }

    private void render(long nowMs) {
        long left = retryAtMs - nowMs;
        int seconds = (int) Math.max(0, (left + 999) / 1000);
        title.setText(reason == Reason.UNPAIRED ? R.string.offline_title_unpaired : R.string.offline_title);
        switch (reason) {
            case UNPAIRED:
                status.setText(R.string.offline_unpaired);
                hint.setText(R.string.offline_unpaired_hint);
                break;
            case UNAUTHORIZED:
                status.setText(seconds > 0
                        ? ctx.getString(R.string.offline_unauthorized, seconds)
                        : ctx.getString(R.string.offline_unauthorized_now));
                hint.setText(R.string.offline_unauthorized_hint);
                break;
            default:
                status.setText(seconds > 0
                        ? ctx.getString(R.string.offline_retry, seconds)
                        : ctx.getString(R.string.offline_retrying));
                hint.setText(R.string.offline_retry_hint);
                break;
        }
    }
}
