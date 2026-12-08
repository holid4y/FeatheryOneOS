package one.feathery.panel;

import android.widget.FrameLayout;

/** A panel tab. It receives every new PC state and is notified when it appears (to fetch what
 * the state does not carry, such as clips and files). */
abstract class Screen extends FrameLayout {
    final MainActivity app;
    final Ui ui;

    Screen(MainActivity app, Ui ui) {
        super(app);
        this.app = app;
        this.ui = ui;
    }

    void bind(PanelState s) {
    }

    /** The tab has just appeared. */
    void shown() {
    }

    /** Once per second, while the tab is visible. */
    void tick(long now) {
    }

    /** Back (tablet button): true if the tab handled it (closed a detail, went up a folder). */
    boolean back() {
        return false;
    }

    Net net() {
        return app.net();
    }
}
