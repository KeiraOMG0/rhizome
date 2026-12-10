package dev.rhizome.shizukutest;

import android.content.Context;
import android.os.Binder;
import android.os.Parcel;
import android.os.Process;

import java.io.FileInputStream;
import java.nio.charset.StandardCharsets;

/**
 * A Shizuku user service (Shizuku.bindUserService): the server runs it in its own process, at
 * the server's identity, loading this class from the app's APK. Hand-written like an AIDL stub
 * (descriptor below):
 * - code 1 "whoami": the identity it runs with (uid, pid, SELinux context, whether it got a Context);
 * - code 16777115: destroy (ShizukuApiConstants.USER_SERVICE_TRANSACTION_destroy): exit.
 */
public final class TestUserService extends Binder {
    static final String DESCRIPTOR = "dev.rhizome.shizukutest.ITestUserService";
    static final int WHOAMI = 1;
    static final int DESTROY = 16777115;

    private final boolean hasContext;

    public TestUserService(Context context) {
        hasContext = context != null;
        attachInterface(null, DESCRIPTOR);
    }

    public TestUserService() {
        hasContext = false;
        attachInterface(null, DESCRIPTOR);
    }

    private static String context() {
        try (FileInputStream in = new FileInputStream("/proc/self/attr/current")) {
            byte[] b = new byte[256];
            int n = in.read(b);
            return n > 0 ? new String(b, 0, n, StandardCharsets.UTF_8).replace("\0", "").trim() : "";
        } catch (Exception e) {
            return "?";
        }
    }

    @Override
    protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws android.os.RemoteException {
        if (code == DESTROY) {
            System.exit(0);
            return true;
        }
        if (code == WHOAMI) {
            data.enforceInterface(DESCRIPTOR);
            reply.writeNoException();
            reply.writeString("uid=" + Process.myUid() + " pid=" + Process.myPid() + " context=" + context() + " hasContext=" + hasContext);
            return true;
        }
        return super.onTransact(code, data, reply, flags);
    }
}
