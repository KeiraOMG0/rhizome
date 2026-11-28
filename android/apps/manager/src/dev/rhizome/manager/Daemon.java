package dev.rhizome.manager;

import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.graphics.drawable.Drawable;
import android.os.Handler;
import android.os.Looper;

import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.Consumer;

import dev.rhizome.client.DaemonClient;
import dev.rhizome.proto.Protocol.CapabilitiesDescribeRequest;
import dev.rhizome.proto.Protocol.CapabilityList;
import dev.rhizome.proto.Protocol.DiagRequest;
import dev.rhizome.proto.Protocol.GrantDecideRequest;
import dev.rhizome.proto.Protocol.GrantList;
import dev.rhizome.proto.Protocol.GrantRevokeRequest;
import dev.rhizome.proto.Protocol.GrantsListRequest;
import dev.rhizome.proto.Protocol.HelloResponse;
import dev.rhizome.proto.Protocol.LogsReadInfo;
import dev.rhizome.proto.Protocol.LogsReadRequest;
import dev.rhizome.proto.Protocol.ModuleList;
import dev.rhizome.proto.Protocol.ModuleSetEnabledRequest;
import dev.rhizome.proto.Protocol.ModulesListRequest;
import dev.rhizome.proto.Protocol.PerfSnapshot;
import dev.rhizome.proto.Protocol.PerfSnapshotRequest;
import dev.rhizome.proto.Protocol.ProcessList;
import dev.rhizome.proto.Protocol.ProcessListRequest;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;

/** Manager-side calls to the daemon, run off the main thread with results posted back. */
final class Daemon {
    static final String VERSION = "0.9.0";
    /**
     * What the manager asks for. The daemon gives the manager its non-dangerous detected
     * capabilities plus grants.manage; names an older daemon does not know are ignored.
     */
    private static final List<String> CAPS = Arrays.asList("device.read", "grants.manage", "process.read", "logs.read", "network", "performance");
    private static final ExecutorService IO = Executors.newSingleThreadExecutor();
    private static final Handler MAIN = new Handler(Looper.getMainLooper());

    interface Call<T> {
        T run(DaemonClient c) throws Exception;
    }

    interface Done<T> {
        void ok(HelloResponse hello, T result);

        void failed(Exception e);
    }

    interface Ok<T> {
        void ok(HelloResponse hello, T result);
    }

    static <T> Done<T> done(Ok<T> ok, Consumer<Exception> failed) {
        return new Done<T>() {
            @Override
            public void ok(HelloResponse hello, T result) {
                ok.ok(hello, result);
            }

            @Override
            public void failed(Exception e) {
                failed.accept(e);
            }
        };
    }

    /** Opens a manager session (asks for grants.manage), runs {@code call}, closes. */
    static <T> void run(Call<T> call, Done<T> done) {
        IO.execute(() -> {
            try (DaemonClient c = DaemonClient.connect("Rhizome manager", VERSION, CAPS, 10_000)) {
                T r = call.run(c);
                HelloResponse h = c.hello();
                MAIN.post(() -> done.ok(h, r));
            } catch (Exception e) {
                MAIN.post(() -> done.failed(e));
            }
        });
    }

    /** Throws unless the response carries the expected result (e.g. a newer daemon's new arm). */
    private static Response expect(Response r, Response.ResultCase want, String op) throws DaemonClient.DaemonException {
        if (r.getResultCase() != want) {
            throw new DaemonClient.DaemonException("TRANSPORT", op, "unexpected answer from the daemon (" + r.getResultCase() + ")");
        }
        return r;
    }

    static boolean unsupported(Exception e) {
        return e instanceof DaemonClient.DaemonException && "UNSUPPORTED_OPERATION".equals(((DaemonClient.DaemonException) e).code);
    }

    // ---- grants

    static GrantList list(DaemonClient c) throws Exception {
        return expect(c.call("grants.list", Request.newBuilder().setGrantsList(GrantsListRequest.getDefaultInstance())),
                Response.ResultCase.GRANT_LIST, "grants.list").getGrantList();
    }

    static GrantList revoke(DaemonClient c, String pkg) throws Exception {
        return expect(c.call("grants.revoke", Request.newBuilder().setGrantRevoke(GrantRevokeRequest.newBuilder().setPackage(pkg))),
                Response.ResultCase.GRANT_LIST, "grants.revoke").getGrantList();
    }

    static GrantList decide(DaemonClient c, String pendingId, boolean allow, boolean remember) throws Exception {
        GrantDecideRequest d = GrantDecideRequest.newBuilder().setPendingId(pendingId).setAllow(allow).setRemember(remember).build();
        return expect(c.call("grants.decide", Request.newBuilder().setGrantDecide(d)),
                Response.ResultCase.GRANT_LIST, "grants.decide").getGrantList();
    }

    // ---- capabilities

    /** {@code capabilities.describe}, or null when the daemon is too old to have it. */
    static CapabilityList describe(DaemonClient c) throws Exception {
        try {
            return expect(c.call("capabilities.describe",
                    Request.newBuilder().setCapabilitiesDescribe(CapabilitiesDescribeRequest.getDefaultInstance())),
                    Response.ResultCase.CAPABILITY_LIST, "capabilities.describe").getCapabilityList();
        } catch (DaemonClient.DaemonException e) {
            if (unsupported(e)) return null;
            throw e;
        }
    }

    // ---- modules

    static ModuleList modules(DaemonClient c) throws Exception {
        return expect(c.call("modules.list", Request.newBuilder().setModulesList(ModulesListRequest.getDefaultInstance())),
                Response.ResultCase.MODULE_LIST, "modules.list").getModuleList();
    }

    static ModuleList setModuleEnabled(DaemonClient c, String pkg, boolean enabled, List<String> caps, boolean allowRoot) throws Exception {
        String op = enabled ? "modules.enable" : "modules.disable";
        ModuleSetEnabledRequest.Builder b = ModuleSetEnabledRequest.newBuilder().setPackage(pkg).setEnabled(enabled);
        if (enabled) b.addAllCapabilities(caps).setAllowRoot(allowRoot);
        return expect(c.call(op, Request.newBuilder().setModuleSetEnabled(b)), Response.ResultCase.MODULE_LIST, op).getModuleList();
    }

    // ---- processes

    static ProcessList processes(DaemonClient c) throws Exception {
        return expect(c.call("process.list", Request.newBuilder().setProcessList(ProcessListRequest.getDefaultInstance())),
                Response.ResultCase.PROCESS_LIST, "process.list").getProcessList();
    }

    // ---- performance (M6)

    /** {@code perf.snapshot}: one sample over {@code windowMs} with the {@code top} busiest processes. */
    static PerfSnapshot perfSnapshot(DaemonClient c, int windowMs, int top) throws Exception {
        PerfSnapshotRequest r = PerfSnapshotRequest.newBuilder().setWindowMs(windowMs).setTopProcesses(top).build();
        return expect(c.call("perf.snapshot", Request.newBuilder().setPerfSnapshot(r)), Response.ResultCase.PERF_SNAPSHOT, "perf.snapshot").getPerfSnapshot();
    }

    // ---- diagnostics (M5): answered by the daemon's source layer, never by the helper directly

    /** Topics shown by the Device tab, in order, with the result each must carry. */
    static final String[] DIAG_TOPICS = {"security", "battery", "thermal", "display", "storage", "network", "sources"};

    private static Response.ResultCase diagResult(String topic) {
        switch (topic) {
            case "security": return Response.ResultCase.DIAG_SECURITY;
            case "properties": return Response.ResultCase.DIAG_PROPERTIES;
            case "mounts": return Response.ResultCase.DIAG_MOUNTS;
            case "services": return Response.ResultCase.DIAG_SERVICES;
            case "battery": return Response.ResultCase.DIAG_BATTERY;
            case "thermal": return Response.ResultCase.DIAG_THERMAL;
            case "display": return Response.ResultCase.DIAG_DISPLAY;
            case "storage": return Response.ResultCase.DIAG_STORAGE;
            case "network": return Response.ResultCase.DIAG_NETWORK;
            case "sources": return Response.ResultCase.DIAG_SOURCES;
            default: throw new IllegalArgumentException(topic);
        }
    }

    /** {@code diag.<topic>} through the daemon's default source chain. */
    static Response diag(DaemonClient c, String topic) throws Exception {
        String op = "diag." + topic;
        return expect(c.call(op, Request.newBuilder().setDiag(DiagRequest.getDefaultInstance())), diagResult(topic), op);
    }

    /** Every Device-tab topic in one session; each topic's failure is kept on its own. */
    static final class Diagnostics {
        final Map<String, Response> results = new LinkedHashMap<>();
        final Map<String, Exception> errors = new LinkedHashMap<>();

        /** True when the daemon answered none of the topics because it does not know them. */
        boolean tooOld() {
            if (!results.isEmpty() || errors.isEmpty()) return false;
            for (Exception e : errors.values()) if (!unsupported(e)) return false;
            return true;
        }
    }

    static Diagnostics diagnostics(DaemonClient c) throws Exception {
        Diagnostics d = new Diagnostics();
        for (String t : DIAG_TOPICS) {
            try {
                d.results.put(t, diag(c, t));
            } catch (DaemonClient.DaemonException e) {
                d.errors.put(t, e); // the session stays usable after an error response
            }
        }
        return d;
    }

    // ---- logs

    /** The end of one daemon log. */
    static final class LogTail {
        List<String> files = Collections.emptyList();
        long totalBytes;
        long receivedBytes;
        int lines;
        boolean cut; // older lines were left out
        String text = "";
    }

    /** Keeps only the last {@code cap} bytes of what it receives (memory stays bounded). */
    private static final class TailBuffer implements DaemonClient.ChunkConsumer {
        private final int cap;
        private final ByteArrayOutputStream out = new ByteArrayOutputStream();
        long total;
        boolean dropped;

        TailBuffer(int cap) {
            this.cap = cap;
        }

        @Override
        public void accept(byte[] data) {
            total += data.length;
            out.write(data, 0, data.length);
            if (out.size() > 2 * cap) {
                byte[] all = out.toByteArray();
                out.reset();
                out.write(all, all.length - cap, cap);
                dropped = true;
            }
        }

        byte[] bytes() {
            byte[] all = out.toByteArray();
            if (all.length <= cap) return all;
            dropped = true;
            return Arrays.copyOfRange(all, all.length - cap, all.length);
        }
    }

    /** Streams {@code log} (with its rotated copy first) with logs.read and keeps the last lines. */
    static LogTail readLog(DaemonClient c, String log, int maxLines) throws Exception {
        TailBuffer buf = new TailBuffer(256 * 1024);
        Response r = c.callDownload("logs.read",
                Request.newBuilder().setLogsRead(LogsReadRequest.newBuilder().setLog(log).setIncludeBackup(true)), buf);
        LogsReadInfo info = expect(r, Response.ResultCase.LOGS_READ, "logs.read").getLogsRead();
        LogTail t = new LogTail();
        t.files = info.getFilesList();
        t.totalBytes = info.getTotalBytes();
        t.receivedBytes = buf.total;
        String s = new String(buf.bytes(), StandardCharsets.UTF_8);
        if (buf.dropped) {
            int nl = s.indexOf('\n');
            s = nl >= 0 ? s.substring(nl + 1) : s; // first line is partial
            t.cut = true;
        }
        int end = s.length();
        while (end > 0 && (s.charAt(end - 1) == '\n' || s.charAt(end - 1) == '\r')) end--;
        int start = end;
        int lines = end > 0 ? 1 : 0;
        while (start > 0) {
            if (s.charAt(start - 1) == '\n') {
                if (lines == maxLines) {
                    t.cut = true;
                    break;
                }
                lines++;
            }
            start--;
        }
        t.lines = lines;
        t.text = s.substring(start, end);
        return t;
    }

    /** Explains a failure in one line for the UI. */
    static String explain(Exception e) {
        if (e instanceof DaemonClient.DaemonException) {
            DaemonClient.DaemonException d = (DaemonClient.DaemonException) e;
            if ("PERMISSION_DENIED".equals(d.code) && ("handshake".equals(d.operation) || d.operation.isEmpty())) {
                return "The daemon does not trust this app: " + d.reason
                        + "\nIs this the build that matches the installed module?";
            }
            if ("UNSUPPORTED_OPERATION".equals(d.code)) {
                return "The installed Rhizome module does not support " + d.operation + " yet. Update the module.";
            }
            if ("CAPABILITY_UNAVAILABLE".equals(d.code)) {
                return "Not available on this device: " + d.reason;
            }
            return d.code + ": " + d.reason;
        }
        if (e instanceof java.io.IOException) {
            return "Cannot reach the daemon (" + e.getMessage() + ").\nIs the Rhizome module installed and running?";
        }
        return e.toString();
    }

    static CharSequence label(Context ctx, String pkg) {
        try {
            PackageManager pm = ctx.getPackageManager();
            ApplicationInfo ai = pm.getApplicationInfo(pkg, 0);
            return pm.getApplicationLabel(ai);
        } catch (PackageManager.NameNotFoundException e) {
            return pkg;
        }
    }

    static Drawable icon(Context ctx, String pkg) {
        try {
            return ctx.getPackageManager().getApplicationIcon(pkg);
        } catch (PackageManager.NameNotFoundException e) {
            return ctx.getPackageManager().getDefaultActivityIcon();
        }
    }

    private Daemon() {}
}
