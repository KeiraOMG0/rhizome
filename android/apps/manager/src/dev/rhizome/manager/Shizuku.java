package dev.rhizome.manager;

import dev.rhizome.client.DaemonClient;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.ShizukuApp;
import dev.rhizome.proto.Protocol.ShizukuAppList;
import dev.rhizome.proto.Protocol.ShizukuAppsRequest;
import dev.rhizome.proto.Protocol.ShizukuCoexistRequest;
import dev.rhizome.proto.Protocol.ShizukuCoexistence;
import dev.rhizome.proto.Protocol.ShizukuDecideRequest;
import dev.rhizome.proto.Protocol.ShizukuEnableRequest;
import dev.rhizome.proto.Protocol.ShizukuServerInfo;
import dev.rhizome.proto.Protocol.ShizukuSetRequest;
import dev.rhizome.proto.Protocol.ShizukuStatus;
import dev.rhizome.proto.Protocol.ShizukuStatusRequest;

/**
 * Daemon calls for Shizuku API compatibility (docs/SHIZUKU.md). All of them are grant
 * management (grants.manage, which the manager session holds); each checks it first so a
 * refusal comes with the equivalent CLI command.
 */
final class Shizuku {
    private Shizuku() {}

    private static Response call(DaemonClient c, String op, Request.Builder b, Response.ResultCase want, String cli) throws Exception {
        Daemon.need(c, "grants.manage", op, cli);
        Response r = c.call(op, b);
        if (r.getResultCase() != want) throw new DaemonClient.DaemonException("TRANSPORT", op, "unexpected answer from the daemon (" + r.getResultCase() + ")");
        return r;
    }

    static ShizukuStatus status(DaemonClient c) throws Exception {
        return call(c, "shizuku.status", Request.newBuilder().setShizukuStatus(ShizukuStatusRequest.getDefaultInstance()), Response.ResultCase.SHIZUKU_STATUS, "rhizome shizuku status").getShizukuStatus();
    }

    static ShizukuStatus setEnabled(DaemonClient c, boolean on) throws Exception {
        String op = on ? "shizuku.enable" : "shizuku.disable";
        return call(c, op, Request.newBuilder().setShizukuEnable(ShizukuEnableRequest.getDefaultInstance()), Response.ResultCase.SHIZUKU_STATUS, "rhizome shizuku " + (on ? "enable" : "disable")).getShizukuStatus();
    }

    static ShizukuAppList apps(DaemonClient c) throws Exception {
        return call(c, "shizuku.apps", Request.newBuilder().setShizukuApps(ShizukuAppsRequest.getDefaultInstance()), Response.ResultCase.SHIZUKU_APPS, "rhizome shizuku apps").getShizukuApps();
    }

    /** {@code verb}: allow | deny | revoke. */
    static ShizukuAppList set(DaemonClient c, String verb, String pkg, String level) throws Exception {
        String cli = "rhizome shizuku " + verb + " " + pkg + ("allow".equals(verb) && "root".equals(level) ? " --root --confirm" : "");
        ShizukuSetRequest r = ShizukuSetRequest.newBuilder().setPackage(pkg).setLevel(level == null ? "" : level).build();
        return call(c, "shizuku." + verb, Request.newBuilder().setShizukuSet(r), Response.ResultCase.SHIZUKU_APPS, cli).getShizukuApps();
    }

    static ShizukuAppList decide(DaemonClient c, String pendingId, boolean allow, String level, boolean remember) throws Exception {
        ShizukuDecideRequest r = ShizukuDecideRequest.newBuilder().setPendingId(pendingId).setAllow(allow).setLevel(level).setRemember(remember).build();
        return call(c, "shizuku.decide", Request.newBuilder().setShizukuDecide(r), Response.ResultCase.SHIZUKU_APPS, "").getShizukuApps();
    }

    /** Coexistence with the Shizuku app / Sui: global {@code mode} ("auto" | "always"), or with
     *  {@code pkg}, whether Rhizome serves that app even while they are active. */
    static ShizukuStatus coexist(DaemonClient c, String mode, String pkg, boolean rhizomeServes) throws Exception {
        ShizukuCoexistRequest.Builder r = ShizukuCoexistRequest.newBuilder();
        String cli;
        if (pkg != null) {
            r.setPackage(pkg).setRhizomeServes(rhizomeServes);
            cli = "rhizome shizuku prefer " + pkg + (rhizomeServes ? "" : " --off");
        } else {
            r.setMode(mode == null ? "" : mode);
            cli = "rhizome shizuku mode" + (mode == null ? "" : " " + mode);
        }
        return call(c, "shizuku.coexist", Request.newBuilder().setShizukuCoexist(r), Response.ResultCase.SHIZUKU_STATUS, cli).getShizukuStatus();
    }

    /** One line about the Shizuku app and Sui. */
    static String describeOthers(ShizukuCoexistence c) {
        String shizuku = c.getShizukuRunning() ? "running (pid " + c.getShizukuPid() + ")" : c.getShizukuInstalled() ? "installed, not running" : "not installed";
        String sui = c.getSuiActive() ? "active" : c.getSuiInstalled() ? "installed" : "not installed";
        return "Shizuku app: " + shizuku + "; Sui: " + sui;
    }

    /** Whether the Shizuku app or Sui is on this device (the coexistence controls matter). */
    static boolean othersPresent(ShizukuCoexistence c) {
        return c.getShizukuInstalled() || c.getSuiInstalled() || c.getSuiActive();
    }

    /** Whether the shell level can be chosen (its server is not known to be impossible here). */
    static boolean shellUsable(ShizukuStatus s) {
        for (ShizukuServerInfo i : s.getServersList()) if (i.getLevel().equals("shell")) return !i.getState().equals("unavailable");
        return false;
    }

    static String describe(ShizukuApp a) {
        switch (a.getState()) {
            case "allowed": return "Allowed (" + a.getLevel() + ")";
            case "denied": return "Denied (remembered)";
            case "pending": return "Waiting for approval";
            case "signer_changed": return "Signing key changed: approval no longer applies";
            default: return "Not decided yet";
        }
    }
}
