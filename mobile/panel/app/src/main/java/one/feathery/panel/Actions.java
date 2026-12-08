package one.feathery.panel;

import java.io.IOException;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadFactory;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/** Sends actions (POST) on a single thread, in the order they were tapped. */
final class Actions {
    interface Listener {
        /** Called on the sending thread. */
        void onFailure(String message);
    }

    private static final class Factory implements ThreadFactory {
        @Override
        public Thread newThread(Runnable r) {
            Thread t = new Thread(r, "panel-actions");
            t.setDaemon(true);
            return t;
        }
    }

    private static final class Job implements Runnable {
        private final Transport transport;
        private final Request request;
        private final Listener listener;

        Job(Transport transport, Request request, Listener listener) {
            this.transport = transport;
            this.request = request;
            this.listener = listener;
        }

        @Override
        public void run() {
            try {
                Response r = transport.execute(request);
                if (r.status >= 400) listener.onFailure(failureText(r));
            } catch (IOException e) {
                listener.onFailure("No connection to the PC.");
            }
        }
    }

    private final Transport transport;
    private final Listener listener;
    private final ThreadPoolExecutor executor;

    Actions(Transport transport, Listener listener) {
        this.transport = transport;
        this.listener = listener;
        executor = new ThreadPoolExecutor(1, 1, 10, TimeUnit.SECONDS,
                new LinkedBlockingQueue<Runnable>(), new Factory());
        // The thread goes away when the panel sits idle.
        executor.allowCoreThreadTimeOut(true);
    }

    void send(Request request) {
        executor.execute(new Job(transport, request, listener));
    }

    void shutdown() {
        executor.shutdownNow();
    }

    /** Text to show when the server rejects the action. */
    static String failureText(Response r) {
        if (r.status == 401) return "The PC did not recognize this tablet.";
        if (r.status == 429) return "Slow down, the PC is getting too many taps.";
        return r.errorMessage("Request failed (error " + r.status + ").");
    }
}
