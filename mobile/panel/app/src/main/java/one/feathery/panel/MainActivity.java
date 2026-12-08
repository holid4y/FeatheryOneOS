package one.feathery.panel;

import android.app.Activity;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.os.BatteryManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.View;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.Toast;

import org.json.JSONObject;

/** The panel's single activity (also the tablet's home screen): the tab rail, the media bar,
 * the offline screen and the confirmation dialogs. Live state comes from the long poll; the rest,
 * from the screens, through {@link Net}. */
public final class MainActivity extends Activity implements Actions.Listener {
    /** Minimum interval between two network searches for the PC. */
    private static final long DISCOVERY_EVERY_MS = 15000;
    /** Consecutive transient errors tolerated before switching to offline (avoids flashing on brief stutters). */
    private static final int OFFLINE_AFTER_ERRORS = 3;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final Battery battery = new Battery(this);
    private final Tick tick = new Tick(this);

    private Settings settings;
    private FrameLayout host;
    private Shell shell;
    private OfflineView offline;
    private Overlay overlay;
    private Palette palette;
    private PanelState lastState;
    private boolean online;
    private boolean started;
    private long lastDiscovery;
    private int transientErrors;

    private Api api;
    private Actions actions;
    private Net net;
    private Poller poller;
    /** Changes with every new poller round, so late deliveries from the previous one are ignored. */
    private int generation;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN);
        settings = new Settings(this);
        settings.saveFrom(getIntent());
        palette = settings.palette();
        configure();
        host = new FrameLayout(this);
        buildViews();
        setContentView(host);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        // The PC reopens the panel on reconnect: port and token may have changed, and the
        // restart resets the growing backoff.
        settings.saveFrom(intent);
        configure();
        if (started) startPolling();
    }

    @Override
    protected void onStart() {
        super.onStart();
        started = true;
        battery.register();
        startPolling();
        main.postDelayed(tick, 1000);
    }

    @Override
    protected void onStop() {
        started = false;
        stopPolling();
        main.removeCallbacks(tick);
        battery.unregister();
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        if (actions != null) actions.shutdown();
        if (net != null) net.shutdown();
        super.onDestroy();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) hideSystemUi();
    }

    /** Back closes the open dialog or the tab's detail view; the panel itself never exits (it is
     * the HOME app). */
    @Override
    public void onBackPressed() {
        if (overlay.isShowing()) overlay.dismiss();
        else if (online) shell.back();
    }

    private void hideSystemUi() {
        getWindow().getDecorView().setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                        | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
    }

    // ------------------------------------------------------------------ what the screens use

    Settings settings() {
        return settings;
    }

    Api api() {
        return api;
    }

    Net net() {
        return net;
    }

    Overlay overlay() {
        return overlay;
    }

    void send(Request r) {
        if (settings.hasToken()) actions.send(r);
    }

    /** An action from the PC's admin catalog. */
    void admin(String id) {
        net.post("/v1/admin/run", Js.obj("id", id), (r, e) -> {
            if (e != null) toast(e);
        });
    }

    /** Request to Link (through the PC, which relays it): `path` without the /v1 prefix. */
    void link(String method, String path, JSONObject body) {
        net.json(method, "/v1/link" + path, body, false, (r, e) -> {
            if (e != null) toast(e);
        });
    }

    void toast(String message) {
        if (started && message != null) Toast.makeText(this, message, Toast.LENGTH_LONG).show();
    }

    // ------------------------------------------------------------------ network

    private void configure() {
        if (actions != null) actions.shutdown();
        if (net != null) net.shutdown();
        api = new Api(settings.token());
        actions = new Actions(new HttpTransport(settings.port(), settings.hosts()), this);
        net = new Net(new HttpTransport(settings.port(), settings.hosts()), settings.token());
    }

    private void startPolling() {
        stopPolling();
        if (!settings.hasToken()) {
            showOffline(OfflineView.Reason.UNPAIRED, 0);
            return;
        }
        generation++;
        transientErrors = 0;
        poller = new Poller(api, new HttpTransport(settings.port(), settings.hosts()),
                new Forward(this, generation));
        poller.start();
        if (!online) showOffline(OfflineView.Reason.NO_REPLY, 0);
    }

    private void stopPolling() {
        generation++;
        if (poller != null) {
            poller.stop();
            poller = null;
        }
    }

    /** Already on the UI thread. */
    private void handleOutcome(PollSession.Outcome o) {
        long now = SystemClock.elapsedRealtime();
        if (o.kind == PollSession.Kind.STATE) {
            transientErrors = 0;
            PanelState s = o.state;
            lastState = s;
            if (!s.palette.equals(palette)) {
                palette = s.palette;
                settings.savePalette(palette);
                buildViews();
            }
            online = true;
            shell.bind(s, now);
            showPanel();
        } else if (o.kind == PollSession.Kind.UNCHANGED) {
            transientErrors = 0;
        } else if (o.isFailure()) {
            boolean unauthorized = o.kind == PollSession.Kind.UNAUTHORIZED;
            if (unauthorized) {
                transientErrors = 0;
                online = false;
                showOffline(OfflineView.Reason.UNAUTHORIZED, o.retryDelayMs);
            } else {
                transientErrors++;
                discover();
                if (!online || transientErrors >= OFFLINE_AFTER_ERRORS) {
                    online = false;
                    showOffline(OfflineView.Reason.NO_REPLY, o.retryDelayMs);
                }
            }
        }
    }

    /** No answer on any address: asks the network whether the PC has another IP. */
    private void discover() {
        long now = SystemClock.elapsedRealtime();
        if (lastDiscovery != 0 && now - lastDiscovery < DISCOVERY_EVERY_MS) return;
        lastDiscovery = now;
        Discovery.search(settings.port(), (ip, port) -> main.post(() -> {
            if (!started || settings.hosts().indexOf(ip) == 0) return;
            settings.addHost(ip);
            configure();
            startPolling();
        }));
    }

    // ------------------------------------------------------------------ screens

    private void buildViews() {
        int tab = settings.tab();
        if (overlay != null) overlay.dismiss();
        host.removeAllViews();
        host.setBackgroundColor(palette.surface);
        Ui ui = new Ui(this, palette);
        shell = new Shell(this, ui, tab);
        offline = new OfflineView(this, palette);
        host.addView(shell.root, new FrameLayout.LayoutParams(-1, -1));
        host.addView(offline.root(), new FrameLayout.LayoutParams(-1, -1));
        overlay = new Overlay(this, host, ui);
        long now = SystemClock.elapsedRealtime();
        if (lastState != null) shell.bind(lastState, now);
        if (online) {
            showPanel();
        } else {
            showOffline(OfflineView.Reason.NO_REPLY, 0);
        }
    }

    private void showPanel() {
        shell.root.setVisibility(View.VISIBLE);
        offline.root().setVisibility(View.GONE);
    }

    private void showOffline(OfflineView.Reason reason, long retryInMs) {
        long now = SystemClock.elapsedRealtime();
        offline.show(reason, now + retryInMs, now);
        shell.root.setVisibility(View.GONE);
        offline.root().setVisibility(View.VISIBLE);
    }

    private void everySecond() {
        long now = SystemClock.elapsedRealtime();
        if (online) shell.tick(now); else offline.tick(now);
        if (started) main.postDelayed(tick, 1000);
    }

    /** Sending thread: moves the message to the UI thread. */
    @Override
    public void onFailure(String message) {
        main.post(() -> toast(message));
    }

    // -------------------------------------------------- helper classes (static)

    private static final class Forward implements Poller.Listener {
        private final MainActivity owner;
        private final int generation;

        Forward(MainActivity owner, int generation) {
            this.owner = owner;
            this.generation = generation;
        }

        @Override
        public void onOutcome(PollSession.Outcome outcome) {
            owner.main.post(() -> {
                if (owner.started && owner.generation == generation) owner.handleOutcome(outcome);
            });
        }
    }

    private static final class Tick implements Runnable {
        private final MainActivity owner;

        Tick(MainActivity owner) {
            this.owner = owner;
        }

        @Override
        public void run() {
            owner.everySecond();
        }
    }

    /** Screen stays on only while the tablet is charging (over USB or from the wall). */
    private static final class Battery extends BroadcastReceiver {
        private final MainActivity owner;

        Battery(MainActivity owner) {
            this.owner = owner;
        }

        void register() {
            Intent sticky = owner.registerReceiver(this,
                    new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
            apply(sticky);
        }

        void unregister() {
            owner.unregisterReceiver(this);
        }

        @Override
        public void onReceive(Context context, Intent intent) {
            apply(intent);
        }

        private void apply(Intent intent) {
            if (intent == null) return;
            int plugged = intent.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0);
            if (Power.keepAwake(plugged)) {
                owner.getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                owner.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
        }
    }
}
