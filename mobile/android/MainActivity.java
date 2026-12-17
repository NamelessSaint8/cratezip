package dev.seven.prototype;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.database.Cursor;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.DocumentsContract;
import android.provider.DocumentsContract.Document;
import android.view.WindowInsets;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.io.BufferedReader;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Comparator;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.UUID;
import java.util.stream.Collectors;

public class MainActivity extends Activity {
    private static final int FILES = 1, SOURCE = 2, DESTINATION = 3;
    private static final int BROWSE = 1, EXTRACT = 2, COMPRESS = 3;
    private static final int MAX_DOCUMENTS = 4096;
    private static final long INPUT_LIMIT = 256L * 1024 * 1024;
    private static final String[] COLUMNS = {
        Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE
    };
    private final Handler ui = new Handler(Looper.getMainLooper());
    private final List<Button> actions = new ArrayList<>();
    private TextView status;
    private Button cancel;
    private int operation;
    private List<InputDocument> selection;
    private Job active;

    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        if (getActionBar() != null) getActionBar().hide();
        LinearLayout panel = new LinearLayout(this);
        panel.setOrientation(LinearLayout.VERTICAL);
        int margin = Math.round(16 * getResources().getDisplayMetrics().density);
        panel.setPadding(margin, margin, margin, margin);
        if (Build.VERSION.SDK_INT >= 35) {
            panel.setOnApplyWindowInsetsListener((view, insets) -> {
                Insets bars = insets.getInsets(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                view.setPadding(bars.left + margin, bars.top + margin,
                    bars.right + margin, bars.bottom + margin);
                return insets;
            });
        }
        setContentView(panel);
        action(panel, "Browse archive", BROWSE);
        action(panel, "Extract archive", EXTRACT);
        action(panel, "Compress files to ZIP", COMPRESS);
        cancel = new Button(this);
        cancel.setText("Cancel");
        cancel.setEnabled(false);
        cancel.setOnClickListener(v -> {
            if (active != null && active.cancel()) {
                cancel.setEnabled(false);
                status.setText("Cancelling…");
            }
        });
        panel.addView(cancel);
        Button privacy = new Button(this);
        privacy.setText("Privacy policy");
        privacy.setOnClickListener(v -> showPrivacyPolicy());
        panel.addView(privacy);
        status = new TextView(this);
        status.setAccessibilityLiveRegion(TextView.ACCESSIBILITY_LIVE_REGION_POLITE);
        ScrollView scroll = new ScrollView(this);
        scroll.addView(status);
        panel.addView(scroll);
    }

    private void showPrivacyPolicy() {
        try (BufferedReader reader = new BufferedReader(new InputStreamReader(
                getAssets().open("privacy-policy.txt"), StandardCharsets.UTF_8))) {
            new AlertDialog.Builder(this)
                .setTitle("Privacy policy")
                .setMessage(reader.lines().collect(Collectors.joining("\n")))
                .setPositiveButton(android.R.string.ok, null)
                .show();
        } catch (IOException | java.io.UncheckedIOException error) {
            status.setText("Could not open the privacy policy.");
        }
    }

    private void action(LinearLayout panel, String label, int op) {
        Button button = new Button(this);
        button.setText(label);
        button.setOnClickListener(v -> {
            operation = op;
            if (op == COMPRESS) {
                pickFiles();
            } else {
                new AlertDialog.Builder(this)
                    .setTitle("Choose archive input")
                    .setItems(new String[]{"Choose files", "Choose source folder"}, (d, index) -> {
                        if (index == 0) pickFiles();
                        else startActivityForResult(treeIntent(false), SOURCE);
                    }).show();
            }
        });
        actions.add(button);
        panel.addView(button);
    }

    private void pickFiles() {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*");
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        startActivityForResult(intent, FILES);
    }

    private Intent treeIntent(boolean output) {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        if (output) intent.addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
        return intent;
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != FILES && request != SOURCE && request != DESTINATION) return;
        if (result != RESULT_OK || data == null) {
            selection = null;
            status.setText("Cancelled.");
            return;
        }
        if (request == DESTINATION) {
            List<InputDocument> input = selection;
            selection = null;
            if (input != null && data.getData() != null) {
                int op = operation;
                start(job -> process(job, input, op, treeDocument(data.getData())));
            }
        } else if (request == SOURCE && data.getData() != null) {
            int op = operation;
            start(job -> {
                List<InputDocument> files = children(treeDocument(data.getData()), false);
                job.check();
                files.sort(Comparator.comparing(file -> file.name));
                ui.post(() -> {
                    if (!finish(job, "Choose an archive or numbered part.")) return;
                    if (files.isEmpty()) {
                        status.setText("No files in the selected folder.");
                        return;
                    }
                    String[] labels = files.stream().map(file -> file.name).toArray(String[]::new);
                    new AlertDialog.Builder(this)
                        .setTitle("Choose an archive or numbered part")
                        .setItems(labels, (d, i) -> {
                            InputDocument selected = files.get(i);
                            List<InputDocument> group = new ArrayList<>();
                            group.add(selected);
                            String stem = MobileStreams.volumeStem(selected.name);
                            if (stem != null) {
                                for (InputDocument file : files) {
                                    if (file != selected && stem.equals(MobileStreams.volumeStem(file.name))) {
                                        group.add(file);
                                    }
                                }
                            }
                            accept(op, group);
                        })
                        .setOnCancelListener(d -> status.setText("Cancelled."))
                        .show();
                });
                return "Choose an archive or numbered part.";
            });
        } else if (request == FILES) {
            List<Uri> uris = new ArrayList<>();
            if (data.getClipData() != null) {
                for (int i = 0; i < data.getClipData().getItemCount(); i++) {
                    uris.add(data.getClipData().getItemAt(i).getUri());
                }
            } else if (data.getData() != null) {
                uris.add(data.getData());
            }
            int op = operation;
            start(job -> {
                if (uris.isEmpty() || uris.size() > MAX_DOCUMENTS)
                    throw new IOException("Choose between 1 and " + MAX_DOCUMENTS + " files.");
                List<InputDocument> inputs = new ArrayList<>();
                for (Uri uri : uris) {
                    job.check();
                    inputs.add(document(uri));
                }
                ui.post(() -> {
                    if (finish(job, "Reading selected files…")) accept(op, inputs);
                });
                return "Reading selected files…";
            });
        }
    }

    private void accept(int op, List<InputDocument> inputs) {
        try {
            validateInputs(inputs, op);
            if (op == BROWSE) {
                start(job -> process(job, inputs, op, null));
            } else {
                selection = inputs;
                operation = op;
                startActivityForResult(treeIntent(true), DESTINATION);
            }
        } catch (IOException error) {
            status.setText(error.getMessage());
        }
    }

    private static void validateInputs(List<InputDocument> inputs, int op) throws IOException {
        if (inputs.isEmpty() || inputs.size() > MAX_DOCUMENTS) throw new IOException("Too many files.");
        Set<String> names = new HashSet<>();
        String stem = MobileStreams.volumeStem(inputs.get(0).name);
        for (InputDocument document : inputs) {
            String name = document.name;
            if (name == null || name.isEmpty() || name.equals(".") || name.equals("..")
                    || name.indexOf('/') >= 0 || name.indexOf('\\') >= 0 || name.indexOf(0) >= 0
                    || !names.add(name)) {
                throw new IOException("Invalid or duplicate input filename.");
            }
            if (op != COMPRESS && inputs.size() > 1
                    && (stem == null || !stem.equals(MobileStreams.volumeStem(name)))) {
                throw new IOException("Select one archive or the numbered parts of one archive.");
            }
        }
    }

    private String process(Job job, List<InputDocument> input, int op, Uri destination)
            throws Exception {
        File work = Files.createTempDirectory(getCacheDir().toPath(), "cratezip-job-").toFile();
        try {
            File source = new File(work, "input");
            Files.createDirectory(source.toPath());
            List<String> staged = new ArrayList<>();
            long remaining = INPUT_LIMIT;
            for (InputDocument document : input) {
                job.check();
                File file = new File(source, document.name);
                try (InputStream in = getContentResolver().openInputStream(document.uri);
                     OutputStream out = Files.newOutputStream(file.toPath(),
                         java.nio.file.StandardOpenOption.CREATE_NEW,
                         java.nio.file.StandardOpenOption.WRITE)) {
                    job.input = in;
                    remaining = MobileStreams.copy(in, out, remaining, () -> job.cancelled);
                } finally {
                    job.input = null;
                }
                staged.add(file.getAbsolutePath());
            }
            if (op == BROWSE) return run(job, Arrays.asList("list", staged.get(0)));
            File output = new File(work, op == COMPRESS ? "Archive.zip" : "Extracted");
            if (op == COMPRESS) {
                staged.add(0, output.getAbsolutePath());
                staged.add(0, "create");
                run(job, staged);
            } else {
                run(job, Arrays.asList("mobile-extract", staged.get(0), output.getAbsolutePath()));
            }
            return "Saved " + export(job, destination, output) + ".";
        } finally {
            remove(work);
        }
    }

    private String run(Job job, List<String> arguments) throws Exception {
        job.check();
        List<String> command = new ArrayList<>();
        command.add(getApplicationInfo().nativeLibraryDir + "/libcratezip_cli.so");
        command.addAll(arguments);
        Process worker = new ProcessBuilder(command).redirectErrorStream(true).start();
        job.process = worker;
        try {
            job.check();
            StringBuilder output = new StringBuilder();
            try (BufferedReader reader = new BufferedReader(new InputStreamReader(worker.getInputStream()))) {
                char[] buffer = new char[4096];
                for (int count; (count = reader.read(buffer)) != -1; ) {
                    if (output.length() < 128_000) output.append(buffer, 0, count);
                }
            }
            int code = worker.waitFor();
            job.check();
            if (code != 0) {
                throw new IOException(output.length() == 0 ? "Archive operation failed." : output.toString());
            }
            return output.toString();
        } finally {
            if (worker.isAlive()) {
                worker.destroyForcibly();
                worker.waitFor();
            }
            job.process = null;
        }
    }

    private String export(Job job, Uri directory, File output) throws Exception {
        job.check();
        Uri staged = createDocument(directory, output.isDirectory()
            ? Document.MIME_TYPE_DIR : "application/zip",
            "CrateZip staging " + UUID.randomUUID() + (output.isDirectory() ? "" : ".zip"));
        try {
            int flags = documentFlags(staged);
            if ((flags & Document.FLAG_SUPPORTS_RENAME) == 0 || (flags & Document.FLAG_SUPPORTS_DELETE) == 0) {
                throw new IOException("This folder provider does not support staged saves.");
            }
            copyOutput(job, output, staged);
            Set<String> names = new HashSet<>();
            for (InputDocument file : children(directory, true)) names.add(file.name);
            String label = output.getName();
            for (int index = 2; names.contains(label); index++) {
                label = output.isDirectory() ? "Extracted " + index : "Archive " + index + ".zip";
            }
            job.beginPublication();
            Uri published = DocumentsContract.renameDocument(getContentResolver(), staged, label);
            if (published == null) throw new IOException("The chosen folder could not save the result.");
            return label;
        } catch (Exception failure) {
            try {
                if (!DocumentsContract.deleteDocument(getContentResolver(), staged))
                    throw new IOException("The provider declined temporary item cleanup.");
            } catch (Exception cleanup) {
                throw new CleanupFailure(failure);
            }
            throw failure;
        }
    }

    private void copyOutput(Job job, File source, Uri target) throws IOException {
        job.check();
        if (source.isDirectory()) {
            File[] files = source.listFiles();
            if (files == null) throw new IOException("Cannot read staged output.");
            Arrays.sort(files, Comparator.comparing(File::getName));
            for (File file : files) {
                job.check();
                String name = file.getName();
                String mime = "application/octet-stream";
                int dot = name.lastIndexOf('.');
                if (dot >= 0) {
                    String known = android.webkit.MimeTypeMap.getSingleton().getMimeTypeFromExtension(
                        name.substring(dot + 1).toLowerCase(java.util.Locale.ROOT));
                    if (known != null) mime = known;
                }
                Uri child = createDocument(target, file.isDirectory() ? Document.MIME_TYPE_DIR : mime, name);
                if (!name.equals(document(child).name)) {
                    throw new IOException("The provider changed an extracted filename.");
                }
                copyOutput(job, file, child);
            }
        } else {
            try (InputStream in = Files.newInputStream(source.toPath());
                 OutputStream out = getContentResolver().openOutputStream(target, "w")) {
                MobileStreams.copy(in, out, Long.MAX_VALUE, () -> job.cancelled);
            }
        }
    }

    private Uri createDocument(Uri directory, String mime, String name) throws IOException {
        Uri document = DocumentsContract.createDocument(getContentResolver(), directory, mime, name);
        if (document == null) throw new IOException("The chosen folder cannot create " + name + ".");
        return document;
    }

    private int documentFlags(Uri uri) throws IOException {
        try (Cursor cursor = getContentResolver().query(uri, new String[]{Document.COLUMN_FLAGS}, null, null, null)) {
            if (cursor == null || !cursor.moveToFirst()) throw new IOException("Cannot inspect staged document.");
            return cursor.getInt(0);
        }
    }

    private static Uri treeDocument(Uri tree) {
        return DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree));
    }

    private List<InputDocument> children(Uri parent, boolean includeFolders) throws IOException {
        Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(parent, DocumentsContract.getDocumentId(parent));
        List<InputDocument> result = new ArrayList<>();
        try (Cursor cursor = getContentResolver().query(children, COLUMNS, null, null, null)) {
            if (cursor == null) throw new IOException("Cannot read the selected folder.");
            int count = 0;
            while (cursor.moveToNext()) {
                if (++count > MAX_DOCUMENTS) throw new IOException("The selected folder has too many entries.");
                String name = cursor.getString(1);
                if (name != null && (includeFolders || !Document.MIME_TYPE_DIR.equals(cursor.getString(2)))) {
                    Uri uri = DocumentsContract.buildDocumentUriUsingTree(parent, cursor.getString(0));
                    result.add(new InputDocument(uri, name));
                }
            }
        }
        return result;
    }

    private InputDocument document(Uri uri) throws IOException {
        try (Cursor cursor = getContentResolver().query(uri, new String[]{Document.COLUMN_DISPLAY_NAME}, null, null, null)) {
            if (cursor == null || !cursor.moveToFirst()) throw new IOException("Cannot read selected filename.");
            return new InputDocument(uri, cursor.getString(0));
        }
    }

    private void start(Work work) {
        if (active != null) return;
        Job job = new Job();
        active = job;
        for (Button action : actions) action.setEnabled(false);
        cancel.setEnabled(true);
        status.setText("Working…");
        new Thread(() -> {
            String message;
            try {
                message = work.run(job);
            } catch (Exception error) {
                message = job.cancelled && !job.publishing && !(error instanceof CleanupFailure)
                    ? "Cancelled." : error.getMessage();
            }
            String complete = message;
            ui.post(() -> finish(job, complete));
        }, "cratezip-archive").start();
    }

    private boolean finish(Job job, String message) {
        if (active != job || isFinishing() || isDestroyed()) return false;
        active = null;
        for (Button action : actions) action.setEnabled(true);
        cancel.setEnabled(false);
        status.setText(message == null ? "Archive operation failed." : message);
        return !job.cancelled;
    }

    @Override protected void onDestroy() {
        if (active != null) active.cancel();
        super.onDestroy();
    }

    private static void remove(File file) throws IOException {
        File[] children = file.listFiles();
        if (children != null) {
            for (File child : children) remove(child);
        }
        Files.deleteIfExists(file.toPath());
    }

    private static final class CleanupFailure extends IOException {
        CleanupFailure(Exception failure) {
            super(failure.getMessage() + " Remove the CrateZip staging item in the chosen folder.", failure);
        }
    }

    private interface Work { String run(Job job) throws Exception; }

    private static final class InputDocument {
        final Uri uri;
        final String name;
        InputDocument(Uri uri, String name) { this.uri = uri; this.name = name; }
    }

    private static final class Job {
        volatile boolean cancelled;
        volatile boolean publishing;
        volatile InputStream input;
        volatile Process process;

        synchronized boolean cancel() {
            if (publishing) return false;
            cancelled = true;
            Process running = process;
            if (running != null) running.destroyForcibly();
            InputStream stream = input;
            if (stream != null) {
                new Thread(() -> {
                    try { stream.close(); } catch (IOException ignored) {}
                }, "cratezip-close-input").start();
            }
            return true;
        }

        void check() throws IOException {
            if (cancelled) throw new IOException("Cancelled.");
        }

        synchronized void beginPublication() throws IOException {
            check();
            publishing = true;
        }
    }
}
