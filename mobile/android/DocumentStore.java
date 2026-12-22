package dev.seven.prototype;

import android.content.ContentResolver;
import android.database.Cursor;
import android.net.Uri;
import android.provider.DocumentsContract;
import android.provider.DocumentsContract.Document;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Comparator;
import java.util.HashSet;
import java.util.List;
import java.util.Objects;
import java.util.Set;
import java.util.UUID;
import java.util.function.Consumer;
import java.util.function.Function;
import java.util.regex.Pattern;
import dev.seven.prototype.ArchiveJob.OutputKind;

final class DocumentStore {
    static final int MAX_DOCUMENTS = 4096;
    private static final String[] COLUMNS = {
        Document.COLUMN_DISPLAY_NAME, Document.COLUMN_DOCUMENT_ID, Document.COLUMN_MIME_TYPE
    };
    private static final List<String> RESERVED_NAMES = Arrays.asList(null, "", ".", "..");
    private static final Pattern UNSAFE_NAME_CHARACTER = Pattern.compile("[/\\\\\\x00]");
    private final ContentResolver resolver;

    DocumentStore(ContentResolver resolver) { this.resolver = resolver; }

    InputStream open(Uri uri) throws IOException {
        return requireResult(resolver.openInputStream(uri), "Cannot open document.");
    }

    private static <T> T requireResult(T result, String message) throws IOException {
        if (result == null) throw new IOException(message);
        return result;
    }

    static void validateInputs(List<InputDocument> inputs, ArchiveJob.Operation op) throws IOException {
        requireInputCount(inputs.size(), "Too many files.");
        validateFilenames(inputs);
        if (op != ArchiveJob.Operation.COMPRESS && inputs.size() > 1) validateVolumeGroup(inputs);
    }

    static void requireInputCount(int count, String message) throws IOException {
        if (count < 1 || count > MAX_DOCUMENTS) throw new IOException(message);
    }

    private static void validateFilenames(List<InputDocument> inputs) throws IOException {
        Set<String> names = new HashSet<>();
        for (InputDocument document : inputs) {
            String name = document.name;
            if (!validName(name) || !names.add(name)) {
                throw new IOException("Invalid or duplicate input filename.");
            }
        }
    }

    private static void validateVolumeGroup(List<InputDocument> inputs) throws IOException {
        String stem = MobileStreams.volumeStem(inputs.get(0).name);
        if (inputs.stream().anyMatch(file -> !MobileStreams.volumeMember(stem, file.name))) {
            throw new IOException("Select one archive or the numbered parts of one archive.");
        }
    }

    private static boolean validName(String name) {
        return !RESERVED_NAMES.contains(name) && !UNSAFE_NAME_CHARACTER.matcher(name).find();
    }

    String export(ArchiveJob job, Uri directory, File output) throws Exception {
        job.check();
        String stagingName = "CrateZip staging " + UUID.randomUUID();
        OutputKind kind = output.isDirectory() ? OutputKind.FOLDER : OutputKind.ZIP;
        Uri staged = createDocument(directory, kind.mime, stagingName + kind.extension);
        try {
            requireStagedSave(staged);
            copyOutput(job, output, staged, new MobileStreams(() -> job.cancelled));
            String label = availableName(directory, output.getName(), kind);
            job.beginPublication();
            requireResult(DocumentsContract.renameDocument(resolver, staged, label),
                "The chosen folder could not save the result.");
            return label;
        } catch (Exception failure) {
            removeStaged(staged, failure);
            throw failure;
        }
    }

    private void removeStaged(Uri staged, Exception failure) throws CleanupFailure {
        try {
            if (!DocumentsContract.deleteDocument(resolver, staged))
                throw new IOException("The provider declined temporary item cleanup.");
        } catch (Exception cleanup) {
            failure.addSuppressed(cleanup);
            throw new CleanupFailure(failure);
        }
    }

    private void requireStagedSave(Uri staged) throws IOException {
        int required = Document.FLAG_SUPPORTS_RENAME | Document.FLAG_SUPPORTS_DELETE;
        int flags = queryValue(staged, Document.COLUMN_FLAGS, "Cannot inspect staged document.", cursor -> cursor.getInt(0));
        if ((flags & required) != required)
            throw new IOException("This folder provider does not support staged saves.");
    }

    private String availableName(Uri directory, String label, OutputKind kind) throws IOException {
        Set<String> names = new HashSet<>();
        readChildren(directory, new String[]{Document.COLUMN_DISPLAY_NAME}, cursor -> names.add(cursor.getString(0)));
        for (int index = 2; names.contains(label); index++) {
            label = kind.basename + " " + index + kind.extension;
        }
        return label;
    }

    private void copyOutput(ArchiveJob job, File source, Uri target, MobileStreams streams) throws IOException {
        job.check();
        if (!source.isDirectory()) {
            try (InputStream in = Files.newInputStream(source.toPath());
                 OutputStream out = requireResult(resolver.openOutputStream(target, "w"), "Cannot open document.")) {
                streams.copy(in, out, Long.MAX_VALUE);
            }
            return;
        }
        File[] files = source.listFiles();
        if (files == null) throw new IOException("Cannot read staged output.");
        Arrays.sort(files, Comparator.comparing(File::getName));
        for (File file : files) {
            job.check();
            String name = file.getName();
            Uri child = createDocument(target, mimeType(file), name);
            if (!name.equals(displayName(child))) {
                throw new IOException("The provider changed an extracted filename.");
            }
            copyOutput(job, file, child, streams);
        }
    }

    private static String mimeType(File file) {
        if (file.isDirectory()) return Document.MIME_TYPE_DIR;
        String name = file.getName();
        int dot = name.lastIndexOf('.');
        String known = dot >= 0 ? android.webkit.MimeTypeMap.getSingleton().getMimeTypeFromExtension(
            name.substring(dot + 1).toLowerCase(java.util.Locale.ROOT)) : null;
        return Objects.toString(known, "application/octet-stream");
    }

    private Uri createDocument(Uri directory, String mime, String name) throws IOException {
        return requireResult(DocumentsContract.createDocument(resolver, directory, mime, name),
            "The chosen folder cannot create " + name + ".");
    }

    private <T> T queryValue(Uri uri, String column, String error, Function<Cursor, T> read) throws IOException {
        try (Cursor cursor = requireResult(resolver.query(uri, new String[]{column}, null, null, null), error)) {
            if (!cursor.moveToFirst()) throw new IOException(error);
            return read.apply(cursor);
        }
    }

    static Uri treeDocument(Uri tree) {
        return DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree));
    }

    List<InputDocument> children(Uri parent) throws IOException {
        List<InputDocument> result = new ArrayList<>();
        readChildren(parent, COLUMNS, cursor -> {
            if (!Document.MIME_TYPE_DIR.equals(cursor.getString(2))) {
                Uri uri = DocumentsContract.buildDocumentUriUsingTree(parent, cursor.getString(1));
                result.add(new InputDocument(uri, cursor.getString(0)));
            }
        });
        return result;
    }

    private void readChildren(Uri parent, String[] columns, Consumer<Cursor> visit) throws IOException {
        Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(parent, DocumentsContract.getDocumentId(parent));
        try (Cursor cursor = requireResult(resolver.query(children, columns, null, null, null),
                "Cannot read the selected folder.")) {
            int count = 0;
            while (cursor.moveToNext()) {
                if (++count > MAX_DOCUMENTS) throw new IOException("The selected folder has too many entries.");
                if (!cursor.isNull(0)) visit.accept(cursor);
            }
        }
    }

    private String displayName(Uri uri) throws IOException {
        return queryValue(uri, Document.COLUMN_DISPLAY_NAME, "Cannot read selected filename.", cursor -> cursor.getString(0));
    }

    InputDocument document(Uri uri) throws IOException { return new InputDocument(uri, displayName(uri)); }

    static final class CleanupFailure extends IOException {
        CleanupFailure(Exception failure) {
            super(failure.getMessage() + " Remove the CrateZip staging item in the chosen folder.", failure);
        }
    }

    static final class InputDocument {
        final Uri uri;
        final String name;
        InputDocument(Uri uri, String name) { this.uri = uri; this.name = name; }
    }

}
