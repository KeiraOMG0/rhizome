package dev.rhizome.manager;

import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;

/** Storage Access Framework helpers (documents the user picked or created). */
final class Files {
    /** The document's display name, or {@code fallback}. */
    static String displayName(Context ctx, Uri uri, String fallback) {
        try (Cursor c = ctx.getContentResolver().query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst() && !c.isNull(0)) return c.getString(0);
        } catch (RuntimeException ignored) {
            // provider without the column
        }
        return fallback;
    }

    /**
     * Copies the document into the app's cache (off the main thread): an upload must announce
     * its exact size up front and some providers do not know it or report it wrongly.
     */
    static File copyToCache(Context ctx, Uri uri, String name) throws IOException {
        File dir = new File(ctx.getCacheDir(), "uploads");
        if (!dir.isDirectory() && !dir.mkdirs()) throw new IOException("cannot create " + dir);
        File f = File.createTempFile("up-", "-" + name.replaceAll("[^A-Za-z0-9._-]", "_"), dir);
        try (InputStream in = ctx.getContentResolver().openInputStream(uri); OutputStream out = new FileOutputStream(f)) {
            if (in == null) throw new IOException("cannot open the document");
            byte[] buf = new byte[256 * 1024];
            int n;
            while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
        } catch (IOException | RuntimeException e) {
            if (!f.delete()) f.deleteOnExit();
            throw e;
        }
        return f;
    }

    /** Removes a document we created whose content is incomplete (failed or cancelled download). */
    static void deleteQuietly(Context ctx, Uri uri) {
        try {
            DocumentsContract.deleteDocument(ctx.getContentResolver(), uri);
        } catch (Exception ignored) {
            // the provider may not support deletion; the user can remove it
        }
    }

    private Files() {}
}
