package dev.rhizome.client;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.security.SecureRandom;

import com.google.protobuf.ByteString;

import dev.rhizome.proto.Protocol.Error;
import dev.rhizome.proto.Protocol.Frame;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.StreamChunk;
import dev.rhizome.proto.Protocol.StreamReady;

/**
 * The request/response and streaming part of the Rhizome wire protocol (docs/PROTOCOL.md) over
 * any pair of byte streams. Pure Java (protobuf-lite only, no Android classes) so that it can
 * be unit-tested on the host; {@link DaemonClient} uses it over the daemon's UNIX socket.
 *
 * Mirrors {@code crates/core/src/client.rs}:
 * <ul>
 * <li>every message is one {@code Frame} prefixed by its length (u32, big-endian), at most 16 MiB;</li>
 * <li><b>download</b>: Request -> Response (metadata; an error there is final) -> StreamChunk
 *     seq 0, 1, ... until {@code last}; a Response carrying an error instead of a chunk ends the
 *     stream with that error and leaves the session usable;</li>
 * <li><b>upload</b>: Request -> StreamReady (or a Response with the refusal, after which nothing is
 *     sent) -> StreamChunk seq 0, 1, ... of at most 1 MiB each, the last one shorter than 1 MiB
 *     (possibly empty) with {@code last = true} -> Response.</li>
 * </ul>
 * After a protocol violation, a session-level Error or a failing data source/sink the channel
 * is out of sync ({@link #broken()}): the caller must close the connection.
 *
 * Not thread-safe; blocking I/O.
 */
public final class FrameChannel {
    public static final int MAX_FRAME = 16 * 1024 * 1024;
    /** Largest {@code data} a StreamChunk may carry (docs/PROTOCOL.md "Streaming"). */
    public static final int MAX_CHUNK_DATA = 1024 * 1024;
    private static final SecureRandom RANDOM = new SecureRandom();

    /** Receives the data of a download stream, chunk by chunk, in order. */
    public interface Sink {
        void accept(byte[] data) throws IOException;
    }

    /** A structured error: from the daemon (code, operation, reason, target) or a local violation. */
    public static final class Failure extends Exception {
        private static final long serialVersionUID = 1L;
        public final String code;
        public final String operation;
        public final String reason;
        public final String target;

        public Failure(String code, String operation, String reason, String target) {
            super(code + ": " + reason + (target.isEmpty() ? "" : " (" + target + ")"));
            this.code = code;
            this.operation = operation;
            this.reason = reason;
            this.target = target;
        }

        static Failure from(Error e) {
            return new Failure(e.getCode().name(), e.getOperation(), e.getReason(), e.getTarget());
        }
    }

    private final DataInputStream in;
    private final DataOutputStream out;
    private boolean broken;

    public FrameChannel(InputStream in, OutputStream out) {
        this.in = in instanceof DataInputStream ? (DataInputStream) in : new DataInputStream(in);
        this.out = out instanceof DataOutputStream ? (DataOutputStream) out : new DataOutputStream(out);
    }

    /** True after a violation or an abandoned stream: no further calls are possible. */
    public boolean broken() {
        return broken;
    }

    /** One request, one Response. Throws {@link Failure} for an error result. */
    public Response call(String operation, Request.Builder body) throws IOException, Failure {
        String id = send(operation, body);
        return readResponse(operation, id);
    }

    /**
     * A download streaming operation (e.g. {@code logs.read}, {@code fs.pull}): returns the first
     * Response (the metadata) after passing every chunk's data to {@code sink}. An exception
     * from {@code sink} abandons the stream (the channel is then broken).
     */
    public Response callDownload(String operation, Request.Builder body, Sink sink) throws IOException, Failure {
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
                        throw Failure.from(r.getError()); // mid-stream failure; session in sync
                    }
                    throw violation(operation, "unexpected response in the middle of a stream");
                }
                case ERROR:
                    broken = true;
                    throw Failure.from(f.getError());
                default:
                    throw violation(operation, "unexpected frame in a stream");
            }
        }
    }

    /**
     * An upload streaming operation (e.g. {@code fs.push}): sends the request, waits for the
     * daemon's StreamReady (a refusal arrives instead as an error Response, thrown, and nothing
     * is sent), then streams {@code data} to its end and returns the daemon's Response. The
     * caller is responsible for {@code data} holding exactly the number of bytes the request
     * announces (e.g. FsPushRequest.size). If reading {@code data} fails the upload is
     * abandoned: the channel is broken and closing the connection makes the daemon discard
     * the partial upload.
     */
    public Response callUpload(String operation, Request.Builder body, InputStream data) throws IOException, Failure {
        String id = send(operation, body);
        Frame f = readFrame(in);
        switch (f.getKindCase()) {
            case STREAM_READY:
                if (!id.equals(f.getStreamReady().getRequestId())) throw violation(operation, "StreamReady for another request");
                break;
            case RESPONSE: {
                // Refused (or a daemon that does not stream this operation): nothing was sent.
                Response r = f.getResponse();
                if (!id.equals(r.getRequestId())) throw violation(operation, "response id does not match the request");
                if (r.getResultCase() == Response.ResultCase.ERROR) throw Failure.from(r.getError());
                throw new Failure("TRANSPORT", operation, "daemon answered without accepting the upload", "");
            }
            case ERROR:
                broken = true;
                throw Failure.from(f.getError());
            default:
                throw violation(operation, "daemon sent an unexpected frame instead of StreamReady");
        }
        byte[] buf = new byte[MAX_CHUNK_DATA];
        long seq = 0;
        while (true) {
            int n;
            try {
                n = readFull(data, buf);
            } catch (IOException | RuntimeException e) {
                broken = true;
                throw new Failure("INTERNAL", operation, "upload source failed: " + e.getMessage() + "; upload abandoned", "");
            }
            boolean last = n < buf.length;
            StreamChunk c = StreamChunk.newBuilder()
                    .setRequestId(id)
                    .setSeq(seq)
                    .setData(ByteString.copyFrom(buf, 0, n))
                    .setLast(last)
                    .build();
            try {
                writeFrame(out, Frame.newBuilder().setStreamChunk(c).build());
            } catch (IOException e) {
                broken = true;
                throw e;
            }
            if (last) break;
            seq++;
        }
        return readResponse(operation, id);
    }

    private String send(String operation, Request.Builder body) throws IOException, Failure {
        if (broken) throw new Failure("TRANSPORT", operation, "the connection is out of sync after an earlier error", "");
        String id = newRequestId();
        Request req = body.setRequestId(id).setOperation(operation).setDevice("local").build();
        writeFrame(out, Frame.newBuilder().setRequest(req).build());
        return id;
    }

    private Response readResponse(String operation, String id) throws IOException, Failure {
        Frame f = readFrame(in);
        if (f.getKindCase() == Frame.KindCase.ERROR) {
            broken = true; // session-level error: the daemon closes
            throw Failure.from(f.getError());
        }
        if (f.getKindCase() != Frame.KindCase.RESPONSE) {
            throw violation(operation, "unexpected frame from the daemon");
        }
        Response r = f.getResponse();
        if (!id.equals(r.getRequestId())) {
            throw violation(operation, "response id does not match the request");
        }
        if (r.getResultCase() == Response.ResultCase.ERROR) {
            throw Failure.from(r.getError());
        }
        return r;
    }

    private Failure violation(String operation, String reason) {
        broken = true;
        return new Failure("TRANSPORT", operation, reason, "");
    }

    /** Reads until {@code buf} is full or the stream ends; returns the count (like Rust read_full). */
    static int readFull(InputStream s, byte[] buf) throws IOException {
        int n = 0;
        while (n < buf.length) {
            int r = s.read(buf, n, buf.length - n);
            if (r < 0) break;
            n += r;
        }
        return n;
    }

    public static String newRequestId() {
        byte[] b = new byte[8];
        RANDOM.nextBytes(b);
        StringBuilder sb = new StringBuilder(16);
        for (byte x : b) sb.append(Character.forDigit((x >> 4) & 0xf, 16)).append(Character.forDigit(x & 0xf, 16));
        return sb.toString();
    }

    public static void writeFrame(DataOutputStream o, Frame f) throws IOException {
        byte[] body = f.toByteArray();
        o.writeInt(body.length); // big-endian
        o.write(body);
        o.flush();
    }

    public static Frame readFrame(DataInputStream i) throws IOException {
        int len = i.readInt();
        // (a negative value is a length above 2 GiB as unsigned: also too large)
        if (len < 0 || len > MAX_FRAME) throw new IOException("frame of " + len + " bytes is too large");
        byte[] body = new byte[len];
        i.readFully(body);
        return Frame.parseFrom(body);
    }

    /** Builds the daemon's StreamReady frame (used by tests and fakes). */
    static Frame ready(String requestId) {
        return Frame.newBuilder().setStreamReady(StreamReady.newBuilder().setRequestId(requestId)).build();
    }
}
