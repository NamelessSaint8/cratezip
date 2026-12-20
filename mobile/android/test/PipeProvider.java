package dev.seven.prototype;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.OutputStream;

public final class PipeProvider extends ContentProvider {
    static final Uri URI = Uri.parse("content://dev.seven.streamprobe/fixture");
    static final byte[] PAYLOAD = {1, 2, 3, 4, 5, 6, 7};
    @Override public boolean onCreate() { return true; }
    @Override public String getType(Uri uri) { return "application/octet-stream"; }
    @Override public Cursor query(Uri uri, String[] fields, String filter, String[] args, String sorting) { return null; }
    @Override public Uri insert(Uri uri, ContentValues values) { throw new UnsupportedOperationException(); }
    @Override public int delete(Uri uri, String filter, String[] args) { throw new UnsupportedOperationException(); }
    @Override public int update(Uri uri, ContentValues values, String filter, String[] args) { throw new UnsupportedOperationException(); }

    @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (!URI.equals(uri) || !"r".equals(mode)) throw new FileNotFoundException(uri.toString());
        try {
            ParcelFileDescriptor[] pipe = ParcelFileDescriptor.createPipe();
            new Thread(() -> {
                try (OutputStream out = new ParcelFileDescriptor.AutoCloseOutputStream(pipe[1])) {
                    out.write(PAYLOAD);
                } catch (IOException closedByReader) {
                    // The instrumented client can close the read end at any time.
                }
            }, "cratezip-fixture-pipe").start();
            return pipe[0];
        } catch (IOException failure) {
            throw new FileNotFoundException(failure.toString());
        }
    }
}
