package dev.rhizome.manager;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;

import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.util.List;

/**
 * Read-only access to files the manager hands to other apps: bug reports (Share bug report)
 * and the bundled module zip (Install with KernelSU / APatch). A minimal stand-in for
 * AndroidX's FileProvider (this build has no support library).
 *
 * Not exported: another app can open a file only through a {@code content://} Uri the manager
 * granted it with {@code FLAG_GRANT_READ_URI_PERMISSION} in an explicit share or view intent.
 * It serves only plain files directly inside {@code cache/share/} (no sub-paths, no dot
 * files), read-only; it cannot insert, change or delete anything.
 */
public final class ShareProvider extends ContentProvider {
    static final String AUTHORITY = "dev.rhizome.manager.share";

    /** The directory whose files can be shared (created on demand). */
    static File dir(Context ctx) {
        File d = new File(ctx.getCacheDir(), "share");
        if (!d.isDirectory()) d.mkdirs(); // if this fails, the caller's write fails with a clear error
        return d;
    }

    static Uri uri(File f) {
        return new Uri.Builder().scheme("content").authority(AUTHORITY).appendPath(f.getName()).build();
    }

    static String mime(String name) {
        if (name.endsWith(".txt")) return "text/plain";
        if (name.endsWith(".zip")) return "application/zip";
        return "application/octet-stream";
    }

    @Override
    public boolean onCreate() {
        return true;
    }

    /** The file named by {@code uri}, only if it is a regular file directly in {@link #dir}. */
    private File file(Uri uri) throws FileNotFoundException {
        List<String> seg = uri.getPathSegments();
        if (!AUTHORITY.equals(uri.getAuthority()) || seg.size() != 1) throw new FileNotFoundException("no such file");
        String name = seg.get(0);
        if (name.isEmpty() || name.startsWith(".") || name.contains("/") || name.contains("\\")) {
            throw new FileNotFoundException("no such file");
        }
        File d = dir(getContext());
        File f = new File(d, name);
        try {
            if (!f.getCanonicalFile().getParentFile().equals(d.getCanonicalFile()) || !f.isFile()) {
                throw new FileNotFoundException("no such file");
            }
        } catch (IOException e) {
            throw new FileNotFoundException("no such file");
        }
        return f;
    }

    @Override
    public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (!"r".equals(mode)) throw new SecurityException("read-only");
        return ParcelFileDescriptor.open(file(uri), ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override
    public Cursor query(Uri uri, String[] projection, String selection, String[] selectionArgs, String sortOrder) {
        File f;
        try {
            f = file(uri);
        } catch (FileNotFoundException e) {
            return null;
        }
        String[] cols = projection != null ? projection : new String[]{OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
        String[] keep = java.util.Arrays.stream(cols)
                .filter(c -> OpenableColumns.DISPLAY_NAME.equals(c) || OpenableColumns.SIZE.equals(c))
                .toArray(String[]::new);
        MatrixCursor c = new MatrixCursor(keep, 1);
        Object[] row = new Object[keep.length];
        for (int i = 0; i < keep.length; i++) row[i] = OpenableColumns.DISPLAY_NAME.equals(keep[i]) ? f.getName() : (Object) f.length();
        c.addRow(row);
        return c;
    }

    @Override
    public String getType(Uri uri) {
        List<String> seg = uri.getPathSegments();
        return seg.size() == 1 ? mime(seg.get(0)) : null;
    }

    @Override
    public Uri insert(Uri uri, ContentValues values) {
        throw new UnsupportedOperationException("read-only");
    }

    @Override
    public int delete(Uri uri, String selection, String[] selectionArgs) {
        throw new UnsupportedOperationException("read-only");
    }

    @Override
    public int update(Uri uri, ContentValues values, String selection, String[] selectionArgs) {
        throw new UnsupportedOperationException("read-only");
    }
}
