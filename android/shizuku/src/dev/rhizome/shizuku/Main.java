package dev.rhizome.shizuku;

import android.content.Context;
import android.os.Looper;
import android.os.Process;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.FileDescriptor;
import java.io.FileInputStream;
import java.io.FileOutputStream;

import dev.rhizome.shizuku.core.Channel;

/**
 * Rhizome's Shizuku-compatible server (docs/SHIZUKU.md). Started by the daemon, one process per
 * level:
 * <pre>
 * root:  CLASSPATH=bin/shizuku-server.jar app_process /system/bin dev.rhizome.shizuku.Main root
 * shell: rhizome-daemon --exec-as-shell -- app_process /system/bin dev.rhizome.shizuku.Main shell
 * (handover: the same with "handover &lt;pkg&gt;:&lt;uid&gt; …", see Handover)
 * </pre>
 * stdin/stdout carry the daemon channel (frames only); logs go to stderr, which the daemon
 * writes to logs/shizuku-&lt;level&gt;.log. Exits 3 when this level cannot work here (the daemon
 * then marks the level unavailable), 0 when the daemon closes the channel.
 */
public final class Main {
    private static final int EXIT_UNAVAILABLE = 3;

    public static void main(String[] args) {
        FileOutputStream rawOut = new FileOutputStream(FileDescriptor.out);
        System.setOut(System.err); // keep stray prints out of the frame stream
        if (args.length > 0 && "handover".equals(args[0])) {
            int code;
            try {
                code = Handover.run(java.util.Arrays.copyOfRange(args, 1, args.length));
            } catch (Throwable t) {
                System.err.println("handover failed: " + t);
                code = 1;
            }
            System.exit(code);
        }
        String level = args.length > 0 ? args[0] : "";
        int expected = "root".equals(level) ? 0 : "shell".equals(level) ? 2000 : -1;
        if (expected < 0) {
            System.err.println("usage: dev.rhizome.shizuku.Main root|shell");
            System.exit(2);
        }
        if (Process.myUid() != expected) {
            System.err.println("rhizome shell level unavailable: the " + level + " server runs as uid " + Process.myUid() + ", not " + expected);
            System.exit(EXIT_UNAVAILABLE);
        }
        Context ctx;
        try {
            ctx = Hidden.systemContext();
        } catch (Throwable t) {
            System.err.println("rhizome " + level + " level unavailable: cannot get a system context: " + t);
            System.exit(EXIT_UNAVAILABLE);
            return;
        }
        Channel channel = new Channel(new BufferedInputStream(new FileInputStream(FileDescriptor.in)), new BufferedOutputStream(rawOut), level.substring(0, 1));
        Server server = new Server(level, ctx, channel);
        Thread reader = new Thread(() -> {
            channel.run(server::onDaemon);
            server.shutdown();
            System.err.println("shizuku " + level + ": daemon closed the channel; exiting");
            System.exit(0);
        }, "rhizome-channel");
        reader.start();
        try {
            server.hello();
        } catch (Channel.ChannelException e) {
            System.err.println("shizuku " + level + ": hello failed: " + e.getMessage());
            System.exit(4);
        }
        server.startDelivery();
        System.err.println("shizuku " + level + ": ready (uid " + Process.myUid() + ", " + Hidden.seLinuxContext() + ")");
        Looper.loop(); // binder calls arrive on app_process's binder thread pool
    }
}
