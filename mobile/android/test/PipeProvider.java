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
    static Uri URI;
    static Uri ROOT;
    static volatile FixtureDocuments fixtures;
    static final byte[] PAYLOAD = {1, 2, 3, 4, 5, 6, 7};
    enum Scenario { UNSUPPORTED_SAVE, EMPTY_METADATA, REJECT_CLEANUP }
    static Scenario scenario = Scenario.UNSUPPORTED_SAVE;
    static boolean staged;

    @Override public boolean onCreate() {
        String authority = getContext().getPackageName();
        URI = DocumentsContract.buildDocumentUri(authority, "fixture");
        ROOT = DocumentsContract.buildDocumentUri(authority, "root");
        return true;
    }
    @Override public Cursor queryRoots(String[] projection) { return new MatrixCursor(projection); }
    @Override public Cursor queryChildDocuments(String parent, String[] projection, String order) throws FileNotFoundException {
        if (fixtures != null) return fixtures.children(fixtures.file(parent), projection);
        return new MatrixCursor(projection);
    }
    @Override public Cursor queryDocument(String id, String[] projection) throws FileNotFoundException {
        if (fixtures != null) return fixtures.document(fixtures.file(id), projection);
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
    @Override public String createDocument(String parent, String mime, String name) throws FileNotFoundException {
        if (fixtures != null) return fixtures.create(fixtures.child(fixtures.file(parent), name), Document.MIME_TYPE_DIR.equals(mime));
        staged = true;
        return "staged";
    }
    @Override public void deleteDocument(String id) throws FileNotFoundException {
        if (fixtures != null) { fixtures.delete(fixtures.file(id)); return; }
        if (scenario == Scenario.REJECT_CLEANUP) throw new FileNotFoundException("Fixture declined cleanup");
        staged = false;
    }

    @Override public String renameDocument(String id, String name) throws FileNotFoundException {
        if (fixtures == null) throw new FileNotFoundException(id);
        java.io.File source = fixtures.file(id);
        return fixtures.rename(source, fixtures.child(source.getParentFile(), name));
    }

    @Override public boolean isChildDocument(String parent, String child) {
        return fixtures != null && child.startsWith(parent + "/");
    }

    @Override public ParcelFileDescriptor openDocument(String id, String mode, CancellationSignal signal)
            throws FileNotFoundException {
        if (fixtures != null) return fixtures.open(fixtures.file(id), ParcelFileDescriptor.parseMode(mode));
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
