package dev.rhizome.shizukutest;

import android.content.ComponentName;
import android.content.Context;
import android.os.Binder;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Parcel;
import android.os.ParcelFileDescriptor;
import android.os.RemoteException;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.function.Consumer;

/**
 * A minimal hand-written Shizuku API client (what rikka.shizuku.Shizuku does): attach with an
 * IShizukuApplication binder, request permission, newProcess, getSystemProperty, transactRemote.
 * Codes from Shizuku-API 13 (FIRST_CALL_TRANSACTION + AIDL id).
 */
final class Client {
    static final String SERVICE = "moe.shizuku.server.IShizukuService";
    static final String APPLICATION = "moe.shizuku.server.IShizukuApplication";
    static final String REMOTE_PROCESS = "moe.shizuku.server.IRemoteProcess";

    private static volatile IBinder binder;
    private static final List<Consumer<String>> listeners = new ArrayList<>();
    static volatile int serverUid = -1;
    static volatile int serverVersion = -1;
    static volatile boolean granted;

    private Client() {}

    static IBinder binder() {
        return binder;
    }

    static boolean alive() {
        IBinder b = binder;
        return b != null && b.pingBinder();
    }

    static synchronized void listen(Consumer<String> l) {
        listeners.add(l);
    }

    static synchronized void log(String s) {
        for (Consumer<String> l : listeners) l.accept(s);
        System.out.println("shizuku-test: " + s);
    }

    static void onBinder(Context ctx, IBinder b) {
        binder = b;
        log("binder received");
        try {
            attach(ctx.getPackageName());
        } catch (Exception e) {
            log("attach failed: " + e);
        }
    }

    /** IShizukuApplication: bindApplication (2) and dispatchRequestPermissionResult (3), oneway. */
    private static final Binder APP = new Binder() {
        @Override
        protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws RemoteException {
            if (code == 2) {
                data.enforceInterface(APPLICATION);
                Bundle b = data.readInt() != 0 ? Bundle.CREATOR.createFromParcel(data) : new Bundle();
                serverUid = b.getInt("shizuku:attach-reply-uid", -1);
                serverVersion = b.getInt("shizuku:attach-reply-version", -1);
                granted = b.getBoolean("shizuku:attach-reply-permission-granted", false);
                log("bindApplication: server uid=" + serverUid + " version=" + serverVersion + " patch=" + b.getInt("shizuku:attach-reply-patch-version", -1)
                        + " secontext=" + b.getString("shizuku:attach-reply-secontext") + " granted=" + granted
                        + " rationale=" + b.getBoolean("shizuku:attach-reply-should-show-request-permission-rationale", false));
                return true;
            }
            if (code == 3) {
                data.enforceInterface(APPLICATION);
                int requestCode = data.readInt();
                Bundle b = data.readInt() != 0 ? Bundle.CREATOR.createFromParcel(data) : new Bundle();
                granted = b.getBoolean("shizuku:request-permission-reply-allowed", false);
                log("permission result for request " + requestCode + ": allowed=" + granted + " onetime=" + b.getBoolean("shizuku:request-permission-reply-is-onetime", false));
                return true;
            }
            return super.onTransact(code, data, reply, flags);
        }
    };

    // ---- user services (Shizuku.bindUserService): IShizukuServiceConnection, oneway
    static final String SERVICE_CONNECTION = "moe.shizuku.server.IShizukuServiceConnection";
    static volatile IBinder userService;

    private static final Binder CONNECTION = new Binder() {
        @Override
        protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws RemoteException {
            if (code == 1) { // connected(IBinder)
                data.enforceInterface(SERVICE_CONNECTION);
                IBinder b = data.readStrongBinder();
                userService = b;
                log("user service connected");
                try {
                    if (b != null) b.linkToDeath(() -> {
                        userService = null;
                        log("user service died");
                    }, 0);
                } catch (RemoteException e) {
                    log("user service already dead");
                }
                return true;
            }
            if (code == 2) { // died()
                data.enforceInterface(SERVICE_CONNECTION);
                userService = null;
                log("user service died (server)");
                return true;
            }
            return super.onTransact(code, data, reply, flags);
        }
    };

    static { CONNECTION.attachInterface(null, SERVICE_CONNECTION); }

    private static Bundle userServiceArgs(String pkg, boolean daemon, int version, boolean noCreate) {
        Bundle b = new Bundle();
        b.putParcelable("shizuku:user-service-arg-component", new ComponentName(pkg, TestUserService.class.getName()));
        b.putBoolean("shizuku:user-service-arg-debuggable", false);
        b.putInt("shizuku:user-service-arg-version-code", version);
        b.putBoolean("shizuku:user-service-arg-daemon", daemon);
        b.putBoolean("shizuku:user-service-arg-use-32-bit-app-process", false);
        b.putString("shizuku:user-service-arg-process-name", "test_service");
        if (noCreate) b.putBoolean("shizuku:user-service-arg-no-create", true);
        return b;
    }

    /** addUserService (12): bind (or with noCreate, peek). Returns the server's int answer. */
    static int addUserService(String pkg, boolean daemon, boolean noCreate) throws RemoteException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            d.writeStrongBinder(CONNECTION);
            d.writeInt(1);
            userServiceArgs(pkg, daemon, 1, noCreate).writeToParcel(d, 0);
            need().transact(12, d, r, 0);
            r.readException();
            return r.readInt();
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    /** removeUserService (13) with remove=true: the server sends destroy and stops the process. */
    static int removeUserService(String pkg) throws RemoteException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            d.writeStrongBinder(CONNECTION);
            Bundle b = new Bundle();
            b.putParcelable("shizuku:user-service-arg-component", new ComponentName(pkg, TestUserService.class.getName()));
            b.putBoolean("shizuku:user-service-remove", true);
            d.writeInt(1);
            b.writeToParcel(d, 0);
            need().transact(13, d, r, 0);
            r.readException();
            return r.readInt();
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    /** TestUserService.WHOAMI on the bound service. */
    static String userServiceWhoami() throws RemoteException {
        IBinder s = userService;
        if (s == null) throw new IllegalStateException("no user service bound yet");
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(TestUserService.DESCRIPTOR);
            s.transact(TestUserService.WHOAMI, d, r, 0);
            r.readException();
            return r.readString();
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    static boolean boolCall(int code) throws RemoteException {
        return intCall(code) != 0;
    }

    static String getSELinuxContext() throws RemoteException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            need().transact(9, d, r, 0);
            r.readException();
            return r.readString();
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    private static IBinder need() {
        IBinder b = binder;
        if (b == null) throw new IllegalStateException("no binder yet: is Rhizome's Shizuku server enabled? (rhizome shizuku status)");
        return b;
    }

    static void attach(String pkg) throws RemoteException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            d.writeStrongBinder(APP);
            Bundle args = new Bundle();
            args.putString("shizuku:attach-package-name", pkg);
            args.putInt("shizuku:attach-api-version", 13);
            d.writeInt(1);
            args.writeToParcel(d, 0);
            need().transact(18, d, r, 0);
            r.readException();
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    static void requestPermission(int requestCode) throws RemoteException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            d.writeInt(requestCode);
            need().transact(15, d, r, 0);
            r.readException();
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    static int intCall(int code) throws RemoteException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            need().transact(code, d, r, 0);
            r.readException();
            return r.readInt();
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    static String getSystemProperty(String name) throws RemoteException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            d.writeString(name);
            d.writeString("?");
            need().transact(10, d, r, 0);
            r.readException();
            return r.readString();
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    /** newProcess(cmd, null, null), then read stdout and waitFor. */
    static String run(String... cmd) throws Exception {
        IBinder proc;
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            d.writeStringArray(cmd);
            d.writeStringArray(null);
            d.writeString(null);
            need().transact(8, d, r, 0);
            r.readException();
            proc = r.readStrongBinder();
        } finally {
            d.recycle();
            r.recycle();
        }
        ParcelFileDescriptor out;
        d = Parcel.obtain();
        r = Parcel.obtain();
        try {
            d.writeInterfaceToken(REMOTE_PROCESS);
            proc.transact(2, d, r, 0);
            r.readException();
            out = r.readInt() != 0 ? ParcelFileDescriptor.CREATOR.createFromParcel(r) : null;
        } finally {
            d.recycle();
            r.recycle();
        }
        ByteArrayOutputStream buf = new ByteArrayOutputStream();
        try (InputStream in = new ParcelFileDescriptor.AutoCloseInputStream(out)) {
            byte[] b = new byte[4096];
            int n;
            while ((n = in.read(b)) > 0) buf.write(b, 0, n);
        }
        d = Parcel.obtain();
        r = Parcel.obtain();
        int exit;
        try {
            d.writeInterfaceToken(REMOTE_PROCESS);
            proc.transact(4, d, r, 0);
            r.readException();
            exit = r.readInt();
        } finally {
            d.recycle();
            r.recycle();
        }
        return buf.toString(StandardCharsets.UTF_8.name()).trim() + " (exit " + exit + ")";
    }

    /**
     * transactRemote (code 1) of INTERFACE_TRANSACTION to {@code target}: the server forwards it
     * with its own identity and the reply carries the target's interface descriptor.
     */
    static String remoteDescriptor(IBinder target) throws RemoteException {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(SERVICE);
            d.writeStrongBinder(target);
            d.writeInt(IBinder.INTERFACE_TRANSACTION);
            d.writeInt(0); // flags (API 13 clients)
            need().transact(1, d, r, 0);
            return r.readString();
        } finally {
            d.recycle();
            r.recycle();
        }
    }
}
