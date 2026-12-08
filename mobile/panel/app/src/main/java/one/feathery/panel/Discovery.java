package one.feathery.panel;

import org.json.JSONObject;

import java.io.IOException;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.nio.charset.Charset;

/** Finds the PC on the local network when its IP has changed: broadcasts a probe to the panel
 * port and waits for the featheryd reply ({"service":"featheryone-panel","port":N}). Only works
 * with network mode enabled on the PC; without it, the panel keeps using the cable. */
final class Discovery {
    interface Found {
        /** On the search thread. */
        void found(String ip, int port);
    }

    static final String PROBE = "FEATHERY-PANEL?";
    static final String SERVICE = "featheryone-panel";
    private static final Charset UTF8 = Charset.forName("UTF-8");
    private static final int WAIT_MS = 1500;

    private Discovery() {
    }

    /** The port from the reply, or -1 if it is not from the panel. */
    static int parseReply(String text) {
        try {
            JSONObject o = new JSONObject(text);
            int port = o.optInt("port", -1);
            return SERVICE.equals(o.optString("service")) && Settings.validPort(port) ? port : -1;
        } catch (Exception e) {
            return -1;
        }
    }

    /** One search, on its own thread (it exits when done). */
    static void search(final int port, final Found found) {
        Thread t = new Thread(() -> {
            DatagramSocket socket = null;
            try {
                socket = new DatagramSocket();
                socket.setBroadcast(true);
                socket.setSoTimeout(WAIT_MS);
                byte[] probe = PROBE.getBytes(UTF8);
                socket.send(new DatagramPacket(probe, probe.length,
                        InetAddress.getByName("255.255.255.255"), port));
                byte[] buf = new byte[256];
                DatagramPacket reply = new DatagramPacket(buf, buf.length);
                socket.receive(reply);
                int answered = parseReply(new String(reply.getData(), 0, reply.getLength(), UTF8));
                if (answered > 0) found.found(reply.getAddress().getHostAddress(), answered);
            } catch (IOException e) {
                // nobody answered: the panel tries again on the next failure
            } finally {
                if (socket != null) socket.close();
            }
        }, "panel-discovery");
        t.setDaemon(true);
        t.start();
    }
}
