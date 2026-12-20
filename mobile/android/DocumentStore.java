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
import java.util.function.Function;
import java.util.regex.Pattern;
import java.util.stream.Collectors;
import dev.seven.prototype.ArchiveJob.OutputKind;

final class DocumentStore {
    static final int MAX_DOCUMENTS = 4096;
    private static final String[] COLUMNS = {
        Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE
    };
    private static final List<String> RESERVED_NAMES = Arrays.asList("", ".", "..");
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
        return name != null && !RESERVED_NAMES.contains(name) && !UNSAFE_NAME_CHARACTER.matcher(name).find();
    }

    String export(ArchiveJob job, Uri directory, File output) throws Exception {
        job.check();
        String stagingName = "CrateZip staging " + UUID.randomUUID();
        OutputKind kind = output.isDirectory() ? OutputKind.FOLDER : OutputKind.ZIP;
        Uri staged = createDocument(directory, kind.mime, stagingName + kind.extension);
        try {
            requireStagedSave(staged);
            copyOutput(job, output, staged);
            String label = availableName(directory, output, kind);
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
        if ((documentFlags(staged) & required) != required)
            throw new IOException("This folder provider does not support staged saves.");
    }

    private String availableName(Uri directory, File output, OutputKind kind) throws IOException {
        Set<String> names = children(directory, true).stream().map(file -> file.name).collect(Collectors.toSet());
        String label = output.getName();
        for (int index = 2; names.contains(label); index++) {
            label = kind.basename + " " + index + kind.extension;
        }
        return label;
    }

    private void copyOutput(ArchiveJob job, File source, Uri target) throws IOException {
        job.check();
        if (!source.isDirectory()) {
            try (InputStream in = Files.newInputStream(source.toPath());
                 OutputStream out = requireResult(resolver.openOutputStream(target, "w"), "Cannot open document.")) {
                MobileStreams.copy(in, out, Long.MAX_VALUE, () -> job.cancelled);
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
            if (!name.equals(document(child).name)) {
                throw new IOException("The provider changed an extracted filename.");
            }
            copyOutput(job, file, child);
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

    private int documentFlags(Uri uri) throws IOException {
        return queryValue(uri, Document.COLUMN_FLAGS, "Cannot inspect staged document.", cursor -> cursor.getInt(0));
    }

    static Uri treeDocument(Uri tree) {
        return DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree));
    }

    List<InputDocument> children(Uri parent, boolean includeFolders) throws IOException {
        Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(parent, DocumentsContract.getDocumentId(parent));
        List<InputDocument> result = new ArrayList<>();
        try (Cursor cursor = requireResult(resolver.query(children, COLUMNS, null, null, null),
                "Cannot read the selected folder.")) {
            int count = 0;
            while (cursor.moveToNext()) {
                if (++count > MAX_DOCUMENTS) throw new IOException("The selected folder has too many entries.");
                InputDocument child = childDocument(parent, cursor, includeFolders);
                if (child != null) result.add(child);
            }
        }
        return result;
    }

    private static InputDocument childDocument(Uri parent, Cursor cursor, boolean includeFolders) {
        String name = cursor.getString(1);
        if (name == null) return null;
        if (!includeFolders && Document.MIME_TYPE_DIR.equals(cursor.getString(2))) return null;
        Uri uri = DocumentsContract.buildDocumentUriUsingTree(parent, cursor.getString(0));
        return new InputDocument(uri, name);
    }

    InputDocument document(Uri uri) throws IOException {
        return new InputDocument(uri, queryValue(uri, Document.COLUMN_DISPLAY_NAME, "Cannot read selected filename.", cursor -> cursor.getString(0)));
    }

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
