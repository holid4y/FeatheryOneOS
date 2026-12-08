package one.feathery.panel;

import java.io.IOException;

/**
 * Long-poll rules, with no network and no thread: keeps the last seen version and counts
 * failures. 200 with a state = new state; 304 = nothing changed, ask again right away; 401,
 * any other status or a network error = failure, with a growing delay.
 */
final class PollSession {
    enum Kind {STATE, UNCHANGED, UNAUTHORIZED, ERROR}

    static final class Outcome {
        final Kind kind;
        final PanelState state;
        /** How long to wait before the next request (0 = now). */
        final long retryDelayMs;

        Outcome(Kind kind, PanelState state, long retryDelayMs) {
            this.kind = kind;
            this.state = state;
            this.retryDelayMs = retryDelayMs;
        }

        boolean isFailure() {
            return kind == Kind.UNAUTHORIZED || kind == Kind.ERROR;
        }
    }

    private final Api api;
    private long since = -1;
    private int failures;

    PollSession(Api api) {
        this.api = api;
    }

    Request nextRequest() {
        return api.state(since);
    }

    long since() {
        return since;
    }

    Outcome onResponse(Response r) {
        if (r.status == 304) {
            failures = 0;
            return new Outcome(Kind.UNCHANGED, null, 0);
        }
        if (r.status == 401) return failure(Kind.UNAUTHORIZED);
        if (r.status == 200) {
            try {
                PanelState state = PanelState.parse(r.body);
                since = state.version;
                failures = 0;
                return new Outcome(Kind.STATE, state, 0);
            } catch (Exception e) {
                return failure(Kind.ERROR);
            }
        }
        return failure(Kind.ERROR);
    }

    Outcome onFailure(IOException e) {
        return failure(Kind.ERROR);
    }

    private Outcome failure(Kind kind) {
        failures++;
        // Drop the version: once the server is back, the first response comes immediately
        // (it may have restarted and reset its counter).
        since = -1;
        return new Outcome(kind, null, Backoff.delayMs(failures));
    }
}
