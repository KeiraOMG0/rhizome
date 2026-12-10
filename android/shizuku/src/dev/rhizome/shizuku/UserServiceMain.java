package dev.rhizome.shizuku;

import android.content.Context;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;

import dev.rhizome.shizuku.core.Codes;

/**
 * A Shizuku user service process (docs/SHIZUKU.md "User services"), started by a Rhizome
 * Shizuku server with its own identity:
 * <pre>
 * app_process /system/bin --nice-name=&lt;pkg&gt;:&lt;suffix&gt; dev.rhizome.shizuku.UserServiceMain
 *     --token=&lt;token&gt; --package=&lt;pkg&gt; --class=&lt;class&gt; --uid=&lt;calling uid&gt;
 * </pre>
 * Like upstream (Shizuku-API server-shared UserService.create): load the app's class from its
 * APK through a package context and instantiate it (constructor taking a Context, else the
 * no-argument one); it must be an IBinder. Then report back to the server that started us:
 * upstream relays through the Shizuku manager app's provider; Rhizome has no such app, so it
 * asks the client app's own ShizukuProvider for the server binder it holds ({@code getBinder})
 * and calls {@code attachUserService(binder, {token})} on it. The process exits when the server
 * dies (as upstream) or when the service calls System.exit (its destroy transaction).
 */
public final class UserServiceMain {
    private UserServiceMain() {}

    private static IBinder server; // keep a reference: the death link needs it

    public static void main(String[] args) {
        String token = null, pkg = null, cls = null;
        int uid = -1;
        for (String a : args) {
            if (a.startsWith("--token=")) token = a.substring(8);
            else if (a.startsWith("--package=")) pkg = a.substring(10);
            else if (a.startsWith("--class=")) cls = a.substring(8);
            else if (a.startsWith("--uid=")) uid = Integer.parseInt(a.substring(6));
        }
        if (token == null || pkg == null || cls == null || uid < 0) {
            System.err.println("usage: UserServiceMain --token= --package= --class= --uid=");
            System.exit(2);
        }
        int userId = uid / Hidden.PER_USER_RANGE;
        IBinder service;
        try {
            Context system = Hidden.systemContext();
            Context context = Hidden.packageContext(system, pkg, userId);
            Class<?> c = context.getClassLoader().loadClass(cls);
            Object o;
            try {
                o = c.getConstructor(Context.class).newInstance(context);
            } catch (NoSuchMethodException e) {
                o = c.getConstructor().newInstance();
            }
            service = (IBinder) o;
        } catch (Throwable t) {
            System.err.println("cannot create " + pkg + "/" + cls + ": " + t);
            System.exit(1);
            return;
        }
        try {
            server = serverBinder(pkg, userId);
            if (server == null) {
                System.err.println(pkg + " holds no live Shizuku binder (is it still running?); exiting");
                System.exit(1);
            }
            attach(server, service, token);
            server.linkToDeath(() -> {
                System.err.println("the Shizuku server is gone; exiting");
                System.exit(0);
            }, 0);
        } catch (Throwable t) {
            System.err.println("cannot report to the Shizuku server: " + t);
            System.exit(1);
        }
        System.err.println("user service " + cls + " ready");
        Looper.loop();
        System.exit(0);
    }

    /** The app's ShizukuProvider hands out the server binder its process holds; retried while the
     *  app (re)starts. */
    private static IBinder serverBinder(String pkg, int userId) throws InterruptedException {
        Throwable last = null;
        for (int i = 0; i < 10; i++) {
            try {
                IBinder b = Hidden.providerBinder(pkg, userId);
                if (b != null) return b;
            } catch (Throwable t) {
                last = t;
            }
            Thread.sleep(300);
        }
        if (last != null) System.err.println("getBinder from " + pkg + Codes.PROVIDER_SUFFIX + ": " + last);
        return null;
    }

    private static void attach(IBinder server, IBinder service, String token) throws Exception {
        Parcel d = Parcel.obtain(), r = Parcel.obtain();
        try {
            d.writeInterfaceToken(Codes.SERVICE);
            d.writeStrongBinder(service);
            Bundle opts = new Bundle();
            opts.putString(Codes.US_TOKEN, token);
            d.writeInt(1);
            opts.writeToParcel(d, 0);
            server.transact(Codes.ATTACH_USER_SERVICE, d, r, 0);
            r.readException();
        } finally {
            d.recycle();
            r.recycle();
        }
    }
}
