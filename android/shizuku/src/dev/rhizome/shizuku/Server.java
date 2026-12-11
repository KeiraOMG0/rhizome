package dev.rhizome.shizuku;

import android.content.ComponentName;
import android.content.Context;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.os.Binder;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Parcel;
import android.os.Process;
import android.os.RemoteException;

import java.io.File;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.WeakHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;

import dev.rhizome.proto.Protocol.ShizukuClientInfo;
import dev.rhizome.proto.Protocol.ShizukuPolicyEntry;
import dev.rhizome.proto.Protocol.ShizukuServerMessage;
import dev.rhizome.shizuku.core.Channel;
import dev.rhizome.shizuku.core.Codes;
import dev.rhizome.shizuku.core.Policy;
import dev.rhizome.shizuku.core.UserServices;

/**
 * Rhizome's implementation of {@code moe.shizuku.server.IShizukuService} (Shizuku server API 13),
 * hand-written onTransact (no AIDL stubs), plus binder delivery to client apps and the daemon's
 * requests (docs/SHIZUKU.md).
 *
 * Every privileged call checks the caller against the decision the daemon made for its uid
 * (cached in {@link Policy}); requestPermission asks the daemon, which prompts the owner.
 * transactRemote and newProcess run with this server's identity (uid 0 or 2000) and are audited
 * to the daemon log (package, binder interface + code / argv[0]; never the data).
 */
final class Server extends Binder implements Hidden.UidListener {
    private static final long DAEMON_TIMEOUT_MS = 10_000;

    private final String level;
    private final Context ctx;
    private final Channel channel;
    private final Policy policy;
    private final ExecutorService delivery = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "rhizome-shizuku-delivery");
        t.setDaemon(true);
        return t;
    });
    private final Map<IBinder, String> descriptors = new WeakHashMap<>();
    private final Map<String, boolean[]> clientKinds = new LinkedHashMap<>();
    private final UserServices userServices = new UserServices(new UserServiceHost());
    /** Processes started by newProcess, destroyed at shutdown (each also dies with its client). */
    private final Map<java.lang.Process, Boolean> processes = Collections.synchronizedMap(new WeakHashMap<>());
    private volatile long suiCheckedAt;
    private volatile boolean suiActive;

    Server(String level, Context ctx, Channel channel) {
        this.level = level;
        this.ctx = ctx;
        this.channel = channel;
        this.policy = new Policy(level);
        attachInterface(null, Codes.SERVICE);
    }

    // ---- daemon

    void hello() throws Channel.ChannelException {
        channel.call("shizuku.server.hello", ShizukuServerMessage.newBuilder().setLevel(level).setServerUid(Process.myUid()).setDetail(Hidden.seLinuxContext()).setVersion(Codes.SERVER_VERSION).build(), DAEMON_TIMEOUT_MS);
    }

    private static Policy.Decision decisionOf(ShizukuServerMessage m) {
        return new Policy.Decision(m.getDecision(), m.getLevel(), m.getOnetime());
    }

    /** The daemon's decision for a caller, asked fresh ({@code op} check or request) and cached. */
    private ShizukuServerMessage ask(String op, int uid, int pid, String pkg, int requestCode) {
        ShizukuServerMessage.Builder b = ShizukuServerMessage.newBuilder().setLevel(level).setUid(uid).setPid(pid).setRequestCode(requestCode);
        if (pkg != null) b.setPackage(pkg);
        try {
            ShizukuServerMessage r = channel.call(op, b.build(), DAEMON_TIMEOUT_MS);
            policy.remember(uid, decisionOf(r));
            return r;
        } catch (Channel.ChannelException e) {
            System.err.println("shizuku: " + op + " uid " + uid + ": " + e.getMessage());
            return ShizukuServerMessage.newBuilder().setDecision("denied").setDetail(String.valueOf(e.getMessage())).build();
        }
    }

    private Policy.Decision decision(int uid, int pid) {
        Policy.Decision d = policy.cached(uid);
        if (d != null) return d;
        Policy.Client c = policy.client(pid);
        ask("shizuku.server.check", uid, pid, c == null ? null : c.packageName, 0);
        return policy.cached(uid);
    }

    private void audit(int uid, int pid, String what) {
        if (!policy.firstUse(pid, what)) return;
        Policy.Client c = policy.client(pid);
        channel.notify("shizuku.server.usage", ShizukuServerMessage.newBuilder().setLevel(level).setUid(uid).setPid(pid).setPackage(c == null ? "" : c.packageName).setDetail(what).build());
    }

    ShizukuServerMessage onDaemon(String op, ShizukuServerMessage m) {
        switch (op) {
            case "shizuku.server.decision":
                for (ShizukuPolicyEntry e : m.getPolicyList()) applyDecision(e, m.getOnetime());
                return ShizukuServerMessage.getDefaultInstance();
            case "shizuku.server.status":
                return ShizukuServerMessage.newBuilder().setLevel(level).setServerUid(Process.myUid()).setDetail(Hidden.seLinuxContext()).setVersion(Codes.SERVER_VERSION).addAllClients(attached())
                        .setUserServices(userServices.count()).setSuiActive(suiActive()).build();
            case "shizuku.server.shutdown":
                shutdownGracefully();
                return ShizukuServerMessage.getDefaultInstance();
            case "shizuku.server.scan":
                return ShizukuServerMessage.newBuilder().addAllClients(scan()).build();
            case "shizuku.server.sweep":
                delivery.execute(this::sweep);
                return ShizukuServerMessage.getDefaultInstance();
            default:
                throw new UnsupportedOperationException("unknown operation " + op);
        }
    }

    /** Sui probe (root server only; cached 10 s). */
    private boolean suiActive() {
        if (!Policy.ROOT.equals(level)) return false;
        long now = System.currentTimeMillis();
        if (now - suiCheckedAt > 10_000) {
            suiActive = Hidden.suiActive();
            suiCheckedAt = now;
        }
        return suiActive;
    }

    /** The daemon is turning the feature off: nothing privileged may outlive this server. */
    private void shutdownGracefully() {
        System.err.println("shizuku " + level + ": shutting down (" + userServices.count() + " user service(s))");
        userServices.removeAll();
        synchronized (processes) {
            for (java.lang.Process p : processes.keySet()) p.destroy();
        }
        Thread exit = new Thread(() -> {
            try {
                Thread.sleep(300); // let the answer reach the daemon
            } catch (InterruptedException ignored) {
                // exit now
            }
            System.exit(0);
        }, "rhizome-exit");
        exit.start();
    }

    private void applyDecision(ShizukuPolicyEntry e, boolean onetime) {
        int uid = e.getUid();
        Policy.Decision before = policy.cached(uid);
        Policy.Decision after = new Policy.Decision(e.getDecision(), e.getLevel(), onetime);
        policy.remember(uid, after);
        List<Policy.Client> clients = policy.clientsOf(uid);
        boolean stop = !clients.isEmpty() && policy.onChange(before, after) == Policy.STOP;
        if (!"ask".equals(after.decision)) {
            boolean can = policy.mayServe(uid);
            for (Policy.Waiting w : policy.takeWaiting(uid)) {
                Policy.Client c = policy.client(w.pid);
                if (c != null) dispatchResult(c, w.requestCode, can, onetime);
            }
            // allowed at a level this server cannot serve: the app must reattach to the other server
            if (after.allowed() && !can && !clients.isEmpty()) stop = true;
        }
        // user services run the app's code with this server's identity, even after the app
        // itself is gone (daemon mode): they go as soon as this server may not serve the app
        if (!policy.mayServe(uid)) {
            int n = userServices.removeUid(uid);
            if (n > 0) System.err.println("shizuku: uid " + uid + " can no longer use the " + level + " server; removed its " + n + " user service(s)");
        }
        if (stop) {
            String pkg = clients.get(0).packageName;
            System.err.println("shizuku: " + pkg + " can no longer use the " + level + " server (" + after + "); force-stopping it");
            delivery.execute(() -> Hidden.forceStop(pkg, uid / Hidden.PER_USER_RANGE));
        }
    }

    private List<ShizukuClientInfo> attached() {
        Map<String, ShizukuClientInfo.Builder> by = new LinkedHashMap<>();
        for (Policy.Client c : policy.clients()) {
            ShizukuClientInfo.Builder b = by.get(c.packageName);
            if (b == null) {
                b = ShizukuClientInfo.newBuilder().setPackage(c.packageName).setUid(c.uid).setApiVersion(c.apiVersion);
                by.put(c.packageName, b);
            }
            b.addPids(c.pid);
        }
        List<ShizukuClientInfo> out = new ArrayList<>();
        for (ShizukuClientInfo.Builder b : by.values()) out.add(b.build());
        return out;
    }

    /** Installed client apps (user 0) plus the processes attached here. */
    @SuppressWarnings("deprecation") // getInstalledPackages(int): the long-flags overload is API 33+
    private List<ShizukuClientInfo> scan() {
        Map<String, ShizukuClientInfo> attachedBy = new LinkedHashMap<>();
        for (ShizukuClientInfo c : attached()) attachedBy.put(c.getPackage(), c);
        List<ShizukuClientInfo> out = new ArrayList<>();
        PackageManager pm = ctx.getPackageManager();
        for (PackageInfo pi : pm.getInstalledPackages(PackageManager.GET_PERMISSIONS | PackageManager.GET_PROVIDERS)) {
            boolean perm = false, provider = false;
            if (pi.requestedPermissions != null) for (String p : pi.requestedPermissions) if (Codes.CLIENT_PERMISSION.equals(p)) perm = true;
            if (pi.providers != null) for (android.content.pm.ProviderInfo p : pi.providers) if ((pi.packageName + Codes.PROVIDER_SUFFIX).equals(p.authority)) provider = true;
            if (!perm && !provider) continue;
            if (Codes.neverServed(pi.packageName, pi.requestedPermissions)) continue; // a server's manager or Rhizome's manager, not a client
            ShizukuClientInfo.Builder b = ShizukuClientInfo.newBuilder().setPackage(pi.packageName).setUid(pi.applicationInfo == null ? 0 : pi.applicationInfo.uid).setHasPermission(perm).setHasProvider(provider).setApiVersion(-1);
            ShizukuClientInfo a = attachedBy.get(pi.packageName);
            if (a != null) b.addAllPids(a.getPidsList()).setApiVersion(a.getApiVersion());
            out.add(b.build());
        }
        return out;
    }

    // ---- delivery (docs/SHIZUKU.md "Binder delivery")

    void startDelivery() {
        try {
            Hidden.registerUidObserver(this);
        } catch (Throwable t) {
            System.err.println("shizuku: cannot observe app starts (" + t + "); only apps running now get the binder");
        }
        delivery.execute(this::sweep);
    }

    @Override
    public void onUidActive(int uid) {
        if (Hidden.isApp(uid)) delivery.execute(() -> consider(uid));
    }

    @Override
    public void onUidGone(int uid) {
        if (Hidden.isApp(uid)) policy.uidGone(uid);
    }

    /** Running client apps not attached here: (re)consider them (start, or the default level changed). */
    private void sweep() {
        for (int uid : Hidden.runningUids()) {
            if (!Hidden.isApp(uid) || !policy.clientsOf(uid).isEmpty()) continue;
            policy.clearDelivered(uid);
            consider(uid);
        }
    }

    private boolean[] clientKind(String pkg) {
        synchronized (clientKinds) {
            boolean[] k = clientKinds.get(pkg);
            if (k == null) {
                k = Hidden.clientKind(ctx.getPackageManager(), pkg);
                if (clientKinds.size() > 512) clientKinds.clear();
                clientKinds.put(pkg, k);
            }
            return k;
        }
    }

    /** Sends our binder to the uid's client package if the daemon says this server delivers to it. */
    private void consider(int uid) {
        if (!policy.markDelivered(uid)) return;
        String[] pkgs = ctx.getPackageManager().getPackagesForUid(uid);
        if (pkgs == null) return;
        for (String pkg : pkgs) {
            boolean[] kind = clientKind(pkg);
            if (!kind[0] && !kind[1]) continue; // not a client, or the Shizuku app itself (kind[2])
            ShizukuServerMessage r = ask("shizuku.server.check", uid, 0, pkg, 0);
            if (!r.getDeliver()) continue;
            if (!kind[1]) {
                System.err.println("shizuku: " + pkg + " has no " + pkg + Codes.PROVIDER_SUFFIX + " provider; cannot deliver the binder");
                continue;
            }
            try {
                Hidden.sendBinder(pkg, uid / Hidden.PER_USER_RANGE, this);
                System.err.println("shizuku: binder sent to " + pkg + " (uid " + uid + ", " + r.getDecision() + ")");
            } catch (Throwable t) {
                policy.clearDelivered(uid);
                Throwable c = t;
                while (c instanceof java.lang.reflect.InvocationTargetException && c.getCause() != null) c = c.getCause();
                System.err.println("shizuku: sendBinder to " + pkg + " failed: " + c);
            }
        }
    }

    // ---- IShizukuService

    @Override
    protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws RemoteException {
        boolean ours = code == Codes.TRANSACT_REMOTE || (code >= Codes.GET_VERSION && code <= Codes.ATTACH_APPLICATION) || (code >= Codes.EXIT && code <= Codes.UPDATE_FLAGS_FOR_UID);
        if (!ours) return super.onTransact(code, data, reply, flags);
        data.enforceInterface(Codes.SERVICE);
        int uid = Binder.getCallingUid();
        int pid = Binder.getCallingPid();
        try {
            if (Codes.managerOnly(code)) throw new SecurityException("Rhizome: " + Codes.name(code) + " is for the Shizuku manager app only; Rhizome has none");
            if (Codes.privileged(code)) enforce(uid, pid, code);
            switch (code) {
                case Codes.TRANSACT_REMOTE:
                    transactRemote(uid, pid, data, reply, flags);
                    return true; // the target wrote the reply
                case Codes.GET_VERSION:
                    reply.writeNoException();
                    reply.writeInt(Codes.SERVER_VERSION);
                    return true;
                case Codes.GET_UID:
                    reply.writeNoException();
                    reply.writeInt(Process.myUid());
                    return true;
                case Codes.CHECK_PERMISSION: {
                    String perm = data.readString();
                    reply.writeNoException();
                    reply.writeInt(Hidden.checkPermission(perm));
                    return true;
                }
                case Codes.NEW_PROCESS: {
                    String[] cmd = data.createStringArray();
                    String[] env = data.createStringArray();
                    String dir = data.readString();
                    if (cmd == null || cmd.length == 0) throw new IllegalArgumentException("empty command");
                    audit(uid, pid, "newProcess " + cmd[0]);
                    java.lang.Process p = Runtime.getRuntime().exec(cmd, env, dir == null ? null : new File(dir));
                    processes.put(p, Boolean.TRUE);
                    Policy.Client c = policy.client(pid);
                    RemoteProcess rp = new RemoteProcess(p, c == null ? null : (IBinder) c.app);
                    reply.writeNoException();
                    reply.writeStrongBinder(rp);
                    return true;
                }
                case Codes.GET_SELINUX_CONTEXT:
                    reply.writeNoException();
                    reply.writeString(Hidden.seLinuxContext());
                    return true;
                case Codes.GET_SYSTEM_PROPERTY: {
                    String name = data.readString();
                    String def = data.readString();
                    reply.writeNoException();
                    reply.writeString(Hidden.getSystemProperty(name, def));
                    return true;
                }
                case Codes.SET_SYSTEM_PROPERTY: {
                    String name = data.readString();
                    String value = data.readString();
                    audit(uid, pid, "setSystemProperty " + name);
                    Hidden.setSystemProperty(name, value);
                    reply.writeNoException();
                    return true;
                }
                case Codes.ADD_USER_SERVICE: {
                    IBinder conn = data.readStrongBinder();
                    Bundle args = data.readInt() != 0 ? Bundle.CREATOR.createFromParcel(data) : null;
                    int result = addUserService(uid, pid, conn, args);
                    reply.writeNoException();
                    reply.writeInt(result);
                    return true;
                }
                case Codes.REMOVE_USER_SERVICE: {
                    IBinder conn = data.readStrongBinder();
                    Bundle args = data.readInt() != 0 ? Bundle.CREATOR.createFromParcel(data) : null;
                    int result = removeUserService(uid, conn, args);
                    reply.writeNoException();
                    reply.writeInt(result);
                    return true;
                }
                case Codes.ATTACH_USER_SERVICE: {
                    // upstream: the manager app's relay; here: our own user service processes,
                    // which run with this server's uid and know a token only this server issued
                    if (uid != Process.myUid()) throw new SecurityException("Rhizome: attachUserService is for Rhizome's user service processes only");
                    IBinder service = data.readStrongBinder();
                    Bundle opts = data.readInt() != 0 ? Bundle.CREATOR.createFromParcel(data) : new Bundle();
                    if (!userServices.attach(opts.getString(Codes.US_TOKEN), service)) throw new IllegalArgumentException("unknown or already attached user service token");
                    reply.writeNoException();
                    return true;
                }
                case Codes.ATTACH_APPLICATION_LEGACY: {
                    IBinder app = data.readStrongBinder();
                    String pkg = data.readString();
                    attach(uid, pid, app, pkg, -1);
                    reply.writeNoException();
                    return true;
                }
                case Codes.ATTACH_APPLICATION: {
                    IBinder app = data.readStrongBinder();
                    Bundle args = data.readInt() != 0 ? Bundle.CREATOR.createFromParcel(data) : new Bundle();
                    attach(uid, pid, app, args.getString(Codes.ATTACH_PACKAGE_NAME), args.getInt(Codes.ATTACH_API_VERSION, -1));
                    reply.writeNoException();
                    return true;
                }
                case Codes.REQUEST_PERMISSION:
                    requestPermission(uid, pid, data.readInt());
                    reply.writeNoException();
                    return true;
                case Codes.CHECK_SELF_PERMISSION:
                    reply.writeNoException();
                    reply.writeInt(serves(uid, pid) ? 1 : 0);
                    return true;
                case Codes.SHOULD_SHOW_RATIONALE: {
                    Policy.Decision d = decision(uid, pid);
                    reply.writeNoException();
                    reply.writeInt(d != null && d.denied() ? 1 : 0);
                    return true;
                }
                case Codes.IS_HIDDEN:
                    reply.writeNoException();
                    reply.writeInt(0);
                    return true;
                case Codes.DISPATCH_PACKAGE_CHANGED:
                case Codes.DISPATCH_PERMISSION_CONFIRMATION_RESULT:
                    return true; // oneway, manager/Sui only: ignored
                default:
                    return super.onTransact(code, data, reply, flags);
            }
        } catch (Exception e) {
            if (!(e instanceof SecurityException)) System.err.println("shizuku: " + Codes.name(code) + " from uid " + uid + ": " + e);
            if (reply != null && (flags & FLAG_ONEWAY) == 0) {
                if (e instanceof RuntimeException) reply.writeException(e);
                else reply.writeException(new IllegalStateException(e.toString()));
            }
            return true;
        }
    }

    // ---- user services (docs/SHIZUKU.md "User services")

    private void checkOwnPackage(int uid, String pkg) {
        String[] pkgs = ctx.getPackageManager().getPackagesForUid(uid);
        if (pkg == null || pkgs == null || !Arrays.asList(pkgs).contains(pkg)) throw new SecurityException("package " + pkg + " does not belong to uid " + uid);
    }

    @SuppressWarnings("deprecation") // getParcelable(String): the typed overload is API 33+
    private static ComponentName component(Bundle b) {
        if (b == null) throw new IllegalArgumentException("options is null");
        b.setClassLoader(ComponentName.class.getClassLoader());
        ComponentName cn = b.getParcelable(Codes.US_COMPONENT);
        if (cn == null) throw new IllegalArgumentException("component is null");
        return cn;
    }

    private int addUserService(int uid, int pid, IBinder conn, Bundle b) throws Exception {
        ComponentName cn = component(b);
        checkOwnPackage(uid, cn.getPackageName());
        UserServices.Args a = new UserServices.Args();
        a.packageName = cn.getPackageName();
        a.className = cn.getClassName();
        a.tag = b.getString(Codes.US_TAG);
        a.processSuffix = b.getString(Codes.US_PROCESS_NAME);
        a.versionCode = b.getInt(Codes.US_VERSION_CODE, 1);
        a.daemon = b.getBoolean(Codes.US_DAEMON, true);
        a.noCreate = b.getBoolean(Codes.US_NO_CREATE, false);
        a.debuggable = b.getBoolean(Codes.US_DEBUGGABLE, false);
        a.use32Bit = b.getBoolean(Codes.US_USE_32_BIT, false);
        Policy.Client c = policy.client(pid);
        if (!a.noCreate) audit(uid, pid, "addUserService " + a.className);
        return userServices.add(uid, c == null ? Codes.SERVER_VERSION : c.apiVersion, conn, a, System.currentTimeMillis());
    }

    private int removeUserService(int uid, IBinder conn, Bundle b) {
        ComponentName cn = component(b);
        checkOwnPackage(uid, cn.getPackageName());
        // clients before API 13.1.4 do not send the flag: remove by default, like upstream
        boolean remove = !b.containsKey(Codes.US_REMOVE) || b.getBoolean(Codes.US_REMOVE);
        return userServices.remove(uid, conn, cn.getPackageName(), cn.getClassName(), b.getString(Codes.US_TAG), remove);
    }

    private boolean serves(int uid, int pid) {
        if (uid == Process.myUid()) return true;
        decision(uid, pid);
        return policy.mayServe(uid);
    }

    private void enforce(int uid, int pid, int code) {
        if (serves(uid, pid)) return;
        Policy.Decision d = policy.cached(uid);
        String why = d == null || "ask".equals(d.decision) ? "not approved yet (call requestPermission)" : d.denied() ? "denied by the owner" : "approved for the " + d.level + " level, not " + level;
        throw new SecurityException("Rhizome: uid " + uid + " may not call " + Codes.name(code) + " on the " + level + " Shizuku server: " + why);
    }

    private void attach(int uid, int pid, IBinder app, String pkg, int apiVersion) throws RemoteException {
        if (app == null) throw new IllegalArgumentException("no application binder");
        String[] pkgs = ctx.getPackageManager().getPackagesForUid(uid);
        if (pkg == null || pkgs == null || !Arrays.asList(pkgs).contains(pkg)) throw new SecurityException("package " + pkg + " does not belong to uid " + uid);
        Policy.Client c = new Policy.Client(uid, pid, pkg, apiVersion, app);
        policy.attach(c);
        app.linkToDeath(() -> {
            policy.detach(pid);
            if (policy.clientsOf(uid).isEmpty()) policy.clearDelivered(uid);
        }, 0);
        ShizukuServerMessage r = ask("shizuku.server.check", uid, pid, pkg, 0);
        Policy.Decision d = decisionOf(r);
        Bundle reply = new Bundle();
        reply.putInt(Codes.REPLY_UID, Process.myUid());
        reply.putInt(Codes.REPLY_VERSION, Codes.replyVersion(apiVersion));
        reply.putString(Codes.REPLY_SECONTEXT, Hidden.seLinuxContext());
        reply.putInt(Codes.REPLY_PATCH_VERSION, Codes.SERVER_PATCH_VERSION);
        reply.putBoolean(Codes.REPLY_PERMISSION_GRANTED, policy.mayServe(uid));
        reply.putBoolean(Codes.REPLY_SHOULD_SHOW_RATIONALE, d.denied());
        Parcel p = Parcel.obtain();
        try {
            p.writeInterfaceToken(Codes.APPLICATION);
            p.writeInt(1);
            reply.writeToParcel(p, 0);
            app.transact(Codes.APP_BIND_APPLICATION, p, null, FLAG_ONEWAY);
        } finally {
            p.recycle();
        }
        System.err.println("shizuku: " + pkg + " (uid " + uid + " pid " + pid + " api " + apiVersion + ") attached; " + d);
    }

    private void requestPermission(int uid, int pid, int requestCode) {
        Policy.Client c = policy.client(pid);
        if (c == null) throw new IllegalStateException("attachApplication first");
        ShizukuServerMessage r = ask("shizuku.server.request", uid, pid, c.packageName, requestCode);
        Policy.Decision d = decisionOf(r);
        if ("ask".equals(d.decision)) {
            policy.addWaiting(uid, pid, requestCode);
            return;
        }
        boolean can = policy.mayServe(uid);
        dispatchResult(c, requestCode, can, d.onetime);
        if (d.allowed() && !can) {
            System.err.println("shizuku: " + c.packageName + " is approved for " + d.level + " but attached to the " + level + " server; force-stopping it to reattach");
            delivery.execute(() -> Hidden.forceStop(c.packageName, uid / Hidden.PER_USER_RANGE));
        }
    }

    private void dispatchResult(Policy.Client c, int requestCode, boolean allowed, boolean onetime) {
        Bundle b = new Bundle();
        b.putBoolean(Codes.PERMISSION_REPLY_ALLOWED, allowed);
        b.putBoolean(Codes.PERMISSION_REPLY_ONETIME, onetime);
        Parcel p = Parcel.obtain();
        try {
            p.writeInterfaceToken(Codes.APPLICATION);
            p.writeInt(requestCode);
            p.writeInt(1);
            b.writeToParcel(p, 0);
            ((IBinder) c.app).transact(Codes.APP_DISPATCH_REQUEST_PERMISSION_RESULT, p, null, FLAG_ONEWAY);
        } catch (Exception e) {
            System.err.println("shizuku: cannot answer " + c.packageName + ": " + e);
        } finally {
            p.recycle();
        }
    }

    private String descriptorOf(IBinder b) {
        synchronized (descriptors) {
            String d = descriptors.get(b);
            if (d != null) return d;
        }
        String d;
        try {
            d = b.getInterfaceDescriptor();
        } catch (Exception e) {
            d = null;
        }
        if (d == null || d.isEmpty()) d = "?";
        synchronized (descriptors) {
            descriptors.put(b, d);
        }
        return d;
    }

    /**
     * Upstream ShizukuService.transactRemote: [target binder, code, flags (API >= 13 clients)],
     * the rest of the parcel is the target call's data; run with this server's identity.
     */
    private void transactRemote(int uid, int pid, Parcel data, Parcel reply, int flags) throws RemoteException {
        IBinder target = data.readStrongBinder();
        int targetCode = data.readInt();
        Policy.Client c = policy.client(pid);
        int targetFlags = c != null && Codes.transactCarriesFlags(c.apiVersion) ? data.readInt() : flags;
        if (target == null) throw new IllegalArgumentException("no target binder");
        audit(uid, pid, "transact " + descriptorOf(target) + "#" + targetCode);
        Parcel newData = Parcel.obtain();
        try {
            newData.appendFrom(data, data.dataPosition(), data.dataAvail());
            long id = Binder.clearCallingIdentity();
            try {
                target.transact(targetCode, newData, reply, targetFlags);
            } finally {
                Binder.restoreCallingIdentity(id);
            }
        } finally {
            newData.recycle();
        }
    }

    /** The daemon closed the channel (it stopped or died): clean up before exiting. */
    void shutdown() {
        userServices.removeAll();
        synchronized (processes) {
            for (java.lang.Process p : processes.keySet()) p.destroy();
        }
        delivery.shutdownNow();
        try {
            delivery.awaitTermination(1, TimeUnit.SECONDS);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
    }
}
