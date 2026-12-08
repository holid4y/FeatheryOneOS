package one.feathery.panel;

import java.io.IOException;

/** Single long-poll thread: requests, delivers the result and waits after a failure. */
final class Poller implements Runnable {
    interface Listener {
        /** Called on the poller thread; the receiver hands off to the UI thread. */
        void onOutcome(PollSession.Outcome outcome);
    }

    interface Sleeper {
        void sleep(long ms) throws InterruptedException;
    }

    private static final class RealSleeper implements Sleeper {
        @Override
        public void sleep(long ms) throws InterruptedException {
            Thread.sleep(ms);
        }
    }

    private final PollSession session;
    private final Transport transport;
    private final Listener listener;
    private final Sleeper sleeper;
    private volatile boolean stopped;
    private volatile Thread thread;

    Poller(Api api, Transport transport, Listener listener) {
        this(api, transport, listener, new RealSleeper());
    }

    Poller(Api api, Transport transport, Listener listener, Sleeper sleeper) {
        this.session = new PollSession(api);
        this.transport = transport;
        this.listener = listener;
        this.sleeper = sleeper;
    }

    void start() {
        Thread t = new Thread(this, "panel-poll");
        t.setDaemon(true);
        thread = t;
        t.start();
    }

    void stop() {
        stopped = true;
        transport.cancel();
        Thread t = thread;
        if (t != null) t.interrupt();
    }

    @Override
    public void run() {
        while (!stopped) {
            PollSession.Outcome outcome;
            try {
                outcome = session.onResponse(transport.execute(session.nextRequest()));
            } catch (IOException e) {
                outcome = session.onFailure(e);
            }
            if (stopped) return;
            if (outcome.kind != PollSession.Kind.UNCHANGED) listener.onOutcome(outcome);
            if (outcome.retryDelayMs > 0) {
                try {
                    sleeper.sleep(outcome.retryDelayMs);
                } catch (InterruptedException e) {
                    return;
                }
            }
        }
    }
}
