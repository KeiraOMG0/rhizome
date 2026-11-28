package dev.adbultimate.helper;

import android.content.Context;
import android.content.Intent;
import android.content.IntentSender;
import android.os.Binder;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;

import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.function.Consumer;

/**
 * Framework plumbing for a process started with app_process (not an app): a system Context,
 * so the public PackageManager / PackageInstaller APIs can be used, and an IntentSender that
 * delivers PackageInstaller results to a callback. Hidden-API access is allowed here because
 * app_process processes run without an app's hidden-API policy (same approach as scrcpy).
 */
final class Env {
    private Env() {}

    static Context systemContext() throws Exception {
        if (Looper.getMainLooper() == null) Looper.prepareMainLooper();
        Class<?> at = Class.forName("android.app.ActivityThread");
        Constructor<?> ctor = at.getDeclaredConstructor();
        ctor.setAccessible(true);
        Object thread = ctor.newInstance();
        Field current = at.getDeclaredField("sCurrentActivityThread");
        current.setAccessible(true);
        current.set(null, thread);
        Method getSystemContext = at.getDeclaredMethod("getSystemContext");
        getSystemContext.setAccessible(true);
        return (Context) getSystemContext.invoke(thread);
    }

    /**
     * An IntentSender whose send() calls {@code onResult} with the result Intent.
     *
     * IIntentSender is a one-method oneway AIDL interface:
     * {@code send(int code, in Intent intent, String resolvedType, ...)}; we read only the
     * leading code and Intent, whose parcel layout is stable. The binder call arrives on one of
     * app_process's binder threads.
     */
    static IntentSender intentSender(Consumer<Intent> onResult) throws Exception {
        final String descriptor = "android.content.IIntentSender";
        Binder binder = new Binder() {
            @Override
            protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) {
                if (code == IBinder.FIRST_CALL_TRANSACTION) {
                    data.enforceInterface(descriptor);
                    data.readInt(); // result code
                    Intent intent = data.readInt() != 0 ? Intent.CREATOR.createFromParcel(data) : null;
                    onResult.accept(intent);
                    return true;
                }
                try {
                    return super.onTransact(code, data, reply, flags);
                } catch (android.os.RemoteException e) {
                    return false;
                }
            }
        };
        Class<?> iface = Class.forName(descriptor);
        Object proxy = Class.forName(descriptor + "$Stub").getMethod("asInterface", IBinder.class).invoke(null, binder);
        Constructor<IntentSender> ctor = IntentSender.class.getDeclaredConstructor(iface);
        ctor.setAccessible(true);
        return ctor.newInstance(proxy);
    }
}
