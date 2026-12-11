package dev.rhizome.helper;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.EOFException;
import java.io.FileDescriptor;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;

import dev.rhizome.proto.Protocol.Error;
import dev.rhizome.proto.Protocol.ErrorCode;
import dev.rhizome.proto.Protocol.Frame;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;

/**
 * Rhizome framework helper. Started by the root daemon as
 * {@code CLASSPATH=<module>/bin/helper.jar app_process /system/bin dev.rhizome.helper.Main}
 * and spoken to over stdin/stdout with the daemon's own framing (u32 big-endian length +
 * protobuf Frame). The daemon has already checked capabilities; this process only performs
 * apps.* operations, the "android" source of diag.* (see Diag) and the daemon's internal
 * modules.scan, with the typed framework APIs.
 * stdout carries frames only: anything else printed goes to stderr (the daemon writes that to
 * logs/helper.log).
 */
public final class Main {
    private static final int MAX_FRAME = 16 * 1024 * 1024;

    public static void main(String[] args) {
        FileOutputStream rawOut = new FileOutputStream(FileDescriptor.out);
        System.setOut(System.err); // keep stray prints out of the frame stream
        DataInputStream in = new DataInputStream(new BufferedInputStream(new FileInputStream(FileDescriptor.in)));
        DataOutputStream out = new DataOutputStream(new BufferedOutputStream(rawOut));

        Packages packages;
        Modules modules;
        Diag diag;
        try {
            android.content.Context ctx = Env.systemContext();
            packages = new Packages(ctx);
            modules = new Modules(ctx);
            diag = new Diag(ctx);
        } catch (Throwable t) {
            System.err.println("helper: cannot get a system context: " + t);
            t.printStackTrace();
            System.exit(3);
            return;
        }
        System.err.println("helper: ready");

        while (true) {
            Frame f;
            try {
                f = read(in);
            } catch (EOFException e) {
                System.exit(0); // daemon closed the pipe
                return;
            } catch (IOException e) {
                System.err.println("helper: read failed: " + e);
                System.exit(4);
                return;
            }
            Response resp;
            if (f.getKindCase() != Frame.KindCase.REQUEST) {
                resp = Response.newBuilder().setError(error(ErrorCode.INVALID_REQUEST, "helper", "expected a Request frame")).build();
            } else {
                resp = handle(packages, modules, diag, f.getRequest());
            }
            try {
                write(out, Frame.newBuilder().setResponse(resp).build());
            } catch (IOException e) {
                System.exit(0);
                return;
            }
        }
    }

    static Response handle(Packages p, Modules m, Diag d, Request r) {
        Response.Builder b = Response.newBuilder().setRequestId(r.getRequestId());
        String op = r.getOperation();
        try {
            switch (op) {
                case "apps.list":
                    return b.setAppList(p.forUser(r.getAppsList().getUser()).list(r.getAppsList())).build();
                case "apps.info":
                    return b.setAppDetail(p.forUser(r.getAppInfo().getUser()).info(r.getAppInfo().getPackage())).build();
                case "users.list":
                    return b.setUsers(Users.list(p.context())).build();
                case "apps.install":
                    return b.setAppOp(p.install(r.getAppInstall())).build();
                case "apps.uninstall":
                    return b.setAppOp(p.uninstall(r.getAppUninstall())).build();
                case "apps.enable":
                case "apps.disable":
                    return b.setAppOp(p.setEnabled(r.getAppSetEnabled().getPackage(), op.equals("apps.enable"))).build();
                case "apps.permission":
                    return b.setAppOp(p.setPermission(r.getAppPermissionSet())).build();
                case "apps.storage":
                    return b.setAppStorage(p.storage(r.getAppStorage().getPackage())).build();
                case "apps.stop":
                    return b.setAppOp(p.forUser(r.getAppStop().getUser()).forceStop(r.getAppStop().getPackage())).build();
                case "backup.install": // internal: only the daemon's backup.restore sends it
                    return b.setAppOp(p.forUser(r.getBackupInstall().getUser()).installApks(r.getBackupInstall())).build();
                case "manager.network.query": // internal: only the daemon's manager.network.* sends these
                case "manager.network.remove":
                    return b.setManagerNetwork(NetPolicy.handle(op, r.getManagerNetworkHelper())).build();
                case "modules.scan": // internal: only the daemon itself sends it (never routed for clients)
                    return b.setModuleCandidates(m.scan()).build();
                // the "android" diagnostics source (the daemon routes diag.<topic> here and fills meta)
                case "diag.services":
                    return b.setDiagServices(d.services(r.getDiag())).build();
                case "diag.battery":
                    return b.setDiagBattery(d.battery()).build();
                case "diag.thermal":
                    return b.setDiagThermal(d.thermal()).build();
                case "diag.display":
                    return b.setDiagDisplay(d.display()).build();
                case "diag.storage":
                    return b.setDiagStorage(d.storage()).build();
                case "diag.network":
                    return b.setDiagNetwork(d.network()).build();
                default:
                    return b.setError(error(ErrorCode.UNSUPPORTED_OPERATION, op, "the helper does not implement this operation")).build();
            }
        } catch (HelperException e) {
            return b.setError(error(e.code, op, e.getMessage()).toBuilder().setTarget(e.target)).build();
        } catch (SecurityException e) {
            return b.setError(error(ErrorCode.PERMISSION_DENIED, op, "framework refused: " + e.getMessage())).build();
        } catch (Throwable t) {
            System.err.println("helper: " + op + " failed: " + t);
            t.printStackTrace();
            return b.setError(error(ErrorCode.INTERNAL, op, t.toString())).build();
        }
    }

    static Error error(ErrorCode code, String op, String reason) {
        String backend = op != null && op.startsWith("diag.") ? "android" : "packagemanager";
        return Error.newBuilder().setCode(code).setOperation(op).setReason(reason == null ? "" : reason).setBackend(backend).build();
    }

    private static Frame read(DataInputStream in) throws IOException {
        int len = in.readInt();
        if (len < 0 || len > MAX_FRAME) throw new IOException("bad frame length " + len);
        byte[] body = new byte[len];
        in.readFully(body);
        return Frame.parseFrom(body);
    }

    private static void write(DataOutputStream out, Frame f) throws IOException {
        byte[] body = f.toByteArray();
        out.writeInt(body.length);
        out.write(body);
        out.flush();
    }

    /** An expected failure with a structured code (NOT_FOUND, INVALID_REQUEST, ...). */
    static final class HelperException extends Exception {
        final ErrorCode code;
        final String target;

        HelperException(ErrorCode code, String target, String reason) {
            super(reason);
            this.code = code;
            this.target = target == null ? "" : target;
        }
    }
}
