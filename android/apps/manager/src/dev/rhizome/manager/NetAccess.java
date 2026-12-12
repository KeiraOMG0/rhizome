package dev.rhizome.manager;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.DialogInterface;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkInfo;
import android.net.Uri;
import android.provider.Settings;
import android.widget.Button;

/**
 * Blocked network access (docs/MANAGER.md "Blocked network access"). When a user-initiated HTTPS
 * request (update check, store) fails to connect, this checks whether Android blocks this app's
 * network, e.g. a ROM's per-app "Network access" switch (LineageOS-style uid policy
 * POLICY_REJECT_ALL), and then offers to switch that block off through the root daemon
 * ({@code manager.network.allow}, this app only), or explains where to turn it on.
 *
 * <p>Local check (ACCESS_NETWORK_STATE): {@link ConnectivityManager#getActiveNetwork()} "will
 * return null when there is no default network, or when the default network is blocked", and
 * {@link ConnectivityManager#getActiveNetworkInfo()} reports {@link NetworkInfo.DetailedState#BLOCKED}
 * for a blocked app (https://developer.android.com/reference/android/net/ConnectivityManager#getActiveNetwork(),
 * https://developer.android.com/reference/android/net/NetworkInfo.DetailedState#BLOCKED). So:
 * BLOCKED, or no active network while a validated internet network exists, means blocked for
 * this app. The daemon's answer (the uid policy itself) is checked too.
 */
final class NetAccess {
    static final String BLOCKED_TEXT = "Android is blocking network access for Rhizome Manager. Turn it on in App info › "
            + "Mobile data & Wi‑Fi (on some ROMs: 'Network access'), or check a firewall app. The PC CLI "
            + "(`rhizome update check`) is not affected.";
    static final String ASK_TEXT = "Android is blocking network access for Rhizome Manager. Allow it? Rhizome will switch "
            + "the ROM's per-app network block off for this app only.";

    private NetAccess() {}

    /** The request could not reach the server at all (DNS, connect): support/NetErrors. */
    static boolean connectFailure(Throwable e) {
        return dev.rhizome.manager.support.NetErrors.connectFailure(e);
    }

    /** Whether Android reports this app's network as blocked right now. */
    @SuppressWarnings("deprecation") // getActiveNetworkInfo / getAllNetworks: still the documented way to see BLOCKED on API 29-36
    static boolean blockedByAndroid(Context c) {
        ConnectivityManager cm = c.getSystemService(ConnectivityManager.class);
        if (cm == null) return false;
        try {
            NetworkInfo ni = cm.getActiveNetworkInfo();
            if (ni != null && ni.getDetailedState() == NetworkInfo.DetailedState.BLOCKED) return true;
            if (cm.getActiveNetwork() == null) {
                for (Network n : cm.getAllNetworks()) {
                    NetworkCapabilities nc = cm.getNetworkCapabilities(n);
                    if (nc != null && nc.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                            && nc.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)) return true;
                }
            }
        } catch (RuntimeException e) {
            return false; // no ACCESS_NETWORK_STATE (older build) or a framework quirk: unknown
        }
        return false;
    }

    /**
     * After a failed user-initiated fetch: if the network is blocked for this app, ask to allow it
     * (daemon) or explain; otherwise {@code fallback} shows the usual error. {@code retry} runs
     * again after the block was removed. Main thread.
     */
    static void handle(Activity a, Throwable e, Runnable retry, Runnable fallback) {
        if (!connectFailure(e)) {
            fallback.run();
            return;
        }
        boolean local = blockedByAndroid(a);
        Daemon.run(Daemon::networkGet, Daemon.done((h, n) -> {
            if (Ui.gone(a)) return;
            if (n != null && n.getBlockedByPolicy()) ask(a, retry);
            else if (local) blocked(a, "No network access", BLOCKED_TEXT);
            else fallback.run();
        }, x -> {
            if (Ui.gone(a)) return;
            if (local) blocked(a, "No network access", BLOCKED_TEXT);
            else fallback.run();
        }));
    }

    /**
     * The explanation with a way out: "App info" opens this app's system settings page, where the
     * network switches are (stock: Mobile data & Wi-Fi; some ROMs: Network access).
     */
    private static void blocked(Activity a, String title, String message) {
        if (Ui.gone(a)) return;
        new AlertDialog.Builder(a).setTitle(title).setMessage(message)
                .setNeutralButton("App info", (x, w) -> openAppInfo(a))
                .setPositiveButton("OK", null).show();
    }

    /** This app's App info page (no permission needed); a toast when the ROM has none. */
    static void openAppInfo(Activity a) {
        try {
            a.startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + a.getPackageName())));
        } catch (ActivityNotFoundException e) {
            Ui.toast(a, "No App info screen on this device: open Settings › Apps › Rhizome");
        }
    }

    private static void ask(Activity a, Runnable retry) {
        AlertDialog d = new AlertDialog.Builder(a)
                .setTitle("Network access blocked")
                .setMessage(ASK_TEXT)
                .setNegativeButton("Not now", null)
                .setPositiveButton("Allow", (x, w) -> allow(a, retry))
                .create();
        d.setOnShowListener(x -> {
            Button ok = d.getButton(DialogInterface.BUTTON_POSITIVE);
            ok.setFilterTouchesWhenObscured(true); // no tapjacking of the Allow button
        });
        d.show();
    }

    private static void allow(Activity a, Runnable retry) {
        Daemon.run(Daemon::networkAllow, Daemon.done((h, n) -> {
            if (Ui.gone(a)) return;
            if (n.getBlockedByPolicy()) {
                blocked(a, "Still blocked", "The block could not be removed (" + n.getNote() + ").\n\n" + BLOCKED_TEXT);
                return;
            }
            Ui.toast(a, "Network access allowed for Rhizome Manager");
            retry.run();
        }, x -> {
            if (Ui.gone(a)) return;
            blocked(a, "No network access", BLOCKED_TEXT + "\n\n(Could not change it through the daemon: " + x.getMessage() + ")");
        }));
    }
}
