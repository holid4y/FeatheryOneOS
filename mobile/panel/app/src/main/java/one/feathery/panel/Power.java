package one.feathery.panel;

/** Decides whether the screen stays on: only while the tablet is plugged in or on USB. */
final class Power {
    private Power() {
    }

    /** The "plugged" extra of ACTION_BATTERY_CHANGED: 0 = on battery; 1 AC, 2 USB, 4 wireless. */
    static boolean keepAwake(int plugged) {
        return plugged != 0;
    }
}
