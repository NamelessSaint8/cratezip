package dev.seven.prototype;

import android.database.Cursor;
import android.database.MatrixCursor;
import android.os.ParcelFileDescriptor;
import android.net.Uri;
import android.provider.DocumentsContract;
import android.provider.DocumentsContract.Document;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.nio.file.Files;

/** Real files behind the test DocumentsProvider; IDs remain relative to the fixture directory. */
final class FixtureDocuments {
    private final File root;
    private final String authority;
    private volatile ParcelFileDescriptor blockedWriter;
    volatile boolean rewriteFileNames;

    FixtureDocuments(File root, String authority) throws IOException {
        this.root = root.getCanonicalFile();
        this.authority = authority;
    }

    File file(String id) throws FileNotFoundException {
        try {
            File file = new File(root, id).getCanonicalFile();
            if (!file.toPath().startsWith(root.toPath())) throw new FileNotFoundException(id);
            return file;
        } catch (IOException error) { throw new FileNotFoundException(error.toString()); }
    }

    private String id(File file) { return root.toPath().relativize(file.toPath()).toString(); }

    Uri documentUri(File file) { return DocumentsContract.buildDocumentUri(authority, id(file)); }
    Uri treeUri(File file) { return DocumentsContract.buildTreeDocumentUri(authority, id(file)); }
    File child(File parent, String name) throws FileNotFoundException { return file(id(parent) + "/" + name); }

    Cursor document(File file, String[] columns) throws FileNotFoundException {
        MatrixCursor cursor = new MatrixCursor(columns);
        addRow(cursor, file);
        return cursor;
    }

    Cursor children(File parent, String[] columns) throws FileNotFoundException {
        MatrixCursor cursor = new MatrixCursor(columns);
        try {
            File[] files = parent.listFiles();
            if (files != null) for (File child : files) addRow(cursor, child);
            return cursor;
        } catch (FileNotFoundException error) {
            cursor.close();
            throw error;
        }
    }

    private void addRow(MatrixCursor cursor, File file) throws FileNotFoundException {
        if (!file.exists()) throw new FileNotFoundException(file.toString());
        cursor.newRow()
            .add(Document.COLUMN_DOCUMENT_ID, id(file))
            .add(Document.COLUMN_DISPLAY_NAME, file.getName())
            .add(Document.COLUMN_MIME_TYPE, file.isDirectory() ? Document.MIME_TYPE_DIR : "application/octet-stream")
            .add(Document.COLUMN_FLAGS, Document.FLAG_SUPPORTS_RENAME | Document.FLAG_SUPPORTS_DELETE | Document.FLAG_SUPPORTS_WRITE)
            .add(Document.COLUMN_SIZE, file.length());
    }

    String create(File target, boolean directory) throws FileNotFoundException {
        if (rewriteFileNames && !directory) target = new File(target.getParentFile(), "provider-" + target.getName());
        try {
            if (directory) Files.createDirectory(target.toPath());
            else Files.createFile(target.toPath());
            return id(target);
        } catch (IOException error) { throw new FileNotFoundException(error.toString()); }
    }

    String rename(File source, File target) throws FileNotFoundException {
        try {
            Files.move(source.toPath(), target.toPath());
            return id(target);
        } catch (IOException error) { throw new FileNotFoundException(error.toString()); }
    }

    void delete(File file) throws FileNotFoundException {
        try { remove(file); }
        catch (IOException error) { throw new FileNotFoundException(error.toString()); }
    }

    private static void remove(File file) throws IOException {
        File[] children = file.listFiles();
        if (children != null) for (File child : children) remove(child);
        Files.delete(file.toPath());
    }

    ParcelFileDescriptor open(File file, int mode) throws FileNotFoundException {
        if (!"input/hold.bin".equals(id(file))) return ParcelFileDescriptor.open(file, mode);
        try {
            ParcelFileDescriptor[] pipe = ParcelFileDescriptor.createPipe();
            blockedWriter = pipe[1];
            return pipe[0];
        } catch (IOException error) { throw new FileNotFoundException(error.toString()); }
    }

    boolean blocked() {
        ParcelFileDescriptor writer = blockedWriter;
        return writer != null && writer.getFileDescriptor().valid();
    }
    void release() throws IOException {
        ParcelFileDescriptor writer = blockedWriter;
        blockedWriter = null;
        if (writer != null) writer.close();
    }
}
