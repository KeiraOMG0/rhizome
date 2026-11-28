package dev.rhizome.client;

import android.net.LocalSocket;
import android.net.LocalSocketAddress;

import java.io.Closeable;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.security.SecureRandom;
import java.util.List;

import dev.rhizome.proto.Protocol.Error;
import dev.rhizome.proto.Protocol.Frame;
import dev.rhizome.proto.Protocol.Hello;
import dev.rhizome.proto.Protocol.HelloResponse;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.StreamChunk;

/**
 * Minimal client for the Rhizome daemon socket, for apps on the device.
 *
 * Wire format (docs/PROTOCOL.md): every message is one {@code Frame}, prefixed by its length as
 * an unsigned 32-bit big-endian integer. The first exchange is Hello / HelloResponse; an app the
 * user has not decided on yet blocks in {@link #connect} while the manager shows a prompt.
 *
 * Blocking I/O: call from a background thread.
 */
public final class DaemonClient implements Closeable {
    public static final String SOCKET = "/dev/rhizome/daemon.sock";
    public static final int PROTOCOL_VERSION = 1;
    private static final int MAX_FRAME = 16 * 1024 * 1024;
    /** Largest {@code data} a StreamChunk may carry (docs/PROTOCOL.md "Streaming"). */
    public static final int MAX_CHUNK_DATA = 1024 * 1024;
    private static final SecureRandom RANDOM = new SecureRandom();

    private final LocalSocket socket;
    private final DataInputStream in;
    private final DataOutputStream out;
    private final HelloResponse hello;
    /** Set after a protocol violation: the connection is out of sync and refuses further calls. */
    private boolean broken;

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
        String id = send(operation, body);
        return readResponse(operation, id);
    }

    /** Receives the data of a download stream, chunk by chunk, in order. */
    public interface ChunkConsumer {
        void accept(byte[] data) throws IOException;
    }

    /**
     * Sends one request for a <b>download</b> streaming operation (e.g. {@code logs.read}) and
     * receives its data (docs/PROTOCOL.md "Streaming"): the daemon first answers with a
     * Response; an error there is final and is thrown. Otherwise StreamChunk frames follow,
     * with this request's id and {@code seq} 0, 1, 2, ..., until the one with {@code last};
     * each chunk's data is passed to {@code sink}. A second Response carrying an error instead
     * of a chunk ends the stream with that error (thrown; the session stays usable, data
     * already passed to {@code sink} is not retracted).
     *
     * @return the first Response (the operation's metadata, e.g. LogsReadInfo)
     */
    public Response callDownload(String operation, Request.Builder body, ChunkConsumer sink)
            throws IOException, DaemonException {
        String id = send(operation, body);
        Response meta = readResponse(operation, id); // throws for an error: no chunks follow
        long seq = 0;
        while (true) {
            Frame f = readFrame(in);
            switch (f.getKindCase()) {
                case STREAM_CHUNK: {
                    StreamChunk c = f.getStreamChunk();
                    if (!id.equals(c.getRequestId())) throw violation(operation, "stream chunk for another request");
                    if (c.getSeq() != seq) throw violation(operation, "stream chunk " + c.getSeq() + " where " + seq + " was expected");
                    if (c.getData().size() > MAX_CHUNK_DATA) throw violation(operation, "stream chunk is too large");
                    seq++;
                    try {
                        sink.accept(c.getData().toByteArray());
                    } catch (IOException | RuntimeException e) {
                        broken = true; // the rest of the stream was not read
                        throw e;
                    }
                    if (c.getLast()) return meta;
                    break;
                }
                case RESPONSE: {
                    Response r = f.getResponse();
                    if (id.equals(r.getRequestId()) && r.getResultCase() == Response.ResultCase.ERROR) {
                        throw DaemonException.from(r.getError()); // mid-stream failure; session in sync
                    }
                    throw violation(operation, "unexpected response in the middle of a stream");
                }
                case ERROR:
                    broken = true;
                    throw DaemonException.from(f.getError());
                default:
                    throw violation(operation, "unexpected frame in a stream");
            }
        }
    }

    private String send(String operation, Request.Builder body) throws IOException, DaemonException {
        if (broken) throw new DaemonException("TRANSPORT", operation, "the connection is out of sync after an earlier error");
        String id = newRequestId();
        Request req = body.setRequestId(id).setOperation(operation).setDevice("local").build();
        writeFrame(out, Frame.newBuilder().setRequest(req).build());
        return id;
    }

    private Response readResponse(String operation, String id) throws IOException, DaemonException {
        Frame f = readFrame(in);
        if (f.getKindCase() == Frame.KindCase.ERROR) {
            broken = true; // session-level error: the daemon closes
            throw DaemonException.from(f.getError());
        }
        if (f.getKindCase() != Frame.KindCase.RESPONSE) {
            throw violation(operation, "unexpected frame from the daemon");
        }
        Response r = f.getResponse();
        if (!id.equals(r.getRequestId())) {
            throw violation(operation, "response id does not match the request");
        }
        if (r.getResultCase() == Response.ResultCase.ERROR) {
            throw DaemonException.from(r.getError());
        }
        return r;
    }

    private DaemonException violation(String operation, String reason) {
        broken = true;
        return new DaemonException("TRANSPORT", operation, reason);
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
        // (a negative value is a length above 2 GiB as unsigned: also too large)
        if (len < 0 || len > MAX_FRAME) throw new IOException("frame of " + len + " bytes is too large");
        byte[] body = new byte[len];
        i.readFully(body);
        return Frame.parseFrom(body);
    }

    /** A structured daemon error: code (e.g. PERMISSION_DENIED), operation, reason, target. */
    public static final class DaemonException extends Exception {
        private static final long serialVersionUID = 1L;
        public final String code;
        public final String operation;
        public final String reason;
        public final String target;

        public DaemonException(String code, String operation, String reason) {
            this(code, operation, reason, "");
        }

        public DaemonException(String code, String operation, String reason, String target) {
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
