package dev.rhizome.shizuku.core;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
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
}
