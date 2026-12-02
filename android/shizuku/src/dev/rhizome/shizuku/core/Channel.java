package dev.rhizome.shizuku.core;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicLong;

import dev.rhizome.proto.Protocol.Error;
import dev.rhizome.proto.Protocol.ErrorCode;
import dev.rhizome.proto.Protocol.Frame;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.ShizukuServerMessage;

/**
 * The server's end of the channel to the daemon (pure Java; host-tested by ChannelTest): the
 * daemon's framing (u32 big-endian length + protobuf Frame) over stdin/stdout, with Requests in
 * both directions (daemon side: android/daemon/src/shizuku/link.rs).
 *
 * - {@link #call} sends a request and waits for its response (binder threads ask the daemon
 *   for decisions this way);
 * - {@link #notify} sends a request and ignores the answer;
 * - requests from the daemon run one at a time on a worker thread through the {@link Handler},
 *   so the reader thread is never blocked and responses to our calls always get through.
 */
public final class Channel {
    public static final int MAX_FRAME = 16 * 1024 * 1024;

    public interface Handler {
        ShizukuServerMessage handle(String operation, ShizukuServerMessage body) throws Exception;
    }

    /** The daemon answered with an error (or the channel is closed). */
    public static final class ChannelException extends Exception {
        public final ErrorCode code;

        public ChannelException(ErrorCode code, String reason) {
            super(reason);
            this.code = code;
        }
    }

    private static final class Slot {
        Response response;
        boolean done;
    }

    private final DataInputStream in;
    private final DataOutputStream out;
    private final Map<String, Slot> pending = new HashMap<>();
    private final AtomicLong ids = new AtomicLong();
    private final String idPrefix;
    private final ExecutorService worker = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "rhizome-channel-worker");
        t.setDaemon(true);
        return t;
    });
    private volatile boolean closed;

    public Channel(InputStream in, OutputStream out, String idPrefix) {
        this.in = new DataInputStream(in);
        this.out = new DataOutputStream(out);
        this.idPrefix = idPrefix;
    }

    /** Reads until the daemon closes the pipe; returns then (the server should exit). */
    public void run(Handler handler) {
        try {
            while (true) {
                Frame f = read();
                if (f.getKindCase() == Frame.KindCase.RESPONSE) {
                    Response r = f.getResponse();
                    synchronized (pending) {
                        Slot s = pending.get(r.getRequestId());
                        if (s != null) {
                            s.response = r;
                            s.done = true;
                            pending.notifyAll();
                        }
                    }
                } else if (f.getKindCase() == Frame.KindCase.REQUEST) {
                    final Request req = f.getRequest();
                    worker.execute(() -> answer(handler, req));
                }
            }
        } catch (IOException e) {
            if (!(e instanceof EOFException)) System.err.println("channel: read failed: " + e);
        } finally {
            closed = true;
            synchronized (pending) {
                pending.notifyAll();
            }
            worker.shutdownNow();
        }
    }

    private void answer(Handler handler, Request req) {
        Response.Builder b = Response.newBuilder().setRequestId(req.getRequestId());
        try {
            if (req.getBodyCase() != Request.BodyCase.SHIZUKU_SERVER) throw new IllegalArgumentException("expected a shizuku_server body");
            b.setShizukuServer(handler.handle(req.getOperation(), req.getShizukuServer()));
        } catch (UnsupportedOperationException e) {
            b.setError(error(ErrorCode.UNSUPPORTED_OPERATION, req.getOperation(), String.valueOf(e.getMessage())));
        } catch (Throwable t) {
            System.err.println("channel: " + req.getOperation() + " failed: " + t);
            b.setError(error(ErrorCode.INTERNAL, req.getOperation(), t.toString()));
        }
        try {
            write(Frame.newBuilder().setResponse(b).build());
        } catch (IOException ignored) {
            // the daemon is gone; run() ends
        }
    }

    public static Error error(ErrorCode code, String op, String reason) {
        return Error.newBuilder().setCode(code).setOperation(op).setReason(reason).setBackend("shizuku").build();
    }

    private Frame request(String id, String op, ShizukuServerMessage body) {
        return Frame.newBuilder().setRequest(Request.newBuilder().setRequestId(id).setOperation(op).setShizukuServer(body)).build();
    }

    public ShizukuServerMessage call(String op, ShizukuServerMessage body, long timeoutMs) throws ChannelException {
        if (closed) throw new ChannelException(ErrorCode.DAEMON_UNAVAILABLE, "daemon channel closed");
        String id = idPrefix + ids.incrementAndGet();
        Slot s = new Slot();
        synchronized (pending) {
            pending.put(id, s);
        }
        try {
            write(request(id, op, body));
            long until = System.currentTimeMillis() + timeoutMs;
            synchronized (pending) {
                while (!s.done && !closed) {
                    long left = until - System.currentTimeMillis();
                    if (left <= 0) throw new ChannelException(ErrorCode.TIMEOUT, op + ": the daemon did not answer in time");
                    pending.wait(left);
                }
            }
            if (!s.done) throw new ChannelException(ErrorCode.DAEMON_UNAVAILABLE, "daemon channel closed");
            Response r = s.response;
            if (r.getResultCase() == Response.ResultCase.ERROR) throw new ChannelException(r.getError().getCode(), r.getError().getReason());
            if (r.getResultCase() != Response.ResultCase.SHIZUKU_SERVER) throw new ChannelException(ErrorCode.INTERNAL, "unexpected answer type");
            return r.getShizukuServer();
        } catch (IOException e) {
            throw new ChannelException(ErrorCode.DAEMON_UNAVAILABLE, "cannot write to the daemon: " + e);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new ChannelException(ErrorCode.INTERNAL, "interrupted");
        } finally {
            synchronized (pending) {
                pending.remove(id);
            }
        }
    }

    public void notify(String op, ShizukuServerMessage body) {
        if (closed) return;
        try {
            write(request(idPrefix + ids.incrementAndGet(), op, body));
        } catch (IOException ignored) {
            // daemon gone
        }
    }

    public boolean closed() {
        return closed;
    }

    private Frame read() throws IOException {
        int len = in.readInt();
        if (len < 0 || len > MAX_FRAME) throw new IOException("bad frame length " + len);
        byte[] body = new byte[len];
        in.readFully(body);
        return Frame.parseFrom(body);
    }

    private void write(Frame f) throws IOException {
        byte[] body = f.toByteArray();
        synchronized (out) {
            out.writeInt(body.length);
            out.write(body);
            out.flush();
        }
    }
}
