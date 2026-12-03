package dev.rhizome.client;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.PipedInputStream;
import java.io.PipedOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

import com.google.protobuf.ByteString;

import dev.rhizome.proto.Protocol.Error;
import dev.rhizome.proto.Protocol.ErrorCode;
import dev.rhizome.proto.Protocol.Frame;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.StreamChunk;
import dev.rhizome.proto.Protocol.TerminalExit;
import dev.rhizome.proto.Protocol.TerminalInput;
import dev.rhizome.proto.Protocol.TerminalOpenInfo;
import dev.rhizome.proto.Protocol.TerminalSignal;

/**
 * Host unit test for {@link TerminalStream}: a fake daemon (like crates/core/src/terminal.rs)
 * on a thread at the other end of two pipes. Run by scripts/build_apks.py.
 */
public final class TerminalStreamTest {
    private static int passed;

    public static void main(String[] args) throws Exception {
        echoAndExit();
        refusedOpen();
        outOfOrderOutput();
        System.out.println("TerminalStreamTest: " + passed + " tests passed");
    }

    static void check(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
    }

    static void ok(String name) {
        passed++;
        System.out.println("ok  " + name);
    }

    interface Daemon {
        void run(DataInputStream in, DataOutputStream out) throws Exception;
    }

    static final class Pair {
        DataInputStream clientIn;
        DataOutputStream clientOut;
        Thread daemon;
        final Throwable[] failure = new Throwable[1];
    }

    static Pair start(Daemon d) throws Exception {
        PipedInputStream toClient = new PipedInputStream(4 << 20);
        PipedOutputStream daemonOut = new PipedOutputStream(toClient);
        PipedInputStream toDaemon = new PipedInputStream(4 << 20);
        PipedOutputStream clientOut = new PipedOutputStream(toDaemon);
        Pair p = new Pair();
        p.clientIn = new DataInputStream(toClient);
        p.clientOut = new DataOutputStream(clientOut);
        DataInputStream din = new DataInputStream(toDaemon);
        DataOutputStream dout = new DataOutputStream(daemonOut);
        p.daemon = new Thread(() -> {
            try {
                d.run(din, dout);
            } catch (Throwable t) {
                p.failure[0] = t;
            }
        });
        p.daemon.start();
        return p;
    }

    static Frame response(String id, Response.Builder r) {
        return Frame.newBuilder().setResponse(r.setRequestId(id)).build();
    }

    static Frame chunk(String id, long seq, byte[] data, boolean last) {
        return Frame.newBuilder().setStreamChunk(StreamChunk.newBuilder().setRequestId(id).setSeq(seq).setData(ByteString.copyFrom(data)).setLast(last)).build();
    }

    static void echoAndExit() throws Exception {
        List<String> seen = new ArrayList<>();
        Pair p = start((in, out) -> {
            Request req = FrameChannel.readFrame(in).getRequest();
            check(req.getOperation().equals("terminal.open.root"), "operation");
            check(req.getTerminalOpen().getPty() && req.getTerminalOpen().getRows() == 30, "open request");
            String id = req.getRequestId();
            FrameChannel.writeFrame(out, response(id, Response.newBuilder().setTerminalOpen(TerminalOpenInfo.newBuilder().setUid(0).setPid(7))));
            long seq = 0;
            while (true) {
                TerminalInput i = FrameChannel.readFrame(in).getTerminalInput();
                check(i.getRequestId().equals(id), "input id");
                switch (i.getInputCase()) {
                    case STDIN:
                        seen.add("stdin " + i.getStdin().size());
                        FrameChannel.writeFrame(out, chunk(id, seq++, i.getStdin().toByteArray(), false));
                        break;
                    case RESIZE:
                        seen.add("resize " + i.getResize().getRows() + "x" + i.getResize().getCols());
                        break;
                    case SIGNAL:
                        seen.add("signal " + i.getSignal());
                        FrameChannel.writeFrame(out, chunk(id, seq++, new byte[0], true));
                        FrameChannel.writeFrame(out, response(id, Response.newBuilder().setTerminalExit(TerminalExit.newBuilder().setSignal(2).setReason("signaled"))));
                        break;
                    case CLOSE:
                        seen.add("close");
                        return;
                    default:
                        throw new AssertionError("unexpected input " + i.getInputCase());
                }
            }
        });
        TerminalStream t = TerminalStream.open(p.clientIn, p.clientOut, true, "", true, 30, 100, "xterm-256color");
        check(t.info().getPid() == 7, "info");
        t.stdin("ls\r".getBytes(StandardCharsets.UTF_8));
        TerminalStream.Event e = t.next();
        check(e.output != null && new String(e.output, StandardCharsets.UTF_8).equals("ls\r"), "echo");
        byte[] big = new byte[TerminalStream.MAX_STDIN_FRAME + 1];
        t.stdin(big);
        int got = t.next().output.length + t.next().output.length;
        check(got == big.length, "stdin split into frames");
        t.resize(40, 120);
        t.signal(TerminalSignal.TERMINAL_SIGNAL_INT);
        e = t.next();
        check(e.exit != null && e.exit.getSignal() == 2, "exit");
        t.close();
        t.close(); // once only
        p.daemon.join(5000);
        if (p.failure[0] != null) throw new AssertionError(p.failure[0]);
        check(seen.toString().equals("[stdin 3, stdin 65536, stdin 1, resize 40x120, signal TERMINAL_SIGNAL_INT, close]"), seen.toString());
        boolean threw = false;
        try {
            t.next();
        } catch (FrameChannel.Failure f) {
            threw = true;
        }
        check(threw, "no events after the exit");
        ok("echo, resize, signal, exit, close");
    }

    static void refusedOpen() throws Exception {
        Pair p = start((in, out) -> {
            String id = FrameChannel.readFrame(in).getRequest().getRequestId();
            Error err = Error.newBuilder().setCode(ErrorCode.PERMISSION_DENIED).setOperation("terminal.open").setReason("capability was not granted to this session").setRequiredCapability("terminal").build();
            FrameChannel.writeFrame(out, response(id, Response.newBuilder().setError(err)));
        });
        try {
            TerminalStream.open(p.clientIn, p.clientOut, false, null, false, 0, 0, null);
            throw new AssertionError("should be refused");
        } catch (FrameChannel.Failure f) {
            check(f.code.equals("PERMISSION_DENIED"), f.code);
        }
        p.daemon.join(5000);
        ok("refused open");
    }

    static void outOfOrderOutput() throws Exception {
        Pair p = start((in, out) -> {
            String id = FrameChannel.readFrame(in).getRequest().getRequestId();
            FrameChannel.writeFrame(out, response(id, Response.newBuilder().setTerminalOpen(TerminalOpenInfo.getDefaultInstance())));
            FrameChannel.writeFrame(out, chunk(id, 5, new byte[]{1}, false));
        });
        TerminalStream t = TerminalStream.open(p.clientIn, p.clientOut, false, "id", false, 0, 0, "");
        try {
            t.next();
            throw new AssertionError("should be a violation");
        } catch (FrameChannel.Failure f) {
            check(f.code.equals("TRANSPORT"), f.code);
        }
        p.daemon.join(5000);
        ok("out-of-order output is a violation");
    }
}
