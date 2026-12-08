package one.feathery.panel;

import java.io.IOException;

/** Carries the request to featheryd (real HTTP, or a fake in tests). */
interface Transport {
    Response execute(Request request) throws IOException;

    /** Aborts the request in flight, if any (unblocks the long-poll on stop). */
    void cancel();
}
