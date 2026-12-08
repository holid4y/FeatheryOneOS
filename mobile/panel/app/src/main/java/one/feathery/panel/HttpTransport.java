package one.feathery.panel;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.net.Proxy;
import java.net.URL;
import java.util.ArrayList;
import java.util.List;

/** Plain HTTP to the PC: over Wi-Fi, on the IPs the PC sent during pairing, and lastly on
 * 127.0.0.1 (adb reverse, when the cable is plugged in). Switches address only when the connection
 * cannot even open, never in the middle of a response. */
final class HttpTransport implements Transport {
    private static final int MAX_BODY = 1 << 20;
    private static final int CONNECT_MS = 4000;

    private final int port;
    private final List<String> hosts;
    private volatile int preferred;
    private volatile HttpURLConnection current;

    HttpTransport(int port, List<String> lanHosts) {
        this.port = port;
        this.hosts = candidates(lanHosts);
    }

    /** The local network IPs, then the cable's loopback. */
    static List<String> candidates(List<String> lanHosts) {
        List<String> all = new ArrayList<String>(lanHosts);
        if (!all.contains("127.0.0.1")) all.add("127.0.0.1");
        return all;
    }

    /** The address that answered last comes first; the others follow in pairing order. */
    private String reachableHost() throws IOException {
        IOException last = null;
        int start = preferred;
        for (int i = 0; i < hosts.size(); i++) {
            int index = (start + i) % hosts.size();
            Socket probe = new Socket(Proxy.NO_PROXY);
            try {
                probe.connect(new InetSocketAddress(hosts.get(index), port), CONNECT_MS);
                preferred = index;
                return hosts.get(index);
            } catch (IOException e) {
                last = e;
            } finally {
                try {
                    probe.close();
                } catch (IOException ignored) {
                    // the probe only tested the route; closing changes nothing
                }
            }
        }
        throw last != null ? last : new IOException("no PC address");
    }

    @Override
    public Response execute(Request r) throws IOException {
        Fetched f = fetch(r, "application/json", MAX_BODY);
        return new Response(f.status, f.data == null ? "" : new String(f.data, "UTF-8"));
    }

    /** Status and raw body (images); 304/204 come back without a body. */
    static final class Fetched {
        final int status;
        final byte[] data;

        Fetched(int status, byte[] data) {
            this.status = status;
            this.data = data;
        }
    }

    /** Opens a connected HTTP connection to the first host that answers, without a separate probe socket. */
    private HttpURLConnection openConnected(Request r, String accept, byte[] body) throws IOException {
        IOException last = null;
        int start = preferred;
        for (int i = 0; i < hosts.size(); i++) {
            int index = (start + i) % hosts.size();
            URL url = new URL("http://" + hosts.get(index) + ":" + port + r.path);
            HttpURLConnection c = (HttpURLConnection) url.openConnection(Proxy.NO_PROXY);
            current = c;
            try {
                c.setRequestMethod(r.method);
                c.setConnectTimeout(CONNECT_MS);
                c.setReadTimeout(r.readTimeoutMs);
                c.setUseCaches(false);
                c.setInstanceFollowRedirects(false);
                c.setRequestProperty("Authorization", r.authorization());
                c.setRequestProperty("Accept", accept);
                c.setRequestProperty("Connection", "close");
                if (body != null) {
                    c.setDoOutput(true);
                    c.setRequestProperty("Content-Type", "application/json; charset=utf-8");
                    c.setFixedLengthStreamingMode(body.length);
                }
                c.connect();
                preferred = index;
                return c;
            } catch (IOException e) {
                current = null;
                c.disconnect();
                last = e;
            }
        }
        throw last != null ? last : new IOException("no PC address");
    }

    Fetched fetch(Request r, String accept, int maxBody) throws IOException {
        byte[] body = r.bodyBytes();
        HttpURLConnection c = openConnected(r, accept, body);
        try {
            if (body != null) {
                OutputStream out = c.getOutputStream();
                try {
                    out.write(body);
                } finally {
                    out.close();
                }
            }
            int status = c.getResponseCode();
            if (status == 304 || status == 204) return new Fetched(status, null);
            InputStream in = status >= 400 ? c.getErrorStream() : c.getInputStream();
            return new Fetched(status, in == null ? null : readAll(in, maxBody));
        } finally {
            current = null;
            c.disconnect();
        }
    }

    /** http://ip:port of the address that is answering (the video player opens the URL directly). */
    String baseUrl() throws IOException {
        return "http://" + reachableHost() + ":" + port;
    }

    @Override
    public void cancel() {
        HttpURLConnection c = current;
        if (c != null) c.disconnect();
    }

    private static byte[] readAll(InputStream in, int max) throws IOException {
        try {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buf = new byte[4096];
            int n;
            while ((n = in.read(buf)) > 0) {
                out.write(buf, 0, n);
                if (out.size() > max) throw new IOException("response too large");
            }
            return out.toByteArray();
        } finally {
            in.close();
        }
    }
}
