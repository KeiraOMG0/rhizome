package dev.rhizome.manager;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;

import moe.shizuku.api.BinderContainer;

/**
 * Receives the Shizuku server's binder, like rikka.shizuku.ShizukuProvider: the server calls
 * {@code call("sendBinder")} on {@code <package>.shizuku} with the binder in a BinderContainer.
 * The provider is guarded by INTERACT_ACROSS_USERS_FULL (held by shell, not by apps).
 */
public final class NoRootProvider extends ContentProvider {
    @Override
    public boolean onCreate() {
        return true;
    }

    @Override
    @SuppressWarnings("deprecation") // getParcelable(String): the typed overload is API 33+
    public Bundle call(String method, String arg, Bundle extras) {
        if (!"sendBinder".equals(method) || extras == null) return null;
        extras.setClassLoader(BinderContainer.class.getClassLoader());
        BinderContainer c = extras.getParcelable(NoRootShizuku.EXTRA_BINDER);
        if (c != null && c.binder != null) NoRootShizuku.onBinder(getContext(), c.binder);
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
