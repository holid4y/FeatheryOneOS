package one.feathery.panel;

/** Wait between retries after consecutive failures: 1 s, 2, 4, 8, 16, capped at 30 s. */
final class Backoff {
    static final long MIN_MS = 1000;
    static final long MAX_MS = 30000;

    private Backoff() {
    }

    /** failures = how many consecutive failures so far (1 on the first). */
    static long delayMs(int failures) {
        if (failures <= 0) return 0;
        int shift = Math.min(failures - 1, 5);
        return Math.min(MAX_MS, MIN_MS << shift);
    }
}
