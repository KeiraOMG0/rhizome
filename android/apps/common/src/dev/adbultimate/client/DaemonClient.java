package dev.adbultimate.client;

import android.net.LocalSocket;
import android.net.LocalSocketAddress;

import java.io.Closeable;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.security.SecureRandom;
import java.util.List;

import dev.adbultimate.proto.Protocol.Error;
import dev.adbultimate.proto.Protocol.Frame;
import dev.adbultimate.proto.Protocol.Hello;
import dev.adbultimate.proto.Protocol.HelloResponse;
import dev.adbultimate.proto.Protocol.Request;
import dev.adbultimate.proto.Protocol.Response;

/**
 * Minimal client for the ADB Ultimate daemon socket, for apps on the device.
 *
 * Wire format (docs/PROTOCOL.md): every message is one {@code Frame}, prefixed by its length as
 * an unsigned 32-bit big-endian integer. The first exchange is Hello / HelloResponse; an app the
 * user has not decided on yet blocks in {@link #connect} while the manager shows a prompt.
 *
 * Blocking I/O: call from a background thread.
 */
public final class DaemonClient implements Closeable {
    public static final String SOCKET = "/dev/adb_ultimate/daemon.sock";
    public static final int PROTOCOL_VERSION = 1;
    private static final int MAX_FRAME = 16 * 1024 * 1024;
    private static final SecureRandom RANDOM = new SecureRandom();

    private final LocalSocket socket;
    private final DataInputStream in;
    private final DataOutputStream out;
    private final HelloResponse hello;

    private DaemonClient(LocalSocket socket, HelloResponse hello) throws IOException {
        this.socket = socket;
        this.in = new DataInputStream(socket.getInputStream());
        this.out = new DataOutputStream(socket.getOutputStream());
        this.hello = hello;
    }

    /**
     * Connects and performs the handshake.
     *
     * @param timeoutMs read timeout; use a long one (60 s) for the first connection of an app,
     *                  because the daemon waits for the user to answer the grant prompt.
     */
    public static DaemonClient connect(String clientName, String clientVersion, List<String> capabilities, int timeoutMs)
            throws IOException, DaemonException {
        LocalSocket s = new LocalSocket();
        try {
            s.connect(new LocalSocketAddress(SOCKET, LocalSocketAddress.Namespace.FILESYSTEM));
            s.setSoTimeout(timeoutMs);
            DataOutputStream o = new DataOutputStream(s.getOutputStream());
            DataInputStream i = new DataInputStream(s.getInputStream());
            Hello h = Hello.newBuilder()
                    .setProtocolVersion(PROTOCOL_VERSION)
                    .setClientName(clientName)
                    .setClientVersion(clientVersion)
                    .addAllRequestedCapabilities(capabilities)
                    .build();
            writeFrame(o, Frame.newBuilder().setHello(h).build());
            Frame f = readFrame(i);
            switch (f.getKindCase()) {
                case HELLO_RESPONSE:
                    if (f.getHelloResponse().getProtocolVersion() != PROTOCOL_VERSION) {
                        throw new DaemonException("PROTOCOL_VERSION_MISMATCH", "handshake",
                                "daemon speaks protocol " + f.getHelloResponse().getProtocolVersion());
                    }
                    return new DaemonClient(s, f.getHelloResponse());
                case ERROR:
                    throw DaemonException.from(f.getError());
                default:
                    throw new DaemonException("TRANSPORT", "handshake", "unexpected first frame from the daemon");
            }
        } catch (IOException | DaemonException | RuntimeException e) {
            try {
                s.close();
            } catch (IOException ignored) {
            }
            throw e;
        }
    }

    public HelloResponse hello() {
        return hello;
    }

    /**
     * Sends one request. {@code body} must have its oneof body set (or be a bare builder for
     * operations without a body); request id, operation and device are filled in here.
     * Throws {@link DaemonException} for an error result.
     */
    public Response call(String operation, Request.Builder body) throws IOException, DaemonException {
        String id = newRequestId();
        Request req = body.setRequestId(id).setOperation(operation).setDevice("local").build();
        writeFrame(out, Frame.newBuilder().setRequest(req).build());
        Frame f = readFrame(in);
        if (f.getKindCase() == Frame.KindCase.ERROR) {
            throw DaemonException.from(f.getError());
        }
        if (f.getKindCase() != Frame.KindCase.RESPONSE) {
            throw new DaemonException("TRANSPORT", operation, "unexpected frame from the daemon");
        }
        Response r = f.getResponse();
        if (!id.equals(r.getRequestId())) {
            throw new DaemonException("TRANSPORT", operation, "response id does not match the request");
        }
        if (r.getResultCase() == Response.ResultCase.ERROR) {
            throw DaemonException.from(r.getError());
        }
        return r;
    }

    @Override
    public void close() {
        try {
            socket.close();
        } catch (IOException ignored) {
        }
    }

    static String newRequestId() {
        byte[] b = new byte[8];
        RANDOM.nextBytes(b);
        StringBuilder sb = new StringBuilder(16);
        for (byte x : b) sb.append(String.format("%02x", x & 0xff));
        return sb.toString();
    }

    private static void writeFrame(DataOutputStream o, Frame f) throws IOException {
        byte[] body = f.toByteArray();
        o.writeInt(body.length); // big-endian
        o.write(body);
        o.flush();
    }

    private static Frame readFrame(DataInputStream i) throws IOException {
        int len = i.readInt();
        if (len < 0 || len > MAX_FRAME) throw new IOException("frame of " + len + " bytes is too large");
        byte[] body = new byte[len];
        i.readFully(body);
        return Frame.parseFrom(body);
    }

    /** A structured daemon error: code (e.g. PERMISSION_DENIED), operation, reason, target. */
    public static final class DaemonException extends Exception {
        public final String code;
        public final String operation;
        public final String reason;
        public final String target;

        DaemonException(String code, String operation, String reason) {
            this(code, operation, reason, "");
        }

        DaemonException(String code, String operation, String reason, String target) {
            super(code + ": " + reason + (target.isEmpty() ? "" : " (" + target + ")"));
            this.code = code;
            this.operation = operation;
            this.reason = reason;
            this.target = target;
        }

        static DaemonException from(Error e) {
            return new DaemonException(e.getCode().name(), e.getOperation(), e.getReason(), e.getTarget());
        }
    }
}
