package dev.rhizome.manager;

import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.graphics.drawable.Drawable;
import android.os.Handler;
import android.os.Looper;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.Consumer;

import com.google.protobuf.ByteString;

import dev.rhizome.client.Capabilities;
import dev.rhizome.client.DaemonClient;
import dev.rhizome.client.DelimitedReader;
import dev.rhizome.proto.Protocol.AppDetail;
import dev.rhizome.proto.Protocol.AppInfoRequest;
import dev.rhizome.proto.Protocol.AppInstallRequest;
import dev.rhizome.proto.Protocol.AppList;
import dev.rhizome.proto.Protocol.AppOpResult;
import dev.rhizome.proto.Protocol.AppPermissionSetRequest;
import dev.rhizome.proto.Protocol.AppSetEnabledRequest;
import dev.rhizome.proto.Protocol.AppStopRequest;
import dev.rhizome.proto.Protocol.AppStorage;
import dev.rhizome.proto.Protocol.AppStorageRequest;
import dev.rhizome.proto.Protocol.AppUninstallRequest;
import dev.rhizome.proto.Protocol.AppsListRequest;
import dev.rhizome.proto.Protocol.CapabilitiesDescribeRequest;
import dev.rhizome.proto.Protocol.CapabilityInfo;
import dev.rhizome.proto.Protocol.CapabilityList;
import dev.rhizome.proto.Protocol.DiagRequest;
import dev.rhizome.proto.Protocol.DiagSourcesSetRequest;
import dev.rhizome.proto.Protocol.FileList;
import dev.rhizome.proto.Protocol.FilePullInfo;
import dev.rhizome.proto.Protocol.FileStat;
import dev.rhizome.proto.Protocol.FsChmodRequest;
import dev.rhizome.proto.Protocol.FsChownRequest;
import dev.rhizome.proto.Protocol.FsListRequest;
import dev.rhizome.proto.Protocol.FsMkdirRequest;
import dev.rhizome.proto.Protocol.FsPullRequest;
import dev.rhizome.proto.Protocol.FsPushRequest;
import dev.rhizome.proto.Protocol.FsRemoveRequest;
import dev.rhizome.proto.Protocol.FsRenameRequest;
import dev.rhizome.proto.Protocol.FsStatRequest;
import dev.rhizome.proto.Protocol.FsWriteResult;
import dev.rhizome.proto.Protocol.GrantDecideRequest;
import dev.rhizome.proto.Protocol.GrantList;
import dev.rhizome.proto.Protocol.GrantRevokeRequest;
import dev.rhizome.proto.Protocol.GrantsListRequest;
import dev.rhizome.proto.Protocol.HelloResponse;
import dev.rhizome.proto.Protocol.LogsReadInfo;
import dev.rhizome.proto.Protocol.LogsReadRequest;
import dev.rhizome.proto.Protocol.ManagerAdvanced;
import dev.rhizome.proto.Protocol.ManagerAdvancedGetRequest;
import dev.rhizome.proto.Protocol.ManagerAdvancedSetRequest;
import dev.rhizome.proto.Protocol.ModuleCall;
import dev.rhizome.proto.Protocol.ModuleList;
import dev.rhizome.proto.Protocol.ModuleSetEnabledRequest;
import dev.rhizome.proto.Protocol.ModulesListRequest;
import dev.rhizome.proto.Protocol.PerfSnapshot;
import dev.rhizome.proto.Protocol.PerfSnapshotRequest;
import dev.rhizome.proto.Protocol.PerfStreamRequest;
import dev.rhizome.proto.Protocol.PerfTraceInfo;
import dev.rhizome.proto.Protocol.PerfTraceRequest;
import dev.rhizome.proto.Protocol.ProcessDetail;
import dev.rhizome.proto.Protocol.ProcessInfoRequest;
import dev.rhizome.proto.Protocol.ProcessList;
import dev.rhizome.proto.Protocol.ProcessListRequest;
import dev.rhizome.proto.Protocol.ProcessSignalRequest;
import dev.rhizome.proto.Protocol.ProcessSignalResult;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.SourceList;

/**
 * Manager-side calls to the daemon, run off the main thread with results posted back.
 *
 * Capabilities: every session asks for {@link #CAPS} (non-dangerous ones plus grants.manage,
 * which the daemon gives the manager when its signing certificate matches). An action that
 * needs a dangerous capability asks for it by name for that session only (like the CLI, which
 * requests files.write only for write commands) and checks with {@link #need} that the daemon
 * granted it before sending anything; the daemon decides, the manager never assumes.
 *
 * The daemon grants those dangerous capabilities only while manager advanced mode is on and
 * lists them (More › Advanced mode, or {@code rhizome manager advanced on} from a computer);
 * otherwise the action stops with {@link NotGranted} before anything is sent.
 */
final class Daemon {
    static final String VERSION = dev.rhizome.client.RhizomeVersion.NAME; // from version.env (generated)
    /** What every manager session asks for; names an older daemon does not know are ignored. */
    static final List<String> CAPS = Collections.unmodifiableList(Arrays.asList(
            "device.read", "grants.manage", "process.read", "logs.read", "network", "performance",
            "packages.read", "files.read", "boot.read"));
    /** Dangerous capabilities the manager's actions may ask for (one session at a time). */
    static final List<String> DANGEROUS = Collections.unmodifiableList(Arrays.asList(
            "packages.manage", "files.write", "process.control", "system.control", "kernel.interface", "rescue", "backup", "terminal", "terminal.root"));
    /** The handshake: a daemon that runs answers at once. */
    static final int CONNECT_MS = 10_000;
    /** One call: longer than the daemon waits for its framework helper (60 s, helper.rs), so a
     * slow phone gets the daemon's answer and not a failure for something that then succeeds. */
    static final int TIMEOUT_MS = 70_000;
    /** Listing apps loads every label; installs run dexopt (the CLI waits as long). */
    static final int SLOW_MS = 90_000;

    private static final ExecutorService IO = Executors.newFixedThreadPool(5);
    /** Long, cancellable jobs (streams, uploads, live views): never block the short calls. */
    private static final ExecutorService LONG = Executors.newCachedThreadPool();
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

    /** {@link #CAPS} plus {@code extra}. */
    static List<String> caps(String... extra) {
        List<String> l = new ArrayList<>(CAPS);
        l.addAll(Arrays.asList(extra));
        return l;
    }

    static void post(Runnable r) {
        MAIN.post(r);
    }

    /** A manager session: {@link #CONNECT_MS} for the handshake, then {@code timeoutMs} per answer. */
    static DaemonClient connect(List<String> caps, int timeoutMs) throws java.io.IOException, DaemonClient.DaemonException {
        DaemonClient c = DaemonClient.connect("Rhizome manager", VERSION, caps, Math.min(CONNECT_MS, timeoutMs));
        try {
            c.setReadTimeout(timeoutMs);
            return c;
        } catch (java.io.IOException | RuntimeException e) {
            c.close();
            throw e;
        }
    }

    /** Opens a manager session (asks for {@link #CAPS}), runs {@code call}, closes. */
    static <T> void run(Call<T> call, Done<T> done) {
        run(CAPS, TIMEOUT_MS, call, done);
    }

    static <T> void run(List<String> caps, int timeoutMs, Call<T> call, Done<T> done) {
        IO.execute(() -> {
            try (DaemonClient c = connect(caps, timeoutMs)) {
                T r = call.run(c);
                HelloResponse h = c.hello();
                MAIN.post(() -> done.ok(h, r));
            } catch (Exception e) {
                MAIN.post(() -> done.failed(e));
            }
        });
    }

    /** The user cancelled a job (its connection was closed). */
    static final class Cancelled extends Exception {
        private static final long serialVersionUID = 1L;

        Cancelled() {
            super("cancelled");
        }
    }

    /**
     * A long-running session that can be cancelled from the main thread: cancelling closes the
     * connection, which ends a download or upload stream (the daemon discards a partial upload
     * and stops a perf.stream / perf.trace).
     */
    static final class Job {
        private volatile DaemonClient client;
        private volatile boolean cancelled;

        void cancel() {
            cancelled = true;
            DaemonClient c = client;
            if (c != null) c.close();
        }

        boolean cancelled() {
            return cancelled;
        }
    }

    static <T> Job job(List<String> caps, int timeoutMs, Call<T> call, Done<T> done) {
        Job job = new Job();
        LONG.execute(() -> {
            try (DaemonClient c = connect(caps, timeoutMs)) {
                job.client = c;
                if (job.cancelled) throw new Cancelled();
                T r = call.run(c);
                if (job.cancelled) throw new Cancelled();
                HelloResponse h = c.hello();
                MAIN.post(() -> done.ok(h, r));
            } catch (Exception e) {
                Exception x = job.cancelled ? new Cancelled() : e;
                MAIN.post(() -> done.failed(x));
            }
        });
        return job;
    }

    /** Throws unless the response carries the expected result (e.g. a newer daemon's new arm). */
    private static Response expect(Response r, Response.ResultCase want, String op) throws DaemonClient.DaemonException {
        if (r.getResultCase() != want) {
            throw new DaemonClient.DaemonException("TRANSPORT", op, "unexpected answer from the daemon (" + r.getResultCase() + ")");
        }
        return r;
    }

    /**
     * The daemon does not know the operation (an older module). Not every UNSUPPORTED_OPERATION
     * means that: a diagnostics source that does not serve a topic (e.g. sysfs for display)
     * answers it too, with its own reason, which is then shown as it is.
     */
    static boolean unsupported(Exception e) {
        return e instanceof DaemonClient.DaemonException && "UNSUPPORTED_OPERATION".equals(((DaemonClient.DaemonException) e).code)
                && dev.rhizome.manager.support.Requests.unknownOperation(((DaemonClient.DaemonException) e).reason);
    }

    /** No answer in time: whatever was asked may still happen, so callers re-read the state. */
    static boolean timedOut(Exception e) {
        return dev.rhizome.manager.support.NetErrors.readTimeout(e) || "TIMEOUT".equals(code(e));
    }

    static String code(Exception e) {
        return e instanceof DaemonClient.DaemonException ? ((DaemonClient.DaemonException) e).code : "";
    }

    // ---- capability checks

    /**
     * The daemon did not grant a capability this action needs. Thrown before anything is sent,
     * with the reason (from capabilities.describe when it is not detected) and the CLI command
     * that does the same from a computer.
     */
    static final class NotGranted extends Exception {
        private static final long serialVersionUID = 1L;
        final String capability;
        final String operation;
        final boolean detected;
        final String reason;
        final String cli;

        NotGranted(String capability, String operation, boolean detected, String reason, String cli) {
            super(capability + " not granted for " + operation);
            this.capability = capability;
            this.operation = operation;
            this.detected = detected;
            this.reason = reason;
            this.cli = cli;
        }
    }

    /** Throws {@link NotGranted} unless this session holds {@code cap}. */
    static void need(DaemonClient c, String cap, String op, String cli) throws Exception {
        HelloResponse h = c.hello();
        if (h.getGrantedCapabilitiesList().contains(cap)) return;
        boolean detected = h.getCapabilitiesList().contains(cap);
        String reason = "";
        if (!detected) {
            try {
                CapabilityList l = describe(c);
                if (l != null) {
                    for (CapabilityInfo i : l.getCapabilitiesList()) {
                        if (i.getName().equals(cap)) reason = i.getReason();
                    }
                }
            } catch (DaemonClient.DaemonException ignored) {
                // no reason available
            }
        }
        throw new NotGranted(cap, op, detected, reason, cli);
    }

    static boolean dangerous(String cap) {
        return Capabilities.isDangerous(cap) || cap.startsWith("mod.");
    }

    // ---- device

    /** {@code device.info} (rhizome device info): manufacturer, codename, build, patch, kernel. */
    static dev.rhizome.proto.Protocol.DeviceInfo deviceInfo(DaemonClient c) throws Exception {
        need(c, "device.read", "device.info", "rhizome device info");
        return expect(c.call("device.info", Request.newBuilder().setDeviceInfo(dev.rhizome.proto.Protocol.DeviceInfoRequest.getDefaultInstance())),
                Response.ResultCase.DEVICE_INFO, "device.info").getDeviceInfo();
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

    /**
     * {@code grants.set} (rhizome grant PKG --caps ...): stores an allow decision for an installed
     * app with exactly {@code caps} (empty = the daemon's default, its non-dangerous ones) and
     * answers its waiting request too. The daemon refuses capabilities an app may never hold.
     */
    static GrantList grantSet(DaemonClient c, String pkg, List<String> caps) throws Exception {
        need(c, "grants.manage", "grants.set", "rhizome grant " + pkg + (caps.isEmpty() ? "" : " --caps " + String.join(",", caps)));
        return expect(c.call("grants.set", Request.newBuilder().setGrantSet(dev.rhizome.proto.Protocol.GrantSetRequest.newBuilder().setPackage(pkg).addAllCapabilities(caps))),
                Response.ResultCase.GRANT_LIST, "grants.set").getGrantList();
    }

    static GrantList decide(DaemonClient c, String pendingId, boolean allow, boolean remember) throws Exception {
        return decide(c, pendingId, allow, remember, Collections.emptyList());
    }

    /** grants.decide with {@code caps} a subset of what was asked (empty = all of it). */
    static GrantList decide(DaemonClient c, String pendingId, boolean allow, boolean remember, List<String> caps) throws Exception {
        GrantDecideRequest d = GrantDecideRequest.newBuilder().setPendingId(pendingId).setAllow(allow).setRemember(remember).addAllCapabilities(caps).build();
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

    // ---- apps (M2)

    static AppList apps(DaemonClient c, boolean includeSystem) throws Exception {
        return apps(c, includeSystem, 0);
    }

    /** apps.list for Android user {@code user} (0 = the main user; see users.list). */
    static AppList apps(DaemonClient c, boolean includeSystem, int user) throws Exception {
        need(c, "packages.read", "apps.list", "rhizome apps list" + (includeSystem ? " --system" : "") + userFlag(user));
        return expect(c.call("apps.list", Request.newBuilder().setAppsList(AppsListRequest.newBuilder().setIncludeSystem(includeSystem).setUser(user))),
                Response.ResultCase.APP_LIST, "apps.list").getAppList();
    }

    /** The CLI's {@code --user N}, empty for the main user. */
    static String userFlag(int user) {
        return dev.rhizome.manager.support.Requests.userFlag(user);
    }

    static AppDetail appInfo(DaemonClient c, String pkg) throws Exception {
        return appInfo(c, pkg, 0);
    }

    /** apps.info for Android user {@code user} (uid and data dir are that user's). */
    static AppDetail appInfo(DaemonClient c, String pkg, int user) throws Exception {
        need(c, "packages.read", "apps.info", "rhizome apps info " + pkg + userFlag(user));
        return expect(c.call("apps.info", Request.newBuilder().setAppInfo(AppInfoRequest.newBuilder().setPackage(pkg).setUser(user))),
                Response.ResultCase.APP_DETAIL, "apps.info").getAppDetail();
    }

    static AppStorage appStorage(DaemonClient c, String pkg) throws Exception {
        return expect(c.call("apps.storage", Request.newBuilder().setAppStorage(AppStorageRequest.newBuilder().setPackage(pkg))),
                Response.ResultCase.APP_STORAGE, "apps.storage").getAppStorage();
    }

    static AppOpResult appSetEnabled(DaemonClient c, String pkg, boolean enabled) throws Exception {
        String op = enabled ? "apps.enable" : "apps.disable";
        need(c, "packages.manage", op, "rhizome apps " + (enabled ? "enable " : "disable ") + pkg + " --confirm");
        return expect(c.call(op, Request.newBuilder().setAppSetEnabled(AppSetEnabledRequest.newBuilder().setPackage(pkg).setEnabled(enabled))),
                Response.ResultCase.APP_OP, op).getAppOp();
    }

    static AppOpResult appStop(DaemonClient c, String pkg) throws Exception {
        return appStop(c, pkg, 0);
    }

    /** apps.stop for Android user {@code user}. */
    static AppOpResult appStop(DaemonClient c, String pkg, int user) throws Exception {
        need(c, "process.control", "apps.stop", "rhizome apps stop " + pkg + userFlag(user) + " --confirm");
        return expect(c.call("apps.stop", Request.newBuilder().setAppStop(AppStopRequest.newBuilder().setPackage(pkg).setUser(user))),
                Response.ResultCase.APP_OP, "apps.stop").getAppOp();
    }

    static AppOpResult appUninstall(DaemonClient c, String pkg, boolean keepData) throws Exception {
        need(c, "packages.manage", "apps.uninstall", "rhizome apps uninstall " + pkg + (keepData ? " --keep-data" : "") + " --confirm");
        return expect(c.call("apps.uninstall", Request.newBuilder().setAppUninstall(AppUninstallRequest.newBuilder().setPackage(pkg).setKeepData(keepData))),
                Response.ResultCase.APP_OP, "apps.uninstall").getAppOp();
    }

    static AppOpResult appPermission(DaemonClient c, String pkg, String perm, boolean grant) throws Exception {
        need(c, "packages.manage", "apps.permission", "rhizome apps " + (grant ? "perm-grant " : "perm-revoke ") + pkg + " " + perm + " --confirm");
        AppPermissionSetRequest r = AppPermissionSetRequest.newBuilder().setPackage(pkg).setPermission(perm).setGrant(grant).build();
        return expect(c.call("apps.permission", Request.newBuilder().setAppPermissionSet(r)), Response.ResultCase.APP_OP, "apps.permission").getAppOp();
    }

    /**
     * Installs an APK from this phone. Preferred: apps.install with {@code upload} (the APK's
     * bytes stream to a daemon-owned temporary file that the daemon installs and deletes), which
     * needs only packages.manage. A daemon from before that answers the upload request like a
     * plain install of an empty path (NOT_FOUND, no target) without accepting any data; then the
     * old route is used: fs.push to /data/local/tmp (needs files.write too) and apps.install from
     * that path with delete_after. {@code progress} gets bytes sent.
     */
    static AppOpResult installApk(DaemonClient c, InputStream apk, long size, boolean downgrade, Consumer<Long> progress) throws Exception {
        need(c, "packages.manage", "apps.install", "rhizome apps install <file.apk> --confirm");
        AppInstallRequest up = AppInstallRequest.newBuilder().setUpload(true).setSize(size).setAllowDowngrade(downgrade).build();
        try {
            Response r = c.callUpload("apps.install", Request.newBuilder().setAppInstall(up), counting(apk, progress));
            return expect(r, Response.ResultCase.APP_OP, "apps.install").getAppOp();
        } catch (DaemonClient.DaemonException e) {
            if (!uploadNotUnderstood(e)) throw e;
        }
        need(c, "files.write", "fs.push", "rhizome apps install <file.apk> --confirm");
        String remote = "/data/local/tmp/rhizome-manager-" + Long.toHexString(System.nanoTime()) + ".apk";
        FsPushRequest push = FsPushRequest.newBuilder().setPath(remote).setSize(size).setMode(0644).build();
        fsPush(c, push, apk, progress);
        try {
            AppInstallRequest r = AppInstallRequest.newBuilder().setPath(remote).setAllowDowngrade(downgrade).setDeleteAfter(true).build();
            return expect(c.call("apps.install", Request.newBuilder().setAppInstall(r)), Response.ResultCase.APP_OP, "apps.install").getAppOp();
        } catch (DaemonClient.DaemonException e) {
            // The helper deletes the upload itself; this covers a daemon that refused before that.
            try {
                fsRemove(c, remote, false);
            } catch (Exception ignored) {
                // already gone
            }
            throw e;
        }
    }

    /** An older daemon's answer to an upload install: it looked for the (empty) path instead. */
    static boolean uploadNotUnderstood(DaemonClient.DaemonException e) {
        if ("NOT_FOUND".equals(e.code) && e.target.isEmpty()) return true;
        return "TRANSPORT".equals(e.code) && e.reason.contains("without accepting the upload");
    }

    /** {@code data}, reporting the bytes read so far to {@code progress}. */
    private static InputStream counting(InputStream data, Consumer<Long> progress) {
        return new java.io.FilterInputStream(data) {
            long sent;

            @Override
            public int read(byte[] b, int off, int len) throws java.io.IOException {
                int n = super.read(b, off, len);
                if (n > 0) {
                    sent += n;
                    progress.accept(sent);
                }
                return n;
            }
        };
    }

    // ---- processes (M3)

    static ProcessList processes(DaemonClient c) throws Exception {
        return expect(c.call("process.list", Request.newBuilder().setProcessList(ProcessListRequest.getDefaultInstance())),
                Response.ResultCase.PROCESS_LIST, "process.list").getProcessList();
    }

    static ProcessDetail processInfo(DaemonClient c, int pid) throws Exception {
        return expect(c.call("process.info", Request.newBuilder().setProcessInfo(ProcessInfoRequest.newBuilder().setPid(pid))),
                Response.ResultCase.PROCESS_DETAIL, "process.info").getProcessDetail();
    }

    static ProcessSignalResult processSignal(DaemonClient c, int pid, String signal) throws Exception {
        need(c, "process.control", "process.signal", "rhizome process signal " + pid + " --signal " + signal + " --confirm");
        return expect(c.call("process.signal", Request.newBuilder().setProcessSignal(ProcessSignalRequest.newBuilder().setPid(pid).setSignal(signal))),
                Response.ResultCase.PROCESS_SIGNAL, "process.signal").getProcessSignal();
    }

    // ---- files (M4)

    static FileList fsList(DaemonClient c, String path, boolean hidden) throws Exception {
        need(c, "files.read", "fs.list", "rhizome fs ls " + path);
        return expect(c.call("fs.list", Request.newBuilder().setFsList(FsListRequest.newBuilder().setPath(path).setIncludeHidden(hidden))),
                Response.ResultCase.FILE_LIST, "fs.list").getFileList();
    }

    static FileStat fsStat(DaemonClient c, String path) throws Exception {
        need(c, "files.read", "fs.stat", "rhizome fs stat " + path);
        return expect(c.call("fs.stat", Request.newBuilder().setFsStat(FsStatRequest.newBuilder().setPath(path))),
                Response.ResultCase.FILE_STAT, "fs.stat").getFileStat();
    }

    /** fs.pull into {@code out}; {@code progress} gets bytes received (and the total once known). */
    static FilePullInfo fsPull(DaemonClient c, String path, boolean follow, OutputStream out, Consumer<Long> progress) throws Exception {
        need(c, "files.read", "fs.pull", "rhizome fs pull " + path + (follow ? " -L" : ""));
        long[] got = {0};
        Response r = c.callDownload("fs.pull", Request.newBuilder().setFsPull(FsPullRequest.newBuilder().setPath(path).setFollowSymlinks(follow)), d -> {
            out.write(d);
            got[0] += d.length;
            progress.accept(got[0]);
        });
        return expect(r, Response.ResultCase.FILE_PULL, "fs.pull").getFilePull();
    }

    static FsWriteResult fsPush(DaemonClient c, FsPushRequest req, InputStream data, Consumer<Long> progress) throws Exception {
        need(c, "files.write", "fs.push", "rhizome fs push <file> " + req.getPath() + (req.getOverwrite() ? " --force" : "")
                + (req.getMakeParents() ? " -p" : "") + (req.getMode() != 0 ? " --mode " + String.format("%04o", req.getMode()) : ""));
        return expect(c.callUpload("fs.push", Request.newBuilder().setFsPush(req), counting(data, progress)), Response.ResultCase.FS_WRITE, "fs.push").getFsWrite();
    }

    static FsWriteResult fsMkdir(DaemonClient c, String path) throws Exception {
        return fsMkdir(c, FsMkdirRequest.newBuilder().setPath(path).build());
    }

    /** fs.mkdir with the CLI's -p (parents) and --mode. */
    static FsWriteResult fsMkdir(DaemonClient c, FsMkdirRequest req) throws Exception {
        need(c, "files.write", "fs.mkdir", "rhizome fs mkdir " + (req.getParents() ? "-p " : "")
                + (req.getMode() != 0 ? "--mode " + String.format("%04o", req.getMode()) + " " : "") + req.getPath());
        return expect(c.call("fs.mkdir", Request.newBuilder().setFsMkdir(req)), Response.ResultCase.FS_WRITE, "fs.mkdir").getFsWrite();
    }

    static FsWriteResult fsRemove(DaemonClient c, String path, boolean recursive) throws Exception {
        need(c, "files.write", "fs.remove", "rhizome fs rm " + path + (recursive ? " -r" : "") + " --confirm");
        return expect(c.call("fs.remove", Request.newBuilder().setFsRemove(FsRemoveRequest.newBuilder().setPath(path).setRecursive(recursive))),
                Response.ResultCase.FS_WRITE, "fs.remove").getFsWrite();
    }

    static FsWriteResult fsRename(DaemonClient c, String from, String to, boolean overwrite) throws Exception {
        need(c, "files.write", "fs.rename", "rhizome fs mv " + from + " " + to + (overwrite ? " --force" : ""));
        return expect(c.call("fs.rename", Request.newBuilder().setFsRename(FsRenameRequest.newBuilder().setFrom(from).setTo(to).setOverwrite(overwrite))),
                Response.ResultCase.FS_WRITE, "fs.rename").getFsWrite();
    }

    static FsWriteResult fsChmod(DaemonClient c, String path, int mode) throws Exception {
        need(c, "files.write", "fs.chmod", "rhizome fs chmod " + String.format("%04o", mode) + " " + path);
        return expect(c.call("fs.chmod", Request.newBuilder().setFsChmod(FsChmodRequest.newBuilder().setPath(path).setMode(mode))),
                Response.ResultCase.FS_WRITE, "fs.chmod").getFsWrite();
    }

    static FsWriteResult fsChown(DaemonClient c, FsChownRequest req) throws Exception {
        String user = req.getUser().isEmpty() ? (req.getSetUid() ? String.valueOf(req.getUid()) : "") : req.getUser();
        String group = req.getGroup().isEmpty() ? (req.getSetGid() ? String.valueOf(req.getGid()) : "") : req.getGroup();
        need(c, "files.write", "fs.chown", "rhizome fs chown " + req.getPath() + " " + user + (group.isEmpty() ? "" : ":" + group));
        return expect(c.call("fs.chown", Request.newBuilder().setFsChown(req)), Response.ResultCase.FS_WRITE, "fs.chown").getFsWrite();
    }

    /** The CLI's chown_request rules (see {@link dev.rhizome.manager.support.Requests#chown}). */
    static FsChownRequest chownRequest(String path, String spec) {
        return dev.rhizome.manager.support.Requests.chown(path, spec);
    }

    // ---- manager advanced mode

    /** {@code manager.advanced.get}, or null when the daemon is too old to have it. */
    static ManagerAdvanced advancedGet(DaemonClient c) throws Exception {
        try {
            return expect(c.call("manager.advanced.get", Request.newBuilder().setManagerAdvancedGet(ManagerAdvancedGetRequest.getDefaultInstance())),
                    Response.ResultCase.MANAGER_ADVANCED, "manager.advanced.get").getManagerAdvanced();
        } catch (DaemonClient.DaemonException e) {
            if (unsupported(e)) return null;
            throw e;
        }
    }

    /** {@code manager.advanced.set} (grants.manage): on with {@code caps}, or off. */
    static ManagerAdvanced advancedSet(DaemonClient c, boolean enabled, List<String> caps) throws Exception {
        ManagerAdvancedSetRequest r = ManagerAdvancedSetRequest.newBuilder().setEnabled(enabled).addAllCapabilities(enabled ? caps : Collections.emptyList()).build();
        return expect(c.call("manager.advanced.set", Request.newBuilder().setManagerAdvancedSet(r)),
                Response.ResultCase.MANAGER_ADVANCED, "manager.advanced.set").getManagerAdvanced();
    }

    // ---- the manager's own network access (docs/MANAGER.md "Blocked network access")

    /** {@code manager.network.get} (grants.manage), or null when the daemon is too old to have it. */
    static dev.rhizome.proto.Protocol.ManagerNetwork networkGet(DaemonClient c) throws Exception {
        try {
            return expect(c.call("manager.network.get", Request.newBuilder().setManagerNetworkGet(dev.rhizome.proto.Protocol.ManagerNetworkGetRequest.getDefaultInstance())),
                    Response.ResultCase.MANAGER_NETWORK, "manager.network.get").getManagerNetwork();
        } catch (DaemonClient.DaemonException e) {
            if (unsupported(e)) return null;
            throw e;
        }
    }

    /** {@code manager.network.allow} (grants.manage, audited): removes the ROM's network block for this app only. */
    static dev.rhizome.proto.Protocol.ManagerNetwork networkAllow(DaemonClient c) throws Exception {
        return expect(c.call("manager.network.allow", Request.newBuilder().setManagerNetworkAllow(dev.rhizome.proto.Protocol.ManagerNetworkAllowRequest.getDefaultInstance())),
                Response.ResultCase.MANAGER_NETWORK, "manager.network.allow").getManagerNetwork();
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

    /** A root module operation {@code mod.<pkg>.<op>}; needs the capability {@code mod.<pkg>}. */
    static byte[] moduleCall(DaemonClient c, String pkg, String op, byte[] payload) throws Exception {
        String name = "mod." + pkg + "." + op;
        String cli = "rhizome mod " + pkg + " " + op + (payload.length > 0 ? " --payload '…'" : "");
        need(c, "mod." + pkg, name, cli);
        Response r = c.call(name, Request.newBuilder().setModuleCall(ModuleCall.newBuilder().setPayload(ByteString.copyFrom(payload))));
        return expect(r, Response.ResultCase.MODULE_RESULT, name).getModuleResult().getPayload().toByteArray();
    }

    /** UTF-8 text when the bytes are valid UTF-8, else null. */
    static String utf8(byte[] b) {
        try {
            return StandardCharsets.UTF_8.newDecoder()
                    .onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT)
                    .decode(ByteBuffer.wrap(b)).toString();
        } catch (CharacterCodingException e) {
            return null;
        }
    }

    static String hex(byte[] b) {
        StringBuilder sb = new StringBuilder(b.length * 2);
        for (byte x : b) sb.append(Character.forDigit((x >> 4) & 0xf, 16)).append(Character.forDigit(x & 0xf, 16));
        return sb.toString();
    }

    // ---- performance (M6)

    /** {@code perf.snapshot}: one sample over {@code windowMs} with the {@code top} busiest processes. */
    static PerfSnapshot perfSnapshot(DaemonClient c, int windowMs, int top) throws Exception {
        PerfSnapshotRequest r = PerfSnapshotRequest.newBuilder().setWindowMs(windowMs).setTopProcesses(top).build();
        return expect(c.call("perf.snapshot", Request.newBuilder().setPerfSnapshot(r)), Response.ResultCase.PERF_SNAPSHOT, "perf.snapshot").getPerfSnapshot();
    }

    /**
     * {@code perf.stream}: {@code count} samples every {@code intervalMs}; each one is posted to
     * {@code sample} on the main thread as it arrives. Ends after count samples, or when the job
     * is cancelled (closing the connection stops the daemon's stream).
     */
    static Void perfStream(DaemonClient c, int intervalMs, int count, int top, Consumer<PerfSnapshot> sample) throws Exception {
        c.setReadTimeout(intervalMs + 30_000);
        DelimitedReader reader = new DelimitedReader();
        PerfStreamRequest r = PerfStreamRequest.newBuilder().setIntervalMs(intervalMs).setCount(count).setTopProcesses(top).build();
        Response meta = c.callDownload("perf.stream", Request.newBuilder().setPerfStream(r), d -> {
            for (byte[] m : reader.feed(d)) {
                PerfSnapshot s = PerfSnapshot.parseFrom(m);
                MAIN.post(() -> sample.accept(s));
            }
        });
        expect(meta, Response.ResultCase.PERF_STREAM, "perf.stream");
        return null;
    }

    /**
     * {@code perf.trace}: records on the device (the first answer comes when perfetto is done),
     * then streams the trace file into {@code out}. The read timeout covers the recording, the
     * daemon's stop grace (15 s) and a margin, like the CLI.
     */
    static PerfTraceInfo perfTrace(DaemonClient c, int durationMs, String preset, OutputStream out, Consumer<Long> progress) throws Exception {
        return perfTrace(c, durationMs, preset, null, 0, out, progress);
    }

    /** perf.trace with a custom TraceConfig text ({@code config}, null = the preset) and buffer (0 = default). */
    static PerfTraceInfo perfTrace(DaemonClient c, int durationMs, String preset, String config, int bufferKb, OutputStream out, Consumer<Long> progress) throws Exception {
        c.setReadTimeout(durationMs + 15_000 + 60_000);
        PerfTraceRequest.Builder b = PerfTraceRequest.newBuilder().setDurationMs(durationMs).setPreset(preset).setBufferKb(bufferKb);
        if (config != null) b.setConfig(config);
        PerfTraceRequest r = b.build();
        long[] got = {0};
        Response meta = c.callDownload("perf.trace", Request.newBuilder().setPerfTrace(r), d -> {
            out.write(d);
            got[0] += d.length;
            progress.accept(got[0]);
        });
        return expect(meta, Response.ResultCase.PERF_TRACE, "perf.trace").getPerfTrace();
    }

    // ---- diagnostics (M5): answered by the daemon's source layer, never by the helper directly

    /** Topics shown on the Device overview, in order. */
    static final String[] DIAG_TOPICS = {"security", "battery", "thermal", "display", "storage", "network"};
    /** Every topic (`rhizome device <topic>`), for source management. */
    static final String[] ALL_TOPICS = {"security", "properties", "mounts", "services", "battery", "thermal", "display", "storage", "network"};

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
        return diag(c, topic, "", "");
    }

    /** {@code diag.<topic>} from one {@code source} (empty = the chain) with a topic filter. */
    static Response diag(DaemonClient c, String topic, String source, String filter) throws Exception {
        String op = "diag." + topic;
        DiagRequest d = DiagRequest.newBuilder().setSource(source).setFilter(filter).build();
        return expect(c.call(op, Request.newBuilder().setDiag(d)), diagResult(topic), op);
    }

    /** {@code diag.sources.set}: a new chain for {@code topic}; empty = back to config/default. */
    static SourceList setSources(DaemonClient c, String topic, List<String> chain) throws Exception {
        DiagSourcesSetRequest r = DiagSourcesSetRequest.newBuilder().setTopic(topic).addAllChain(chain).build();
        return expect(c.call("diag.sources.set", Request.newBuilder().setDiagSourcesSet(r)),
                Response.ResultCase.DIAG_SOURCES, "diag.sources.set").getDiagSources();
    }

    /** Every overview topic in one session; each topic's failure is kept on its own. */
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

    // ---- boot & rescue (docs/RESCUE.md)

    /** {@code boot.report}: this boot ({@code previous} 0) or archived boot N, with the kernel log. */
    static dev.rhizome.proto.Protocol.BootReport bootReport(DaemonClient c, int previous, boolean kmsg) throws Exception {
        need(c, "boot.read", "boot.report", "rhizome boot" + (previous > 0 ? " --previous " + previous : "") + (kmsg ? " --kmsg" : ""));
        dev.rhizome.proto.Protocol.BootReportRequest r = dev.rhizome.proto.Protocol.BootReportRequest.newBuilder()
                .setPrevious(previous).setIncludeKmsg(kmsg).setMaxBytes(256 * 1024).build();
        return expect(c.call("boot.report", Request.newBuilder().setBootReport(r)), Response.ResultCase.BOOT_REPORT, "boot.report").getBootReport();
    }

    /** {@code rescue.status}: kill switch, guard, Rhizome and provider modules, pending undo. */
    static dev.rhizome.proto.Protocol.RescueStatus rescueStatus(DaemonClient c) throws Exception {
        need(c, "boot.read", "rescue.status", "rhizome rescue status");
        return expect(c.call("rescue.status", Request.newBuilder().setRescueStatus(dev.rhizome.proto.Protocol.RescueStatusRequest.getDefaultInstance())),
                Response.ResultCase.RESCUE_STATUS, "rescue.status").getRescueStatus();
    }

    /** {@code rescue.disable_modules} scope "rhizome" or "provider" (dangerous capability rescue). */
    static dev.rhizome.proto.Protocol.RescueResult rescueDisable(DaemonClient c, boolean provider) throws Exception {
        need(c, "rescue", "rescue.disable_modules", "rhizome rescue disable-modules" + (provider ? " --provider" : "") + " --confirm");
        dev.rhizome.proto.Protocol.RescueDisableRequest r = dev.rhizome.proto.Protocol.RescueDisableRequest.newBuilder().setScope(provider ? "provider" : "rhizome").build();
        return expect(c.call("rescue.disable_modules", Request.newBuilder().setRescueDisable(r)), Response.ResultCase.RESCUE_RESULT, "rescue.disable_modules").getRescueResult();
    }

    /** {@code rescue.restore}: undoes exactly the pending rescue (dangerous capability rescue). */
    static dev.rhizome.proto.Protocol.RescueResult rescueRestore(DaemonClient c) throws Exception {
        need(c, "rescue", "rescue.restore", "rhizome rescue restore --confirm");
        return expect(c.call("rescue.restore", Request.newBuilder().setRescueRestore(dev.rhizome.proto.Protocol.RescueRestoreRequest.getDefaultInstance())),
                Response.ResultCase.RESCUE_RESULT, "rescue.restore").getRescueResult();
    }

    /** {@code rescue.killswitch} on/off (dangerous capability rescue). */
    static dev.rhizome.proto.Protocol.RescueResult killswitch(DaemonClient c, boolean on) throws Exception {
        need(c, "rescue", "rescue.killswitch", "rhizome rescue killswitch " + (on ? "on" : "off") + " --confirm");
        dev.rhizome.proto.Protocol.RescueKillswitchRequest r = dev.rhizome.proto.Protocol.RescueKillswitchRequest.newBuilder().setOn(on).build();
        return expect(c.call("rescue.killswitch", Request.newBuilder().setRescueKillswitch(r)), Response.ResultCase.RESCUE_RESULT, "rescue.killswitch").getRescueResult();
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
        TailBuffer buf = new TailBuffer(Math.max(256 * 1024, Math.min(4 * 1024 * 1024, maxLines * 300)));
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

    /** Streams the whole log (rotated copy first) into {@code out}; returns the bytes written. */
    static Long exportLog(DaemonClient c, String log, OutputStream out) throws Exception {
        long[] n = {0};
        Response r = c.callDownload("logs.read",
                Request.newBuilder().setLogsRead(LogsReadRequest.newBuilder().setLog(log).setIncludeBackup(true)), d -> {
                    out.write(d);
                    n[0] += d.length;
                });
        expect(r, Response.ResultCase.LOGS_READ, "logs.read");
        return n[0];
    }

    // ---- terminal (advanced tier, docs/TERMINAL.md)

    /** The capability for a shell ({@code terminal}) or a root shell ({@code terminal.root}). */
    static String terminalCap(boolean root) {
        return root ? "terminal.root" : "terminal";
    }

    /**
     * Opens a terminal session on {@code c} (which must have asked for {@link #terminalCap});
     * throws {@link NotGranted} with the CLI command when the daemon did not grant it. The
     * daemon grants these dangerous advanced-tier capabilities to the manager only when its
     * config enables the terminal AND manager advanced mode lists them by name; otherwise this
     * ends in the refusal with "Copy command" (and "Turn on advanced mode" when detected).
     */
    static dev.rhizome.client.TerminalStream openTerminal(DaemonClient c, boolean root, int rows, int cols) throws Exception {
        need(c, terminalCap(root), dev.rhizome.client.TerminalStream.operation(root), "rhizome shell" + (root ? " --root" : ""));
        return c.openTerminal(root, "", true, rows, cols, "xterm-256color");
    }

    /** Explains a failure in one line (or a short paragraph) for the UI. */
    static String explain(Exception e) {
        if (e instanceof Cancelled) return "Cancelled.";
        if (e instanceof NotGranted) {
            NotGranted n = (NotGranted) e;
            String desc = Capabilities.describe(n.capability);
            String what = "“" + n.capability + "”" + (desc.equals(n.capability) ? "" : " (" + desc + ")");
            if (!n.detected && n.capability.startsWith("terminal")) {
                boolean root = n.capability.equals("terminal.root");
                return (root ? "The root terminal" : "The terminal") + " is turned off on this phone (it is off by default).\n\n"
                        + "To turn it on:\n"
                        + "1. More › Settings: switch on terminal.enabled" + (root ? " and terminal.root" : "") + ".\n"
                        + "2. It applies at once (a module older than v0.13: tap “Restart daemon now” there; older than v0.12: reboot the phone).\n"
                        + "3. More › Advanced mode: tick “" + n.capability + "”.\n\n"
                        + (root ? "The root terminal is full root access to the phone." : "The shell runs as uid 2000, like adb shell.")
                        + "\n\nFrom a computer: " + n.cli;
            }
            if (!n.detected && n.capability.startsWith("mod.")) {
                // mod.<pkg> exists only while that root module is enabled with its root worker.
                return "The module " + n.capability.substring(4) + " is not enabled with its root worker, so its root "
                        + "operations cannot be called.\n\nEnable it first: More › Modules › the module › Enable (as root)."
                        + "\n\nFrom a computer: rhizome modules enable " + n.capability.substring(4) + " --allow-root --confirm";
            }
            if (!n.detected) {
                return what + " is not available on this device"
                        + (n.reason.isEmpty() ? " (or the installed Rhizome module does not know it yet: update the module)." : ": " + n.reason);
            }
            if (dangerous(n.capability)) {
                return "The daemon does not give the manager app the dangerous capability " + what + " right now.\n\n"
                        + "The manager holds Rhizome's non-dangerous capabilities plus grants.manage. Dangerous "
                        + "capabilities need advanced mode (More › Advanced mode), with " + n.capability + " in its list; "
                        + "it is off by default (docs/SECURITY.md)."
                        + (n.cli.isEmpty() ? "" : "\n\nOr do this from a computer with:\n" + n.cli);
            }
            return "The daemon did not grant " + what + " to the manager.";
        }
        if (e instanceof DaemonClient.DaemonException) {
            DaemonClient.DaemonException d = (DaemonClient.DaemonException) e;
            if ("PERMISSION_DENIED".equals(d.code) && ("handshake".equals(d.operation) || d.operation.isEmpty())) {
                return "The daemon does not trust this app: " + d.reason
                        + "\nIs this the build that matches the installed module?";
            }
            if (unsupported(e)) {
                return "The installed Rhizome module does not support " + d.operation + " yet. Update the module.";
            }
            if ("UNSUPPORTED_OPERATION".equals(d.code)) return "Not available: " + d.reason;
            if ("CAPABILITY_UNAVAILABLE".equals(d.code)) {
                return "Not available on this device: " + d.reason;
            }
            // Refusals verbatim (protected paths, critical packages, ...).
            return d.code + ": " + d.reason + (d.target.isEmpty() ? "" : "\n" + d.target);
        }
        if (timedOut(e)) {
            return "The phone is taking too long to answer. The action may still finish: refresh to see the "
                    + "current state before you try again.";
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
