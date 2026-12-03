package dev.rhizome.client;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;

import com.google.protobuf.ByteString;

import dev.rhizome.proto.Protocol.Frame;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.StreamChunk;
import dev.rhizome.proto.Protocol.TerminalExit;
import dev.rhizome.proto.Protocol.TerminalInput;
import dev.rhizome.proto.Protocol.TerminalOpenInfo;
import dev.rhizome.proto.Protocol.TerminalOpenRequest;
import dev.rhizome.proto.Protocol.TerminalResize;
import dev.rhizome.proto.Protocol.TerminalSignal;

/**
 * A terminal session (docs/TERMINAL.md, docs/PROTOCOL.md "Duplex streams"), mirroring
 * {@code crates/core/src/terminal.rs}: after {@code terminal.open} / {@code terminal.open.root}
 * answered with TerminalOpenInfo, the daemon streams output as StreamChunks while the client
 * sends TerminalInput frames; the session ends with the {@code last} chunk and a
 * TerminalExit Response, which the client acknowledges with {@code close}.
 *
 * Pure Java (protobuf-lite only) so that it is unit-tested on the host. Threading: one thread
 * calls {@link #next}; any thread may call the input methods (they are synchronized).
 */
public final class TerminalStream {
    /** Largest stdin a single TerminalInput may carry; larger input is split. */
    public static final int MAX_STDIN_FRAME = 64 * 1024;

    /** What {@link #next} returns: output bytes, or the exit (then the stream is over). */
    public static final class Event {
        public final byte[] output;
        public final TerminalExit exit;

        Event(byte[] output, TerminalExit exit) {
            this.output = output;
            this.exit = exit;
        }
    }

    private final DataInputStream in;
    private final DataOutputStream out;
    private final String id;
    private final String operation;
    private final TerminalOpenInfo info;
    private long seq;
    private boolean lastSeen;
    private boolean done;
    private boolean closed;

    private TerminalStream(DataInputStream in, DataOutputStream out, String id, String operation, TerminalOpenInfo info) {
        this.in = in;
        this.out = out;
        this.id = id;
        this.operation = operation;
        this.info = info;
    }

    /** {@code terminal.open} (uid 2000) or {@code terminal.open.root}. */
    public static String operation(boolean root) {
        return root ? "terminal.open.root" : "terminal.open";
    }

    /**
     * Sends the open request and reads its answer. The connection then belongs to the session.
     *
     * @param command null or empty = interactive shell
     */
    public static TerminalStream open(DataInputStream in, DataOutputStream out, boolean root, String command, boolean pty,
                                      int rows, int cols, String term) throws IOException, FrameChannel.Failure {
        String op = operation(root);
        String id = FrameChannel.newRequestId();
        TerminalOpenRequest r = TerminalOpenRequest.newBuilder()
                .setCommand(command == null ? "" : command)
                .setPty(pty)
                .setRows(Math.max(0, rows))
                .setCols(Math.max(0, cols))
                .setTerm(term == null ? "" : term)
                .build();
        Request req = Request.newBuilder().setRequestId(id).setOperation(op).setDevice("local").setTerminalOpen(r).build();
        FrameChannel.writeFrame(out, Frame.newBuilder().setRequest(req).build());
        Frame f = FrameChannel.readFrame(in);
        if (f.getKindCase() == Frame.KindCase.ERROR) throw failure(f.getError());
        if (f.getKindCase() != Frame.KindCase.RESPONSE || !id.equals(f.getResponse().getRequestId())) {
            throw new FrameChannel.Failure("TRANSPORT", op, "unexpected answer to " + op, "");
        }
        Response resp = f.getResponse();
        if (resp.getResultCase() == Response.ResultCase.ERROR) throw failure(resp.getError());
        if (resp.getResultCase() != Response.ResultCase.TERMINAL_OPEN) {
            throw new FrameChannel.Failure("TRANSPORT", op, "unexpected result " + resp.getResultCase(), "");
        }
        return new TerminalStream(in, out, id, op, resp.getTerminalOpen());
    }

    private static FrameChannel.Failure failure(dev.rhizome.proto.Protocol.Error e) {
        return new FrameChannel.Failure(e.getCode().name(), e.getOperation(), e.getReason(), e.getTarget());
    }

    public TerminalOpenInfo info() {
        return info;
    }

    /** Blocks for the next output or the exit. */
    public Event next() throws IOException, FrameChannel.Failure {
        if (done) throw new FrameChannel.Failure("TRANSPORT", operation, "the terminal session is over", "");
        while (true) {
            Frame f = FrameChannel.readFrame(in);
            switch (f.getKindCase()) {
                case STREAM_CHUNK: {
                    StreamChunk c = f.getStreamChunk();
                    if (lastSeen) throw violation("output after the last chunk");
                    if (!id.equals(c.getRequestId())) throw violation("output for another request");
                    if (c.getSeq() != seq) throw violation("output chunk " + c.getSeq() + " where " + seq + " was expected");
                    if (c.getData().size() > FrameChannel.MAX_CHUNK_DATA) throw violation("output chunk is too large");
                    seq++;
                    lastSeen = c.getLast();
                    if (!c.getData().isEmpty()) return new Event(c.getData().toByteArray(), null);
                    break;
                }
                case RESPONSE: {
                    Response r = f.getResponse();
                    if (!id.equals(r.getRequestId())) throw violation("response for another request");
                    done = true;
                    if (r.getResultCase() == Response.ResultCase.ERROR) throw failure(r.getError());
                    if (r.getResultCase() == Response.ResultCase.TERMINAL_EXIT && lastSeen) return new Event(null, r.getTerminalExit());
                    throw violation("unexpected result during a terminal session");
                }
                case ERROR:
                    done = true;
                    throw failure(f.getError());
                default:
                    throw violation("unexpected frame during a terminal session");
            }
        }
    }

    private FrameChannel.Failure violation(String reason) {
        done = true;
        return new FrameChannel.Failure("TRANSPORT", operation, reason, "");
    }

    private synchronized void send(TerminalInput.Builder b) throws IOException {
        FrameChannel.writeFrame(out, Frame.newBuilder().setTerminalInput(b.setRequestId(id)).build());
    }

    public synchronized void stdin(byte[] data) throws IOException {
        for (int off = 0; off < data.length; off += MAX_STDIN_FRAME) {
            int n = Math.min(MAX_STDIN_FRAME, data.length - off);
            send(TerminalInput.newBuilder().setStdin(ByteString.copyFrom(data, off, n)));
        }
    }

    public void resize(int rows, int cols) throws IOException {
        send(TerminalInput.newBuilder().setResize(TerminalResize.newBuilder().setRows(rows).setCols(cols)));
    }

    public void signal(TerminalSignal sig) throws IOException {
        send(TerminalInput.newBuilder().setSignal(sig));
    }

    public void stdinEof() throws IOException {
        send(TerminalInput.newBuilder().setStdinEof(true));
    }

    /** Ends the session, or acknowledges its exit. Sent at most once. */
    public synchronized void close() throws IOException {
        if (closed) return;
        closed = true;
        send(TerminalInput.newBuilder().setClose(true));
    }
}
