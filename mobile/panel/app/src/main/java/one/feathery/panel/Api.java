package one.feathery.panel;

import org.json.JSONException;
import org.json.JSONObject;

/** Builds the requests defined by the panel API contract. Does no networking. */
final class Api {
    static final String PLAY_PAUSE = "play-pause";
    static final String NEXT = "next";
    static final String PREVIOUS = "previous";

    private final String token;

    Api(String token) {
        this.token = token;
    }

    /** Negative since = first fetch, without the query. */
    Request state(long since) {
        String path = since < 0 ? "/v1/state" : "/v1/state?since=" + since;
        return new Request("GET", path, token, null, Request.LONG_POLL_TIMEOUT_MS);
    }

    Request media(String action) {
        return post("/v1/media", json().put("action", action));
    }

    Request mic(boolean muted) {
        return post("/v1/mic", json().put("muted", muted));
    }

    Request soundboardPlay(String slot) {
        return post("/v1/soundboard/play", json().put("slot", slot));
    }

    Request soundboardStop() {
        return post("/v1/soundboard/stop", json());
    }

    Request replaySave() {
        return post("/v1/replay/save", json());
    }

    /** Null muted = leave the mute state alone. */
    Request volume(String id, int volume, Boolean muted) {
        Json j = json().put("id", id).put("volume", volume);
        if (muted != null) j.put("muted", muted.booleanValue());
        return post("/v1/volume", j);
    }

    private Request post(String path, Json body) {
        return new Request("POST", path, token, body.toString(), Request.ACTION_TIMEOUT_MS);
    }

    private static Json json() {
        return new Json();
    }

    /** JSONObject wrapper that spares callers the checked exception on every put. */
    private static final class Json {
        private final JSONObject o = new JSONObject();

        Json put(String key, Object value) {
            try {
                o.put(key, value);
            } catch (JSONException e) {
                throw new IllegalArgumentException(e);
            }
            return this;
        }

        @Override
        public String toString() {
            return o.toString();
        }
    }
}
