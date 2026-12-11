package dev.rhizome.shizuku.core;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.List;
import java.util.concurrent.atomic.AtomicReference;

import dev.rhizome.proto.Protocol.ErrorCode;
import dev.rhizome.proto.Protocol.Frame;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.ShizukuServerMessage;

/**
 * Host unit tests of the Shizuku server's pure core (Codes, Policy, Channel): no Android
 * classes, no test framework. Run by scripts/build_apks.py with plain javac + java.
 */
public final class ShizukuCoreTest {
    private static int passed;

    public static void main(String[] args) throws Exception {
        codes();
        serving();
        decisionsAndClients();
        changes();
        channel();
        userServices();
        System.out.println("ShizukuCoreTest: " + passed + " checks ok");
    }

    private static void check(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
        passed++;
    }

    static void codes() {
        // FIRST_CALL_TRANSACTION (1) + AIDL id, Shizuku-API 13
        check(Codes.GET_VERSION == 3 && Codes.REQUEST_PERMISSION == 15 && Codes.ATTACH_APPLICATION == 18 && Codes.UPDATE_FLAGS_FOR_UID == 107, "codes");
        check(Codes.privileged(Codes.TRANSACT_REMOTE) && Codes.privileged(Codes.NEW_PROCESS) && Codes.privileged(Codes.GET_UID), "privileged");
        check(!Codes.privileged(Codes.REQUEST_PERMISSION) && !Codes.privileged(Codes.ATTACH_APPLICATION) && !Codes.privileged(Codes.CHECK_SELF_PERMISSION), "unprivileged");
        check(Codes.managerOnly(Codes.EXIT) && Codes.managerOnly(Codes.UPDATE_FLAGS_FOR_UID) && !Codes.managerOnly(Codes.GET_VERSION), "manager only");
        check(!Codes.managerOnly(Codes.ATTACH_USER_SERVICE) && !Codes.privileged(Codes.ATTACH_USER_SERVICE), "attachUserService: checked by uid in the server");
        check(Codes.privileged(Codes.ADD_USER_SERVICE) && Codes.privileged(Codes.REMOVE_USER_SERVICE), "user services need approval");
        check(Codes.ADD_USER_SERVICE == 12 && Codes.ATTACH_USER_SERVICE == 102 && Codes.USER_SERVICE_TRANSACTION_DESTROY == 16777115, "user service codes");
        check(Codes.SUI_BRIDGE_CODE == 1599296841, "Sui bridge code");
        check(Codes.isShizukuManager("moe.shizuku.privileged.api", null), "the Shizuku app");
        check(Codes.isShizukuManager("com.fork", new String[] {"a", "moe.shizuku.manager.permission.MANAGER"}), "a fork holding the manager permission");
        check(!Codes.isShizukuManager("com.client", new String[] {Codes.CLIENT_PERMISSION}), "a client");
        check(Codes.neverServed("dev.rhizome.manager", null), "Rhizome's manager is never a client of Rhizome's servers");
        check(Codes.neverServed("moe.shizuku.privileged.api", null), "nor is the Shizuku app");
        check(!Codes.neverServed("com.client", new String[] {Codes.CLIENT_PERMISSION}), "a client is served");
        check(Codes.replyVersion(-1) == 12 && Codes.replyVersion(13) == 13, "reply version");
        check(!Codes.transactCarriesFlags(12) && Codes.transactCarriesFlags(13) && !Codes.transactCarriesFlags(-1), "transact flags");
        check(Codes.name(Codes.NEW_PROCESS).equals("newProcess") && Codes.name(9999).equals("code 9999"), "names");
    }

    static Policy.Decision allowed(String level) {
        return new Policy.Decision("allowed", level, false);
    }

    static void serving() {
        check(Policy.mayServe("shell", allowed("shell")), "shell/shell");
        check(Policy.mayServe("shell", allowed("root")), "shell serves root-approved");
        check(Policy.mayServe("root", allowed("root")), "root/root");
        check(!Policy.mayServe("root", allowed("shell")), "root never serves shell-approved");
        check(!Policy.mayServe("root", new Policy.Decision("denied", "", false)), "denied");
        check(!Policy.mayServe("shell", new Policy.Decision("ask", "", false)), "ask");
        check(!Policy.mayServe("shell", null), "unknown");
        check(!Policy.mayServe("system", allowed("root")), "bad server level");
        boolean threw = false;
        try {
            new Policy("system");
        } catch (IllegalArgumentException e) {
            threw = true;
        }
        check(threw, "bad level refused");
    }

    static void decisionsAndClients() {
        Policy p = new Policy("root");
        check(!p.mayServe(10100), "nothing cached");
        p.remember(10100, allowed("root"));
        check(p.mayServe(10100), "cached allow");
        p.remember(10101, new Policy.Decision("allowed", "shell", true));
        p.remember(10101, new Policy.Decision("ask", "", false));
        check(p.cached(10101).onetime, "one-time allow survives an ask");
        p.uidGone(10101);
        check(p.cached(10101) == null, "one-time allow ends with the processes");

        check(p.markDelivered(10100) && !p.markDelivered(10100), "deliver once");
        p.clearDelivered(10100);
        check(p.markDelivered(10100), "again after clear");

        p.attach(new Policy.Client(10100, 4242, "com.a", 13, null));
        p.attach(new Policy.Client(10100, 4243, "com.a", 13, null));
        check(p.clientsOf(10100).size() == 2 && p.client(4242).apiVersion == 13, "clients");
        check(p.firstUse(4242, "x") && !p.firstUse(4242, "x") && p.firstUse(4243, "x"), "audit once per process");

        p.addWaiting(10100, 4242, 7);
        p.addWaiting(10100, 4242, 7);
        p.addWaiting(10100, 4243, 8);
        p.detach(4243);
        List<Policy.Waiting> w = p.takeWaiting(10100);
        check(w.size() == 1 && w.get(0).requestCode == 7, "waiting deduplicated, detach drops");
        check(p.takeWaiting(10100).isEmpty(), "taken");
        p.uidGone(10100);
        check(p.cached(10100) == null && p.markDelivered(10100), "uid gone clears");
    }

    static void changes() {
        Policy root = new Policy("root");
        Policy shell = new Policy("shell");
        Policy.Decision ask = new Policy.Decision("ask", "", false);
        Policy.Decision deny = new Policy.Decision("denied", "", false);
        check(root.onChange(allowed("root"), allowed("shell")) == Policy.STOP, "downgrade on root stops");
        check(shell.onChange(allowed("shell"), allowed("root")) == Policy.KEEP, "upgrade on shell keeps");
        check(root.onChange(allowed("root"), deny) == Policy.STOP && shell.onChange(allowed("shell"), ask) == Policy.STOP, "revoke stops");
        check(root.onChange(ask, allowed("root")) == Policy.KEEP && root.onChange(null, deny) == Policy.KEEP, "nothing to stop");
    }

    static void channel() throws Exception {
        // daemon <-> server over two pipes
        Pipe toServer = new Pipe();
        Pipe toDaemon = new Pipe();
        InputStream serverIn = toServer.in;
        OutputStream daemonOut = toServer.out;
        InputStream daemonIn = toDaemon.in;
        OutputStream serverOut = toDaemon.out;
        Channel ch = new Channel(serverIn, serverOut, "t");
        AtomicReference<String> handled = new AtomicReference<>();
        Thread reader = new Thread(() -> ch.run((op, body) -> {
            handled.set(op);
            if (op.equals("shizuku.server.boom")) throw new UnsupportedOperationException("nope");
            return ShizukuServerMessage.newBuilder().setServerUid(2000).build();
        }));
        reader.start();
        DataOutputStream dout = new DataOutputStream(daemonOut);
        DataInputStream din = new DataInputStream(daemonIn);

        // server -> daemon call, answered by the "daemon"
        AtomicReference<Object> result = new AtomicReference<>();
        Thread caller = new Thread(() -> {
            try {
                result.set(ch.call("shizuku.server.check", ShizukuServerMessage.newBuilder().setUid(10100).build(), 5000));
            } catch (Exception e) {
                result.set(e);
            }
        });
        caller.start();
        Frame f = read(din);
        check(f.getRequest().getOperation().equals("shizuku.server.check") && f.getRequest().getShizukuServer().getUid() == 10100, "request written");
        write(dout, Frame.newBuilder().setResponse(Response.newBuilder().setRequestId("other").setShizukuServer(ShizukuServerMessage.newBuilder().setDecision("denied"))).build());
        write(dout, Frame.newBuilder().setResponse(Response.newBuilder().setRequestId(f.getRequest().getRequestId()).setShizukuServer(ShizukuServerMessage.newBuilder().setDecision("allowed").setLevel("root"))).build());
        caller.join(5000);
        check(result.get() instanceof ShizukuServerMessage && ((ShizukuServerMessage) result.get()).getDecision().equals("allowed"), "matching answer");

        // daemon -> server requests
        write(dout, Frame.newBuilder().setRequest(Request.newBuilder().setRequestId("d1").setOperation("shizuku.server.status").setShizukuServer(ShizukuServerMessage.getDefaultInstance())).build());
        Frame r = read(din);
        check(r.getResponse().getRequestId().equals("d1") && r.getResponse().getShizukuServer().getServerUid() == 2000 && "shizuku.server.status".equals(handled.get()), "handled");
        write(dout, Frame.newBuilder().setRequest(Request.newBuilder().setRequestId("d2").setOperation("shizuku.server.boom").setShizukuServer(ShizukuServerMessage.getDefaultInstance())).build());
        r = read(din);
        check(r.getResponse().getError().getCode() == ErrorCode.UNSUPPORTED_OPERATION, "handler error mapped");

        // the daemon closes: calls fail fast
        daemonOut.close();
        reader.join(5000);
        check(ch.closed(), "closed");
        boolean failed = false;
        try {
            ch.call("shizuku.server.check", ShizukuServerMessage.getDefaultInstance(), 1000);
        } catch (Channel.ChannelException e) {
            failed = e.code == ErrorCode.DAEMON_UNAVAILABLE;
        }
        check(failed, "call after close");
    }

    /** A thread-agnostic in-memory pipe (java.io.Piped* break when a writer thread ends). */
    static final class Pipe {
        private static final int EOF = -1;
        final LinkedBlockingQueue<Integer> q = new LinkedBlockingQueue<>();
        final InputStream in = new InputStream() {
            @Override
            public int read() throws IOException {
                try {
                    int b = q.take();
                    if (b == EOF) {
                        q.add(EOF);
                        return -1;
                    }
                    return b;
                } catch (InterruptedException e) {
                    throw new IOException(e);
                }
            }
        };
        final OutputStream out = new OutputStream() {
            @Override
            public void write(int b) {
                q.add(b & 0xff);
            }

            @Override
            public void close() {
                q.add(EOF);
            }
        };
    }

    private static Frame read(DataInputStream in) throws IOException {
        int len = in.readInt();
        byte[] b = new byte[len];
        in.readFully(b);
        return Frame.parseFrom(b);
    }

    private static void write(DataOutputStream out, Frame f) throws IOException {
        byte[] b = f.toByteArray();
        out.writeInt(b.length);
        out.write(b);
        out.flush();
    }

    /** Records what UserServices asks the Android side to do. */
    static final class FakeHost implements UserServices.Host {
        final List<String> log = new ArrayList<>();
        final List<Runnable> deaths = new ArrayList<>();
        final java.util.Set<Object> dead = new java.util.HashSet<>();
        int started;
        boolean failStart;

        @Override
        public Object start(UserServices.Record r) throws Exception {
            if (failStart) throw new java.io.IOException("no app_process");
            started++;
            log.add("start " + r.packageName + ":" + r.processSuffix);
            return "proc" + started;
        }

        @Override
        public void connected(Object conn, Object service) {
            log.add("connected " + conn + " " + service);
        }

        @Override
        public void destroy(Object service) {
            log.add("destroy " + service);
        }

        @Override
        public void kill(Object process, boolean now) {
            log.add("kill " + process + (now ? " now" : ""));
        }

        @Override
        public boolean alive(Object binder) {
            return !dead.contains(binder);
        }

        @Override
        public void watch(Object binder, Runnable onDeath) {
            deaths.add(onDeath);
        }
    }

    static UserServices.Args args(String cls, int version, boolean daemon) {
        UserServices.Args a = new UserServices.Args();
        a.packageName = "com.app";
        a.className = cls;
        a.versionCode = version;
        a.daemon = daemon;
        a.processSuffix = "svc";
        return a;
    }

    static void userServices() throws Exception {
        FakeHost h = new FakeHost();
        UserServices us = new UserServices(h);
        long t = 1000;
        // bind: a process starts; the service reports back with its token; connections hear of it
        check(us.add(10100, 13, "connA", args("com.app.Svc", 1, false), t) == 0, "add");
        check(h.started == 1 && h.log.contains("start com.app:svc"), "process started");
        check(us.add(10100, 13, "connB", args("com.app.Svc", 1, false), t + 1) == 0 && h.started == 1, "second bind while starting: no second process");
        UserServices.Record r = us.all().get(0);
        check(!us.attach("bogus", "svc1"), "unknown token refused");
        check(us.attach(r.token, "svc1"), "attach");
        check(!us.attach(r.token, "svc2"), "a token attaches once");
        check(h.log.contains("connected connA svc1") && h.log.contains("connected connB svc1"), "both connected");
        // peek (noCreate): the version when running; -1 / 1 when not
        check(us.add(10100, 13, "connC", peek(args("com.app.Svc", 1, false)), t + 2) == 1, "peek version");
        check(us.add(10100, 12, "connD", peek(args("com.app.Other", 1, false)), t + 2) == 1, "peek, old client, not running");
        check(us.add(10100, 13, "connD", peek(args("com.app.Other", 1, false)), t + 2) == -1, "peek, not running");
        // another uid cannot see or remove this one
        check(us.remove(10200, null, "com.app", "com.app.Svc", null, true) == 1, "other uid");
        // a new version replaces the running service: destroy + kill after a grace period
        h.log.clear();
        check(us.add(10100, 13, "connA", args("com.app.Svc", 2, false), t + 3) == 0, "new version");
        check(h.log.contains("destroy svc1") && h.log.contains("kill proc1") && h.started == 2, "old one removed, new one started");
        // non-daemon: removed when its last connection dies
        r = us.all().get(0);
        us.attach(r.token, "svc2");
        h.log.clear();
        us.connectionDied("connA");
        check(us.count() == 0 && h.log.contains("destroy svc2"), "non-daemon removed with its last connection");
        // daemon: survives its connections; unbind without remove keeps it; remove destroys it
        us.add(10100, 13, "connE", args("com.app.D", 1, true), t + 4);
        us.attach(us.all().get(0).token, "svc3");
        us.connectionDied("connE");
        check(us.count() == 1, "daemon survives");
        check(us.remove(10100, "connE", "com.app", "com.app.D", null, false) == 0 && us.count() == 1, "unbind keeps it");
        check(us.remove(10100, null, "com.app", "com.app.D", null, true) == 0 && us.count() == 0, "remove");
        // a service that never reports back expires
        us.add(10100, 13, "connF", args("com.app.Slow", 1, true), t);
        us.expire(t + UserServices.START_TIMEOUT_MS + 1);
        check(us.count() == 0, "start timeout");
        // revoke: every service of the uid goes
        us.add(10100, 13, "c1", args("com.app.A", 1, true), t);
        us.add(10100, 13, "c2", args("com.app.B", 1, true), t);
        us.add(10300, 13, "c3", args("com.app.A", 1, true), t);
        check(us.removeUid(10100) == 2 && us.count() == 1, "removeUid");
        // a dead service is replaced on the next bind
        UserServices.Record other = us.all().get(0);
        us.attach(other.token, "svc9");
        h.dead.add("svc9");
        int before = h.started;
        us.add(10300, 13, "c3", args("com.app.A", 1, true), t + 5);
        check(h.started == before + 1, "dead service restarted");
        us.removeAll();
        check(us.count() == 0, "removeAll");
        // limits and bad input
        boolean threw = false;
        try {
            us.add(10100, 13, null, args("x.Y", 1, true), t);
        } catch (IllegalArgumentException e) {
            threw = true;
        }
        check(threw, "null connection refused");
        h.failStart = true;
        threw = false;
        try {
            us.add(10100, 13, "c", args("x.Y", 1, true), t);
        } catch (java.io.IOException e) {
            threw = true;
        }
        check(threw && us.count() == 0, "a failed start leaves no record");
        h.failStart = false;
        for (int i = 0; i < UserServices.MAX_PER_UID; i++) us.add(10100, 13, "c" + i, args("x.S" + i, 1, true), t);
        threw = false;
        try {
            us.add(10100, 13, "cx", args("x.Sx", 1, true), t);
        } catch (IllegalStateException e) {
            threw = true;
        }
        check(threw, "per-uid limit");
        check(UserServices.processSuffix("a b/c").equals("a_b_c") && UserServices.processSuffix(null).equals("user_service"), "process name suffix");
    }

    static UserServices.Args peek(UserServices.Args a) {
        a.noCreate = true;
        return a;
    }
}
