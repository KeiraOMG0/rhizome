package dev.rhizome.client;

import android.net.LocalSocket;
import android.net.LocalSocketAddress;

import java.io.Closeable;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.List;

import dev.rhizome.proto.Protocol.Error;
import dev.rhizome.proto.Protocol.Frame;
import dev.rhizome.proto.Protocol.Hello;
import dev.rhizome.proto.Protocol.HelloResponse;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;

/**
 * Minimal client for the Rhizome daemon socket, for apps on the device.
 *
 * Wire format (docs/PROTOCOL.md): every message is one {@code Frame}, prefixed by its length as
 * an unsigned 32-bit big-endian integer. The first exchange is Hello / HelloResponse; an app the
 * user has not decided on yet blocks in {@link #connect} while the manager shows a prompt.
 * Requests, downloads and uploads are handled by {@link FrameChannel} (pure Java, host-tested).
 *
 * Blocking I/O: call from a background thread. {@link #close} may be called from another
 * thread to abort a call in progress (e.g. to cancel a long download or upload): the blocked
 * call then fails with an IOException, and the daemon discards a partial upload.
 */
public final class DaemonClient implements Closeable {
    public static final String SOCKET = "/dev/rhizome/daemon.sock";
    public static final int PROTOCOL_VERSION = 1;
    /** Largest {@code data} a StreamChunk may carry (docs/PROTOCOL.md "Streaming"). */
    public static final int MAX_CHUNK_DATA = FrameChannel.MAX_CHUNK_DATA;

    private final Transport socket;
    private final FrameChannel channel;
    private final HelloResponse hello;

    /**
     * A connection to the daemon: a byte stream in each direction. The default is the daemon's
     * UNIX socket; the manager's no-root mode (docs/NOROOT.md) installs a {@link Connector} whose
     * transport is a relay process started through Shizuku.
     */
    public interface Transport extends Closeable {
        InputStream input() throws IOException;

        OutputStream output() throws IOException;

        /** Read timeout for the following reads; 0 = none. Transports without one ignore it. */
        void setReadTimeout(int timeoutMs) throws IOException;
    }

    /** Opens a {@link Transport}; set with {@link #setConnector}. */
    public interface Connector {
        Transport open(int timeoutMs) throws IOException;
    }

    private static volatile Connector connector;

    /**
     * Replaces how {@link #connect} reaches the daemon (null = the daemon socket). Process-wide:
     * only the manager uses it, for no-root mode.
     */
    public static void setConnector(Connector c) {
        connector = c;
    }

    public static Connector connector() {
        return connector;
    }

    /** The daemon's UNIX socket as a {@link Transport}. */
    private static final class SocketTransport implements Transport {
        private final LocalSocket s;

        SocketTransport(LocalSocket s) {
            this.s = s;
        }

        @Override
        public InputStream input() throws IOException {
            return s.getInputStream();
        }

        @Override
        public OutputStream output() throws IOException {
            return s.getOutputStream();
        }

        @Override
        public void setReadTimeout(int timeoutMs) throws IOException {
            s.setSoTimeout(timeoutMs);
        }

        @Override
        public void close() throws IOException {
            s.close();
        }
    }

    private static Transport openSocket(int timeoutMs) throws IOException {
        LocalSocket s = new LocalSocket();
        try {
            s.connect(new LocalSocketAddress(SOCKET, LocalSocketAddress.Namespace.FILESYSTEM));
            s.setSoTimeout(timeoutMs);
            return new SocketTransport(s);
        } catch (IOException | RuntimeException e) {
            try {
                s.close();
            } catch (IOException ignored) {
            }
            throw e;
        }
    }

    private DaemonClient(Transport socket, HelloResponse hello) throws IOException {
        this.socket = socket;
        this.channel = new FrameChannel(socket.input(), socket.output());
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
        Connector c = connector;
        Transport s = c != null ? c.open(timeoutMs) : openSocket(timeoutMs);
        try {
            DataOutputStream o = new DataOutputStream(s.output());
            DataInputStream i = new DataInputStream(s.input());
            Hello h = Hello.newBuilder()
                    .setProtocolVersion(PROTOCOL_VERSION)
                    .setClientName(clientName)
                    .setClientVersion(clientVersion)
                    .addAllRequestedCapabilities(capabilities)
                    .build();
            FrameChannel.writeFrame(o, Frame.newBuilder().setHello(h).build());
            Frame f = FrameChannel.readFrame(i);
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
     * Changes the read timeout for the following calls (e.g. a long Perfetto recording whose
     * first answer arrives only when the trace is complete). 0 = wait forever.
     */
    public void setReadTimeout(int timeoutMs) throws IOException {
        socket.setReadTimeout(timeoutMs);
    }

    /**
     * Sends one request. {@code body} must have its oneof body set (or be a bare builder for
     * operations without a body); request id, operation and device are filled in here.
     * Throws {@link DaemonException} for an error result.
     */
    public Response call(String operation, Request.Builder body) throws IOException, DaemonException {
        try {
            return channel.call(operation, body);
        } catch (FrameChannel.Failure f) {
            throw DaemonException.of(f);
        }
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
        try {
            return channel.callDownload(operation, body, sink::accept);
        } catch (FrameChannel.Failure f) {
            throw DaemonException.of(f);
        }
    }

    /**
     * Sends one request for an <b>upload</b> streaming operation (e.g. {@code fs.push}): waits
     * for the daemon's StreamReady (a refusal is thrown and nothing is sent), then streams
     * {@code data} to its end in chunks of at most {@link #MAX_CHUNK_DATA} bytes and returns
     * the daemon's Response. {@code data} must hold exactly the size the request announces.
     * If reading {@code data} fails the upload is abandoned and this client is unusable: close
     * it (the daemon then discards the partial upload).
     */
    public Response callUpload(String operation, Request.Builder body, InputStream data)
            throws IOException, DaemonException {
        try {
            return channel.callUpload(operation, body, data);
        } catch (FrameChannel.Failure f) {
            throw DaemonException.of(f);
        }
    }

    /**
     * Starts a terminal session ({@code terminal.open}, or {@code terminal.open.root} when
     * {@code root}; advanced tier, docs/TERMINAL.md). The session must have been granted the
     * capability {@code terminal} / {@code terminal.root}. The connection then belongs to the
     * returned stream: read it on one thread ({@link TerminalStream#next}), write input from any
     * other; {@link #close} ends it (the daemon then kills the shell's process group). Sets the
     * read timeout to 0 (the daemon has its own idle timeout).
     */
    public TerminalStream openTerminal(boolean root, String command, boolean pty, int rows, int cols, String term)
            throws IOException, DaemonException {
        try {
            TerminalStream t = TerminalStream.open(new DataInputStream(socket.input()),
                    new DataOutputStream(socket.output()), root, command, pty, rows, cols, term);
            socket.setReadTimeout(0);
            return t;
        } catch (FrameChannel.Failure f) {
            throw DaemonException.of(f);
        }
    }

    @Override
    public void close() {
        try {
            socket.close();
        } catch (IOException ignored) {
        }
    }

    static String newRequestId() {
        return FrameChannel.newRequestId();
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

        static DaemonException of(FrameChannel.Failure f) {
            return new DaemonException(f.code, f.operation, f.reason, f.target);
        }
    }
}
