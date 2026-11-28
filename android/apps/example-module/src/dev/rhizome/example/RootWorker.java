package dev.rhizome.example;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.EOFException;
import java.io.FileDescriptor;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;

import dev.rhizome.proto.Protocol.Error;
import dev.rhizome.proto.Protocol.ErrorCode;
import dev.rhizome.proto.Protocol.Frame;
import dev.rhizome.proto.Protocol.ModuleResult;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;

/**
 * The example module's root worker (docs/MODULES.md). The daemon starts it, after the user
 * enabled the module with "runs as root", as
 * {@code CLASSPATH=<this base.apk> app_process /system/bin dev.rhizome.example.RootWorker}
 * and talks to it over stdin/stdout: u32 big-endian length + protobuf Frame. Requests arrive
 * with the bare operation name ({@code hello}, not {@code mod.dev.rhizome.example.hello}) and
 * a ModuleCall body; answers carry a ModuleResult (or an Error). The daemon has already checked
 * that the caller may use this module. stdout carries frames only; stderr goes to
 * {@code <state>/logs/module-dev.rhizome.example.log}.
 */
public final class RootWorker {
    private static final int MAX_FRAME = 16 * 1024 * 1024;

    public static void main(String[] args) {
        FileOutputStream rawOut = new FileOutputStream(FileDescriptor.out);
        System.setOut(System.err); // keep stray prints out of the frame stream
        DataInputStream in = new DataInputStream(new BufferedInputStream(new FileInputStream(FileDescriptor.in)));
        DataOutputStream out = new DataOutputStream(new BufferedOutputStream(rawOut));
        System.err.println("example worker: ready (uid " + android.os.Process.myUid() + ")");
        while (true) {
            Frame f;
            try {
                int len = in.readInt();
                if (len < 0 || len > MAX_FRAME) throw new IOException("bad frame length " + len);
                byte[] body = new byte[len];
                in.readFully(body);
                f = Frame.parseFrom(body);
            } catch (EOFException e) {
                System.exit(0); // the daemon closed the pipe (idle stop or shutdown)
                return;
            } catch (IOException e) {
                System.err.println("example worker: read failed: " + e);
                System.exit(4);
                return;
            }
            Response resp = f.getKindCase() == Frame.KindCase.REQUEST
                    ? handle(f.getRequest())
                    : Response.newBuilder().setError(error(ErrorCode.INVALID_REQUEST, "worker", "expected a Request frame")).build();
            try {
                byte[] b = Frame.newBuilder().setResponse(resp).build().toByteArray();
                out.writeInt(b.length);
                out.write(b);
                out.flush();
            } catch (IOException e) {
                System.exit(0);
                return;
            }
        }
    }

    static Response handle(Request r) {
        Response.Builder b = Response.newBuilder().setRequestId(r.getRequestId());
        String op = r.getOperation();
        if (op.equals("hello")) {
            String text = "hello from root, uid=" + android.os.Process.myUid()
                    + ", kernel=" + System.getProperty("os.version");
            String in = r.getModuleCall().getPayload().toStringUtf8();
            if (!in.isEmpty()) text += ", you said: " + in;
            return b.setModuleResult(ModuleResult.newBuilder()
                    .setPayload(com.google.protobuf.ByteString.copyFrom(text, StandardCharsets.UTF_8))).build();
        }
        return b.setError(error(ErrorCode.UNSUPPORTED_OPERATION, op, "the example module only serves `hello`")).build();
    }

    static Error error(ErrorCode code, String op, String reason) {
        return Error.newBuilder().setCode(code).setOperation(op).setReason(reason).setBackend("module:dev.rhizome.example").build();
    }
}
