package com.example.rhizome.mymodule;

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
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.HashMap;
import java.util.Map;

import com.google.protobuf.ByteString;

import dev.rhizome.proto.Protocol.Error;
import dev.rhizome.proto.Protocol.ErrorCode;
import dev.rhizome.proto.Protocol.Frame;
import dev.rhizome.proto.Protocol.ModuleResult;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;

/**
 * The module's root worker (docs/MODULE_AUTHORS.md, docs/MODULES.md "Root workers").
 *
 * The daemon starts it as {@code CLASSPATH=<base.apk> app_process /system/bin <this class>},
 * as root, once the user enabled the module with "runs as root", and stops it after 2 minutes
 * without calls. It speaks the daemon's framing on stdin/stdout: a u32 big-endian length, then
 * a protobuf {@code Frame}. Each {@code Request} carries the bare operation name (as declared in
 * {@code rhizome.module.operations}) and a {@code ModuleCall{payload}} body; answer each with
 * exactly one {@code Response} with the same request_id: {@code ModuleResult{payload}} or an
 * {@code Error}. The daemon has already checked that the caller holds {@code mod.<package>};
 * still treat the payload as untrusted input. stdout carries frames only: everything else goes
 * to stderr, which the daemon writes to {@code <state>/logs/module-<package>.log}
 * ({@code rhizome logs module <package>}).
 *
 * Add an operation: list it in the manifest, then add a handler to {@link #OPS}.
 */
public final class RootWorker {
    private static final int MAX_FRAME = 16 * 1024 * 1024;
    private static final String BACKEND = "module:com.example.rhizome.mymodule";

    /** An operation: payload in, payload out; throw {@link Failure} for a structured error. */
    interface Op {
        byte[] run(byte[] payload) throws Exception;
    }

    /** A structured error answer (code + reason) instead of a generic INTERNAL. */
    static final class Failure extends Exception {
        private static final long serialVersionUID = 1L;
        final ErrorCode code;

        Failure(ErrorCode code, String reason) {
            super(reason);
            this.code = code;
        }
    }

    private static final Map<String, Op> OPS = new HashMap<>();

    static {
        // ping: echoes the payload (UTF-8), to check the module is reachable.
        OPS.put("ping", p -> ("pong" + (p.length > 0 ? ": " + new String(p, StandardCharsets.UTF_8) : "")).getBytes(StandardCharsets.UTF_8));
        // uptime: seconds since boot, read from /proc/uptime (a kernel interface, not a shell).
        OPS.put("uptime", p -> {
            String s = new String(Files.readAllBytes(Paths.get("/proc/uptime")), StandardCharsets.US_ASCII).trim();
            String first = s.split("\\s+")[0];
            if (first.isEmpty()) throw new Failure(ErrorCode.INTERNAL, "/proc/uptime is empty");
            return first.getBytes(StandardCharsets.UTF_8);
        });
    }

    public static void main(String[] args) {
        FileOutputStream rawOut = new FileOutputStream(FileDescriptor.out);
        System.setOut(System.err); // keep stray prints out of the frame stream
        DataInputStream in = new DataInputStream(new BufferedInputStream(new FileInputStream(FileDescriptor.in)));
        DataOutputStream out = new DataOutputStream(new BufferedOutputStream(rawOut));
        System.err.println("worker ready (uid " + android.os.Process.myUid() + ")");
        while (true) {
            Frame f;
            try {
                int len = in.readInt();
                if (len < 0 || len > MAX_FRAME) throw new IOException("bad frame length " + len);
                byte[] body = new byte[len];
                in.readFully(body);
                f = Frame.parseFrom(body);
            } catch (EOFException e) {
                System.exit(0); // the daemon closed the pipe: idle stop, disable or shutdown
                return;
            } catch (IOException e) {
                System.err.println("read failed: " + e);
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
        String name = r.getOperation();
        Op op = OPS.get(name);
        if (op == null) return b.setError(error(ErrorCode.UNSUPPORTED_OPERATION, name, "this module does not serve `" + name + "`")).build();
        try {
            byte[] result = op.run(r.getModuleCall().getPayload().toByteArray());
            return b.setModuleResult(ModuleResult.newBuilder().setPayload(ByteString.copyFrom(result))).build();
        } catch (Failure e) {
            return b.setError(error(e.code, name, e.getMessage())).build();
        } catch (Exception e) {
            System.err.println(name + " failed: " + e);
            return b.setError(error(ErrorCode.INTERNAL, name, e.toString())).build();
        }
    }

    static Error error(ErrorCode code, String op, String reason) {
        return Error.newBuilder().setCode(code).setOperation(op).setReason(reason == null ? "" : reason).setBackend(BACKEND).build();
    }
}
