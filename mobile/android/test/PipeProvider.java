package dev.seven.prototype;

import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.os.CancellationSignal;
import android.provider.DocumentsProvider;
import android.provider.DocumentsContract;
import android.provider.DocumentsContract.Document;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.OutputStream;

public final class PipeProvider extends DocumentsProvider {
    private static final String AUTHORITY = "dev.seven.streamprobe";
    static final Uri URI = DocumentsContract.buildDocumentUri(AUTHORITY, "fixture");
    static final Uri ROOT = DocumentsContract.buildDocumentUri(AUTHORITY, "root");
    static final byte[] PAYLOAD = {1, 2, 3, 4, 5, 6, 7};
    enum Scenario { UNSUPPORTED_SAVE, EMPTY_METADATA, REJECT_CLEANUP }
    static Scenario scenario = Scenario.UNSUPPORTED_SAVE;
    static boolean staged;

    @Override public boolean onCreate() { return true; }
    @Override public Cursor queryRoots(String[] projection) { return new MatrixCursor(projection); }
    @Override public Cursor queryChildDocuments(String parent, String[] projection, String order) {
        return new MatrixCursor(projection);
    }
    @Override public Cursor queryDocument(String id, String[] projection) {
        String[] columns = projection == null ? new String[]{Document.COLUMN_DOCUMENT_ID} : projection;
        MatrixCursor cursor = new MatrixCursor(columns);
        if (scenario != Scenario.EMPTY_METADATA) {
            MatrixCursor.RowBuilder row = cursor.newRow();
            for (String column : columns) {
                if (Document.COLUMN_FLAGS.equals(column)) row.add(0);
                else row.add(id);
            }
        }
        return cursor;
    }
    @Override public String createDocument(String parent, String mime, String name) {
        staged = true;
        return "staged";
    }
    @Override public void deleteDocument(String id) throws FileNotFoundException {
        if (scenario == Scenario.REJECT_CLEANUP) throw new FileNotFoundException("Fixture declined cleanup");
        staged = false;
    }

    @Override public ParcelFileDescriptor openDocument(String id, String mode, CancellationSignal signal)
            throws FileNotFoundException {
        if (!"fixture".equals(id) || !"r".equals(mode)) throw new FileNotFoundException(id);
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
