package dev.rhizome.shizukutest;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.IBinder;

import moe.shizuku.api.BinderContainer;

/** Receives the server binder like rikka.shizuku.ShizukuProvider: call("sendBinder", extras); answers
 *  call("getBinder") with the binder it holds. */
public final class BinderProvider extends ContentProvider {
    static final String EXTRA_BINDER = "moe.shizuku.privileged.api.intent.extra.BINDER";

    @Override
    public boolean onCreate() {
        return true;
    }

    @Override
    @SuppressWarnings("deprecation") // getParcelable(String): the typed overload is API 33+
    public Bundle call(String method, String arg, Bundle extras) {
        if (extras == null) return null;
        if ("getBinder".equals(method)) {
            // like ShizukuProvider.handleGetBinder: hand out the binder this process holds (used by
            // Rhizome's user service processes to report back, and by other processes of the app)
            IBinder held = Client.binder();
            if (held == null || !held.pingBinder()) return null;
            Bundle reply = new Bundle();
            reply.putParcelable(EXTRA_BINDER, new BinderContainer(held));
            return reply;
        }
        if (!"sendBinder".equals(method)) return null;
        extras.setClassLoader(BinderContainer.class.getClassLoader());
        BinderContainer c = extras.getParcelable(EXTRA_BINDER);
        IBinder b = c == null ? null : c.binder;
        // like the library: ignore a new binder while the current one is alive
        if (b != null && !Client.alive()) Client.onBinder(getContext(), b);
        return new Bundle();
    }

    @Override
    public Cursor query(Uri uri, String[] projection, String selection, String[] selectionArgs, String sortOrder) {
        return null;
    }

    @Override
    public String getType(Uri uri) {
        return null;
    }

    @Override
    public Uri insert(Uri uri, ContentValues values) {
        return null;
    }

    @Override
    public int delete(Uri uri, String selection, String[] selectionArgs) {
        return 0;
    }

    @Override
    public int update(Uri uri, ContentValues values, String selection, String[] selectionArgs) {
        return 0;
    }
}
