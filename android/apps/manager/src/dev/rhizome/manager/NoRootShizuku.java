package dev.rhizome.manager;

import android.content.Context;
import android.os.Binder;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Parcel;
import android.os.ParcelFileDescriptor;
import android.os.RemoteException;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/**
 * The manager as a client of the <b>Shizuku app</b> (RikkaApps/Shizuku), for no-root mode
 * (docs/NOROOT.md): with Shizuku running in adb mode, its server is a uid 2000 process, and
 * {@code newProcess} starts programs as shell. That is how the manager starts the no-root daemon
 * and reaches it (a relay process per session), without a computer.
 *
 * Hand-written client, the same protocol the Shizuku API library speaks (Shizuku-API 13,
 * IShizukuService.aidl; transaction code = FIRST_CALL_TRANSACTION + AIDL id) and the same shape
 * as android/apps/shizuku-test: the server delivers its binder to
 * ({@link NoRootProvider}, {@code sendBinder}), then the manager attaches, asks for permission (Shizuku shows its own
 * prompt) and calls newProcess.
 */
final class NoRootShizuku {
    static final String SHIZUKU_PACKAGE = "moe.shizuku.privileged.api";
    private static final String SERVICE = "moe.shizuku.server.IShizukuService";
    private static final String APPLICATION = "moe.shizuku.server.IShizukuApplication";
    private static final String REMOTE_PROCESS = "moe.shizuku.server.IRemoteProcess";
    static final String EXTRA_BINDER = "moe.shizuku.privileged.api.intent.extra.BINDER";
    // IShizukuService codes (AIDL id + 1)
    private static final int GET_UID = 4, NEW_PROCESS = 8, REQUEST_PERMISSION = 15, CHECK_SELF_PERMISSION = 16, ATTACH_APPLICATION = 18;
    // IRemoteProcess codes
    private static final int RP_OUTPUT = 1, RP_INPUT = 2, RP_WAIT_FOR = 4, RP_DESTROY = 6;

    private static volatile IBinder binder;
    private static volatile boolean attached;
    private static volatile CountDownLatch binderArrived = new CountDownLatch(1);
    private static volatile CountDownLatch permissionAnswered;
    private static volatile boolean permissionAllowed;

    private NoRootShizuku() {}

    /** Whether a live Shizuku binder has arrived. */
    static boolean alive() {
        IBinder b = binder;
        return b != null && b.pingBinder();
    }

    /** Waits up to {@code ms} for the binder (it arrives shortly after the app starts). */
    static boolean awaitBinder(long ms) {
        if (alive()) return true;
        try {
            binderArrived.await(ms, TimeUnit.MILLISECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        return alive();
    }

    static void onBinder(Context ctx, IBinder b) {
        if (alive()) return; // like the library: keep the live binder
        binder = b;
        attached = false;
        try {
            attach(ctx.getPackageName());
        } catch (Exception e) {
            android.util.Log.w("Rhizome", "Shizuku attach failed", e);
        }
        binderArrived.countDown();
    }

    private static IBinder need() throws IOException {
        IBinder b = binder;
        if (b == null || !b.pingBinder()) throw new IOException("Shizuku is not running (open the Shizuku app and start it)");
        return b;
    }

    /** IShizukuApplication: bindApplication (2), dispatchRequestPermissionResult (3). */
    private static final Binder APP = new Binder() {
        @Override
        protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws RemoteException {
            if (code == 2) {
                data.enforceInterface(APPLICATION);
                attached = true;
                return true;
            }
            if (code == 3) {
                data.enforceInterface(APPLICATION);
                data.readInt(); // request code
                Bundle b = data.readInt() != 0 ? Bundle.CREATOR.createFromParcel(data) : new Bundle();
                permissionAllowed = b.getBoolean("shizuku:request-permission-reply-allowed", false);
                CountDownLatch l = permissionAnswered;
                if (l != null) l.countDown();
                return true;
            }
            return super.onTransact(code, data, reply, flags);
        }
    };

    private static void attach(String pkg) throws RemoteException, IOException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            d.writeStrongBinder(APP);
            Bundle args = new Bundle();
            args.putString("shizuku:attach-package-name", pkg);
            args.putInt("shizuku:attach-api-version", 13);
            d.writeInt(1);
            args.writeToParcel(d, 0);
            need().transact(ATTACH_APPLICATION, d, r, 0);
            r.readException();
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    private static int intCall(int code) throws IOException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            need().transact(code, d, r, 0);
            r.readException();
            return r.readInt();
        } catch (RemoteException | RuntimeException e) {
            throw new IOException("Shizuku call failed: " + e, e);
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    /** uid of the Shizuku server: 2000 in adb mode, 0 when Shizuku was started with root. */
    static int serverUid() throws IOException {
        return intCall(GET_UID);
    }

    static boolean permitted() throws IOException {
        return intCall(CHECK_SELF_PERMISSION) != 0;
    }

    /** Asks Shizuku for permission (Shizuku shows its prompt); waits up to 60 s for the answer. */
    static boolean requestPermission() throws IOException {
        if (permitted()) return true;
        CountDownLatch l = new CountDownLatch(1);
        permissionAnswered = l;
        permissionAllowed = false;
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            d.writeInt(1);
            need().transact(REQUEST_PERMISSION, d, r, 0);
            r.readException();
        } catch (RemoteException | RuntimeException e) {
            throw new IOException("Shizuku permission request failed: " + e, e);
        } finally {
            d.recycle();
            r.recycle();
        }
        try {
            l.await(60, TimeUnit.SECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        return permissionAllowed || permitted();
    }

    /** A process started by the Shizuku server (as its uid). */
    static final class Proc {
        private final IBinder remote;
        final OutputStream stdin;
        final InputStream stdout;

        private Proc(IBinder remote, OutputStream stdin, InputStream stdout) {
            this.remote = remote;
            this.stdin = stdin;
            this.stdout = stdout;
        }

        int waitFor() throws IOException {
            Parcel d = Parcel.obtain(), r = Parcel.obtain();
            try {
                d.writeInterfaceToken(REMOTE_PROCESS);
                remote.transact(RP_WAIT_FOR, d, r, 0);
                r.readException();
                return r.readInt();
            } catch (RemoteException | RuntimeException e) {
                throw new IOException(e);
            } finally {
                d.recycle();
                r.recycle();
            }
        }

        void destroy() {
            try {
                stdin.close();
            } catch (IOException ignored) {
            }
            try {
                stdout.close();
            } catch (IOException ignored) {
            }
            Parcel d = Parcel.obtain(), r = Parcel.obtain();
            try {
                d.writeInterfaceToken(REMOTE_PROCESS);
                remote.transact(RP_DESTROY, d, r, 0);
            } catch (RemoteException | RuntimeException ignored) {
            } finally {
                d.recycle();
                r.recycle();
            }
        }
    }

    private static ParcelFileDescriptor pfd(IBinder remote, int code) throws RemoteException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(REMOTE_PROCESS);
            remote.transact(code, d, r, 0);
            r.readException();
            return r.readInt() != 0 ? ParcelFileDescriptor.CREATOR.createFromParcel(r) : null;
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    /** newProcess(cmd, null, null): needs Shizuku permission. */
    static Proc start(String... cmd) throws IOException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        IBinder proc;
        try {
            d.writeInterfaceToken(SERVICE);
            d.writeStringArray(cmd);
            d.writeStringArray(null);
            d.writeString(null);
            need().transact(NEW_PROCESS, d, r, 0);
            r.readException();
            proc = r.readStrongBinder();
        } catch (RemoteException | RuntimeException e) {
            throw new IOException("Shizuku newProcess failed: " + e.getMessage(), e);
        } finally {
            d.recycle();
            r.recycle();
        }
        if (proc == null) throw new IOException("Shizuku newProcess returned nothing");
        try {
            ParcelFileDescriptor in = pfd(proc, RP_OUTPUT), out = pfd(proc, RP_INPUT);
            if (in == null || out == null) throw new IOException("Shizuku gave no process streams");
            return new Proc(proc, new ParcelFileDescriptor.AutoCloseOutputStream(in), new ParcelFileDescriptor.AutoCloseInputStream(out));
        } catch (RemoteException e) {
            throw new IOException(e);
        }
    }

    /** Runs {@code cmd} to completion and returns its stdout (at most 64 KiB). */
    static String run(String... cmd) throws IOException {
        Proc p = start(cmd);
        try {
            p.stdin.close();
            byte[] buf = new byte[64 * 1024];
            int n = 0, k;
            while (n < buf.length && (k = p.stdout.read(buf, n, buf.length - n)) > 0) n += k;
            p.waitFor();
            return new String(buf, 0, n, java.nio.charset.StandardCharsets.UTF_8);
        } finally {
            p.destroy();
        }
    }
}
