package one.feathery.panel;

import java.nio.charset.Charset;

/** A request to featheryd, with everything that goes in the headers and body. */
final class Request {
    static final int LONG_POLL_TIMEOUT_MS = 35000;
    static final int ACTION_TIMEOUT_MS = 5000;

    final String method;
    /** Path with the query, like /v1/state?since=42. */
    final String path;
    final String token;
    /** JSON, or null when there is no body (GET). */
    final String body;
    final int readTimeoutMs;

    Request(String method, String path, String token, String body, int readTimeoutMs) {
        this.method = method;
        this.path = path;
        this.token = token;
        this.body = body;
        this.readTimeoutMs = readTimeoutMs;
    }

    String authorization() {
        return "Bearer " + token;
    }

    byte[] bodyBytes() {
        return body == null ? null : body.getBytes(Charset.forName("UTF-8"));
    }
}
