package dev.rhizome.shizuku;

import android.os.Binder;
import android.os.IBinder;
import android.os.Parcel;

import java.io.BufferedReader;
import java.io.File;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;

import dev.rhizome.shizuku.core.Codes;
import dev.rhizome.shizuku.core.UserServices;

/**
 * Android side of {@link UserServices}: starts user service processes, makes the oneway
 * binder calls and watches binder deaths (docs/SHIZUKU.md "User services").
 *
 * A user service runs as
 * <pre>
 * CLASSPATH=&lt;this jar&gt; app_process /system/bin --nice-name=&lt;pkg&gt;:&lt;suffix&gt;
 *     dev.rhizome.shizuku.UserServiceMain --token=… --package=… --class=… --uid=…
 * </pre>
 * started by this server, so it has the server's identity (uid 0 or 2000 and its SELinux
 * domain), like upstream where the Shizuku server starts it. Its output goes to this server's
 * log, prefixed with the process name.
 */
final class UserServiceHost implements UserServices.Host {
    private static final long KILL_GRACE_MS = 3_000;
    private final ExecutorService async = Executors.newCachedThreadPool(r -> {
        Thread t = new Thread(r, "rhizome-user-service");
        t.setDaemon(true);
        return t;
    });

    /** The jar this server runs from (CLASSPATH), which also holds UserServiceMain. */
    private static String classPath() {
        String cp = System.getProperty("java.class.path");
        if (cp == null || cp.isEmpty()) cp = System.getenv("CLASSPATH");
        if (cp == null || cp.isEmpty()) throw new IllegalStateException("cannot tell this server's jar (CLASSPATH)");
        return cp;
    }

    static List<String> command(UserServices.Record r, boolean has32) {
        String appProcess = r.use32Bit && has32 ? "/system/bin/app_process32" : "/system/bin/app_process";
        List<String> cmd = new ArrayList<>();
        cmd.add(appProcess);
        cmd.add("/system/bin");
        cmd.add("--nice-name=" + r.packageName + ":" + r.processSuffix);
        cmd.add(UserServiceMain.class.getName());
        cmd.add("--token=" + r.token);
        cmd.add("--package=" + r.packageName);
        cmd.add("--class=" + r.className);
        cmd.add("--uid=" + r.uid);
        return cmd;
    }

    @Override
    public Object start(UserServices.Record r) throws Exception {
        ProcessBuilder pb = new ProcessBuilder(command(r, new File("/system/bin/app_process32").exists()));
        pb.environment().put("CLASSPATH", classPath());
        pb.redirectErrorStream(true);
        Process p = pb.start();
        p.getOutputStream().close();
        String name = r.packageName + ":" + r.processSuffix;
        System.err.println("shizuku: starting user service " + r.packageName + "/" + r.className + " as " + name + " (uid " + r.uid + ", daemon=" + r.daemon() + ")");
        async.execute(() -> {
            try (BufferedReader in = new BufferedReader(new InputStreamReader(p.getInputStream(), StandardCharsets.UTF_8))) {
                String line;
                while ((line = in.readLine()) != null) System.err.println("  [" + name + "] " + line);
            } catch (Exception ignored) {
                // process gone
            }
        });
        return p;
    }

    private static void oneway(IBinder target, String descriptor, int code, IBinder arg) {
        Parcel d = Parcel.obtain();
        try {
            d.writeInterfaceToken(descriptor);
            if (arg != null) d.writeStrongBinder(arg);
            target.transact(code, d, null, Binder.FLAG_ONEWAY);
        } catch (Exception e) {
            System.err.println("shizuku: user service call " + code + " failed: " + e);
        } finally {
            d.recycle();
        }
    }

    @Override
    public void connected(Object conn, Object service) {
        oneway((IBinder) conn, Codes.SERVICE_CONNECTION, Codes.CONN_CONNECTED, (IBinder) service);
    }

    @Override
    public void destroy(Object service) {
        IBinder b = (IBinder) service;
        String d;
        try {
            d = b.getInterfaceDescriptor();
        } catch (Exception e) {
            return; // already gone
        }
        oneway(b, d == null ? "" : d, Codes.USER_SERVICE_TRANSACTION_DESTROY, null);
    }

    @Override
    public void kill(Object process, boolean now) {
        if (!(process instanceof Process)) return;
        Process p = (Process) process;
        Runnable k = () -> {
            try {
                if (!now && p.waitFor(KILL_GRACE_MS, TimeUnit.MILLISECONDS)) return;
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            p.destroy();
        };
        if (now) k.run();
        else async.execute(k);
    }

    @Override
    public boolean alive(Object binder) {
        return binder instanceof IBinder && ((IBinder) binder).pingBinder();
    }

    @Override
    public void watch(Object binder, Runnable onDeath) {
        try {
            ((IBinder) binder).linkToDeath(() -> async.execute(onDeath), 0);
        } catch (Exception e) {
            async.execute(onDeath); // already dead
        }
    }
}
