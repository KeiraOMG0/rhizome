package dev.rhizome.client;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.PipedInputStream;
import java.io.PipedOutputStream;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Random;

import com.google.protobuf.ByteString;

import dev.rhizome.proto.Protocol.Error;
import dev.rhizome.proto.Protocol.ErrorCode;
import dev.rhizome.proto.Protocol.FsPushRequest;
import dev.rhizome.proto.Protocol.FsPullRequest;
import dev.rhizome.proto.Protocol.FilePullInfo;
import dev.rhizome.proto.Protocol.FsWriteResult;
import dev.rhizome.proto.Protocol.Frame;
import dev.rhizome.proto.Protocol.PerfSnapshot;
import dev.rhizome.proto.Protocol.ProcessCpu;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.StreamChunk;

/**
 * Host unit test for the stream framing in {@link FrameChannel} and {@link DelimitedReader}
 * (no Android classes, no test framework: plain {@code java}). Run by scripts/build_apks.py:
 *
 * <pre>
 * javac -cp protobuf-javalite.jar -d out gen/**.java common/src/.../FrameChannel.java
 *       common/src/.../DelimitedReader.java common/test/.../FrameChannelTest.java
 * java -cp out:protobuf-javalite.jar dev.rhizome.client.FrameChannelTest
 * </pre>
 *
 * A fake daemon runs on a thread at the other end of a pair of pipes and behaves like
 * crates/core/src/stream.rs (serve_download / serve_upload).
 */
public final class FrameChannelTest {
    private static int passed;

    public static void main(String[] args) throws Exception {
        downloadHappyPath();
        downloadMidStreamErrorKeepsSessionUsable();
        downloadOutOfOrderChunkBreaksSession();
        downloadSinkFailureBreaksSession();
        uploadSplitsIntoChunks(2 * FrameChannel.MAX_CHUNK_DATA + 12345);
        uploadSplitsIntoChunks(FrameChannel.MAX_CHUNK_DATA); // exact multiple: empty last chunk
        uploadSplitsIntoChunks(0); // one empty last chunk
        uploadRefusedSendsNothing();
        uploadSourceFailureBreaksSession();
        delimitedAcrossChunkBoundaries();
        System.out.println("FrameChannelTest: " + passed + " tests passed");
    }

    // ---- fake daemon plumbing

    interface Daemon {
        void serve(DataInputStream in, DataOutputStream out) throws Exception;
    }

    static final class Harness {
        final FrameChannel channel;
        final Thread thread;
        final Exception[] failure = new Exception[1];

        Harness(Daemon d) throws IOException {
            PipedOutputStream toDaemon = new PipedOutputStream();
            PipedInputStream daemonIn = new PipedInputStream(toDaemon, 4 * FrameChannel.MAX_CHUNK_DATA);
            PipedOutputStream toClient = new PipedOutputStream();
            PipedInputStream clientIn = new PipedInputStream(toClient, 4 * FrameChannel.MAX_CHUNK_DATA);
            channel = new FrameChannel(clientIn, toDaemon);
            thread = new Thread(() -> {
                try {
                    d.serve(new DataInputStream(daemonIn), new DataOutputStream(toClient));
                } catch (Exception e) {
                    failure[0] = e;
                }
            });
            thread.setDaemon(true);
            thread.start();
        }

        void join() throws Exception {
            thread.join(10_000);
            if (thread.isAlive()) throw new AssertionError("fake daemon did not finish");
            if (failure[0] != null) throw new AssertionError("fake daemon failed", failure[0]);
        }
    }

    static Request readRequest(DataInputStream in) throws IOException {
        Frame f = FrameChannel.readFrame(in);
        check(f.getKindCase() == Frame.KindCase.REQUEST, "expected a Request, got " + f.getKindCase());
        return f.getRequest();
    }

    static void send(DataOutputStream out, Frame f) throws IOException {
        FrameChannel.writeFrame(out, f);
    }

    static Frame response(String id, Response.Builder r) {
        return Frame.newBuilder().setResponse(r.setRequestId(id)).build();
    }

    static Frame error(String id, ErrorCode code, String reason) {
        return response(id, Response.newBuilder().setError(Error.newBuilder().setCode(code).setReason(reason).setOperation("x")));
    }

    static Frame chunk(String id, long seq, byte[] data, boolean last) {
        return Frame.newBuilder().setStreamChunk(StreamChunk.newBuilder()
                .setRequestId(id).setSeq(seq).setData(ByteString.copyFrom(data)).setLast(last)).build();
    }

    static Request.Builder pull(String path) {
        return Request.newBuilder().setFsPull(FsPullRequest.newBuilder().setPath(path));
    }

    static void check(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
    }

    static void ok(String name) {
        passed++;
        System.out.println("ok  " + name);
    }

    // ---- downloads

    static void downloadHappyPath() throws Exception {
        byte[][] parts = {"hello ".getBytes(), new byte[0], "world".getBytes()};
        Harness h = new Harness((in, out) -> {
            Request r = readRequest(in);
            check(r.getOperation().equals("fs.pull") && r.getFsPull().getPath().equals("/a"), "request body");
            check(r.getRequestId().length() == 16, "request id is 16 hex digits");
            send(out, response(r.getRequestId(), Response.newBuilder().setFilePull(FilePullInfo.newBuilder().setSize(11).setPath("/a"))));
            for (int i = 0; i < parts.length; i++) send(out, chunk(r.getRequestId(), i, parts[i], i == parts.length - 1));
        });
        ByteArrayOutputStream got = new ByteArrayOutputStream();
        Response meta = h.channel.callDownload("fs.pull", pull("/a"), got::write);
        h.join();
        check(meta.getFilePull().getSize() == 11, "metadata returned");
        check(got.toString().equals("hello world"), "data in order: " + got);
        check(!h.channel.broken(), "session usable");
        ok("download: metadata, chunks in order, empty chunk allowed");
    }

    static void downloadMidStreamErrorKeepsSessionUsable() throws Exception {
        Harness h = new Harness((in, out) -> {
            Request r = readRequest(in);
            send(out, response(r.getRequestId(), Response.newBuilder().setFilePull(FilePullInfo.getDefaultInstance())));
            send(out, chunk(r.getRequestId(), 0, new byte[]{1, 2}, false));
            send(out, error(r.getRequestId(), ErrorCode.INTERNAL, "read failed"));
            Request r2 = readRequest(in); // the session continues
            send(out, response(r2.getRequestId(), Response.newBuilder().setFsWrite(FsWriteResult.newBuilder().setDetail("next"))));
        });
        List<byte[]> got = new ArrayList<>();
        try {
            h.channel.callDownload("fs.pull", pull("/a"), got::add);
            throw new AssertionError("expected a failure");
        } catch (FrameChannel.Failure f) {
            check(f.code.equals("INTERNAL") && f.reason.equals("read failed"), "error passed through: " + f);
        }
        check(got.size() == 1, "data before the error was delivered");
        check(!h.channel.broken(), "a mid-stream error keeps the session in sync");
        Response next = h.channel.call("fs.mkdir", Request.newBuilder());
        check(next.getFsWrite().getDetail().equals("next"), "next call works");
        h.join();
        ok("download: mid-stream error is thrown, session stays usable");
    }

    static void downloadOutOfOrderChunkBreaksSession() throws Exception {
        Harness h = new Harness((in, out) -> {
            Request r = readRequest(in);
            send(out, response(r.getRequestId(), Response.newBuilder().setFilePull(FilePullInfo.getDefaultInstance())));
            send(out, chunk(r.getRequestId(), 1, new byte[]{1}, true));
        });
        try {
            h.channel.callDownload("fs.pull", pull("/a"), d -> { });
            throw new AssertionError("expected a failure");
        } catch (FrameChannel.Failure f) {
            check(f.code.equals("TRANSPORT"), "violation is TRANSPORT");
        }
        check(h.channel.broken(), "violation breaks the session");
        try {
            h.channel.call("fs.stat", Request.newBuilder());
            throw new AssertionError("expected a refusal");
        } catch (FrameChannel.Failure f) {
            check(f.code.equals("TRANSPORT"), "broken session refuses calls");
        }
        h.join();
        ok("download: wrong seq is a violation, session refuses further calls");
    }

    static void downloadSinkFailureBreaksSession() throws Exception {
        Harness h = new Harness((in, out) -> {
            Request r = readRequest(in);
            send(out, response(r.getRequestId(), Response.newBuilder().setFilePull(FilePullInfo.getDefaultInstance())));
            send(out, chunk(r.getRequestId(), 0, new byte[]{1}, false));
        });
        try {
            h.channel.callDownload("fs.pull", pull("/a"), d -> {
                throw new IOException("disk full");
            });
            throw new AssertionError("expected a failure");
        } catch (IOException e) {
            check(e.getMessage().equals("disk full"), "sink error passed through");
        }
        check(h.channel.broken(), "abandoned stream breaks the session");
        h.join();
        ok("download: sink failure abandons the stream");
    }

    // ---- uploads

    static void uploadSplitsIntoChunks(int size) throws Exception {
        byte[] data = new byte[size];
        new Random(42).nextBytes(data);
        List<Integer> sizes = new ArrayList<>();
        ByteArrayOutputStream received = new ByteArrayOutputStream();
        Harness h = new Harness((in, out) -> {
            Request r = readRequest(in);
            check(r.getFsPush().getSize() == size, "announced size");
            send(out, FrameChannel.ready(r.getRequestId()));
            long seq = 0;
            while (true) {
                Frame f = FrameChannel.readFrame(in);
                check(f.getKindCase() == Frame.KindCase.STREAM_CHUNK, "expected a chunk");
                StreamChunk c = f.getStreamChunk();
                check(c.getRequestId().equals(r.getRequestId()), "chunk request id");
                check(c.getSeq() == seq++, "chunk seq");
                check(c.getData().size() <= FrameChannel.MAX_CHUNK_DATA, "chunk size cap");
                sizes.add(c.getData().size());
                c.getData().writeTo(received);
                if (c.getLast()) break;
            }
            send(out, response(r.getRequestId(), Response.newBuilder().setFsWrite(FsWriteResult.newBuilder().setDetail("written"))));
        });
        Request.Builder body = Request.newBuilder().setFsPush(FsPushRequest.newBuilder().setPath("/data/local/tmp/x").setSize(size));
        Response r = h.channel.callUpload("fs.push", body, new ByteArrayInputStream(data));
        h.join();
        check(r.getFsWrite().getDetail().equals("written"), "final response returned");
        check(Arrays.equals(received.toByteArray(), data), "every byte arrived in order");
        int full = size / FrameChannel.MAX_CHUNK_DATA;
        check(sizes.size() == full + 1, "chunk count for " + size + ": " + sizes);
        for (int i = 0; i < full; i++) check(sizes.get(i) == FrameChannel.MAX_CHUNK_DATA, "full chunks first");
        check(sizes.get(full) == size % FrameChannel.MAX_CHUNK_DATA, "last chunk holds the rest (may be empty)");
        check(!h.channel.broken(), "session usable");
        ok("upload: " + size + " bytes -> chunks " + sizes);
    }

    static void uploadRefusedSendsNothing() throws Exception {
        Harness h = new Harness((in, out) -> {
            Request r = readRequest(in);
            send(out, error(r.getRequestId(), ErrorCode.PERMISSION_DENIED, "protected path: /system"));
            // The next frame must be the next request, not a chunk.
            Request r2 = readRequest(in);
            send(out, response(r2.getRequestId(), Response.newBuilder().setFsWrite(FsWriteResult.getDefaultInstance())));
        });
        boolean[] read = {false};
        InputStream source = new InputStream() {
            @Override
            public int read() {
                read[0] = true;
                return -1;
            }
        };
        try {
            h.channel.callUpload("fs.push", Request.newBuilder().setFsPush(FsPushRequest.newBuilder().setPath("/system/x")), source);
            throw new AssertionError("expected a refusal");
        } catch (FrameChannel.Failure f) {
            check(f.code.equals("PERMISSION_DENIED") && f.reason.equals("protected path: /system"), "refusal verbatim: " + f);
        }
        check(!read[0], "the source was not read");
        check(!h.channel.broken(), "a refusal keeps the session in sync");
        h.channel.call("fs.mkdir", Request.newBuilder());
        h.join();
        ok("upload: refusal before StreamReady, nothing sent");
    }

    static void uploadSourceFailureBreaksSession() throws Exception {
        Harness h = new Harness((in, out) -> {
            Request r = readRequest(in);
            send(out, FrameChannel.ready(r.getRequestId()));
            // The client abandons the upload: nothing more arrives (it would close the socket).
        });
        InputStream failing = new InputStream() {
            @Override
            public int read() throws IOException {
                throw new IOException("document went away");
            }
        };
        try {
            h.channel.callUpload("fs.push", Request.newBuilder().setFsPush(FsPushRequest.newBuilder().setPath("/x").setSize(5)), failing);
            throw new AssertionError("expected a failure");
        } catch (FrameChannel.Failure f) {
            check(f.code.equals("INTERNAL") && f.reason.contains("document went away"), "source failure reported: " + f);
        }
        check(h.channel.broken(), "abandoned upload breaks the session");
        h.join();
        ok("upload: source failure abandons the upload");
    }

    // ---- delimited messages (perf.stream)

    static void delimitedAcrossChunkBoundaries() throws Exception {
        ByteArrayOutputStream stream = new ByteArrayOutputStream();
        List<PerfSnapshot> sent = new ArrayList<>();
        for (int i = 0; i < 5; i++) {
            PerfSnapshot.Builder b = PerfSnapshot.newBuilder().setTimestampMs(1000L + i).setWindowMs(250);
            // message 3 is large enough for a 2-byte length prefix
            for (int k = 0; k < (i == 3 ? 40 : 1); k++) b.addTop(ProcessCpu.newBuilder().setPid(k).setName("process-" + k));
            PerfSnapshot s = b.build();
            sent.add(s);
            s.writeDelimitedTo(stream);
        }
        byte[] all = stream.toByteArray();
        for (int step : new int[]{1, 2, 3, 7, 64, all.length}) {
            DelimitedReader r = new DelimitedReader();
            List<PerfSnapshot> got = new ArrayList<>();
            for (int pos = 0; pos < all.length; pos += step) {
                for (byte[] m : r.feed(Arrays.copyOfRange(all, pos, Math.min(all.length, pos + step)))) {
                    got.add(PerfSnapshot.parseFrom(m));
                }
            }
            check(got.equals(sent), "all messages decoded with chunk size " + step);
            check(r.pending() == 0, "nothing left over");
        }
        try {
            new DelimitedReader().feed(new byte[]{(byte) 0xff, (byte) 0xff, (byte) 0xff, (byte) 0xff, (byte) 0xff, 0x01});
            throw new AssertionError("expected a malformed prefix");
        } catch (IOException expected) {
            // ok
        }
        ok("delimited: messages split at every boundary are reassembled");
    }
}
