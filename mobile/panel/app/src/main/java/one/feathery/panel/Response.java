package one.feathery.panel;

import org.json.JSONObject;

/** HTTP response: status and body (empty on 304). */
final class Response {
    final int status;
    final String body;

    Response(int status, String body) {
        this.status = status;
        this.body = body == null ? "" : body;
    }

    /** The server error's "message", or the given fallback when there is none. */
    String errorMessage(String fallback) {
        try {
            String m = Js.str(new JSONObject(body), "message");
            if (m != null && !m.isEmpty()) return m;
        } catch (Exception e) {
            // body is not JSON: use the fallback text
        }
        return fallback;
    }
}
