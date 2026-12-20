package dev.seven.prototype;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.Intent;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.SparseArray;
import android.view.WindowInsets;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.List;
import java.util.Objects;
import java.util.function.Consumer;
import java.util.stream.Collectors;
import dev.seven.prototype.ArchiveJob.Operation;
import dev.seven.prototype.DocumentStore.InputDocument;
import dev.seven.prototype.DocumentStore.CleanupFailure;

public class MainActivity extends Activity {
    private static final int FILES = 1, SOURCE = 2, DESTINATION = 3;
    private DocumentStore documents;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private final List<Button> actions = new ArrayList<>();
    private final SparseArray<Consumer<Intent>> pickerResults = new SparseArray<>();
    private TextView status;
    private Button cancel;
    private Operation operation;
    private List<InputDocument> selection;
    private ArchiveJob active;

    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        documents = new DocumentStore(getContentResolver());
        pickerResults.put(DESTINATION, selected -> acceptDestination(selected.getData()));
        pickerResults.put(SOURCE, selected -> readSourceFolder(selected.getData()));
        pickerResults.put(FILES, this::readSelectedFiles);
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
        action(panel, "Browse archive", Operation.BROWSE);
        action(panel, "Extract archive", Operation.EXTRACT);
        action(panel, "Compress files to ZIP", Operation.COMPRESS);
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

    private void action(LinearLayout panel, String label, Operation op) {
        Button button = new Button(this);
        button.setText(label);
        button.setOnClickListener(v -> {
            operation = op;
            if (op == Operation.COMPRESS) {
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
        int flags = Intent.FLAG_GRANT_READ_URI_PERMISSION | (output ? Intent.FLAG_GRANT_WRITE_URI_PERMISSION : 0);
        return new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).addFlags(flags);
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        Consumer<Intent> handler = pickerResults.get(request);
        if (handler == null) return;
        if (result != RESULT_OK || data == null) {
            selection = null;
            status.setText("Cancelled.");
            return;
        }
        handler.accept(data);
    }

    private void acceptDestination(Uri destination) {
        List<InputDocument> input = selection;
        selection = null;
        if (input != null && destination != null) {
            Operation op = operation;
            start(job -> job.process(input, op, DocumentStore.treeDocument(destination)), status::setText);
        }
    }

    private void readSourceFolder(Uri folder) {
        if (folder == null) return;
        Operation op = operation;
        start(job -> {
            List<InputDocument> files = documents.children(DocumentStore.treeDocument(folder), false);
            job.check();
            files.sort(Comparator.comparing(file -> file.name));
            return files;
        }, files -> showSourceChoices(op, files));
    }

    private void showSourceChoices(Operation op, List<InputDocument> files) {
        if (files.isEmpty()) {
            status.setText("No files in the selected folder.");
            return;
        }
        status.setText("Choose an archive or numbered part.");
        String[] labels = files.stream().map(file -> file.name).toArray(String[]::new);
        new AlertDialog.Builder(this)
            .setTitle("Choose an archive or numbered part")
            .setItems(labels, (d, i) -> accept(op, archiveGroup(files, files.get(i))))
            .setOnCancelListener(d -> status.setText("Cancelled."))
            .show();
    }

    private static List<InputDocument> archiveGroup(List<InputDocument> files, InputDocument selected) {
        List<InputDocument> group = new ArrayList<>();
        group.add(selected);
        String stem = MobileStreams.volumeStem(selected.name);
        files.stream().filter(file -> file != selected && MobileStreams.volumeMember(stem, file.name)).forEach(group::add);
        return group;
    }

    private void readSelectedFiles(Intent data) {
        Operation op = operation;
        start(job -> {
            List<Uri> uris = selectedUris(data);
            DocumentStore.requireInputCount(uris.size(), "Choose between 1 and " + DocumentStore.MAX_DOCUMENTS + " files.");
            List<InputDocument> inputs = new ArrayList<>();
            for (Uri uri : uris) {
                job.check();
                inputs.add(documents.document(uri));
            }
            return inputs;
        }, inputs -> {
            status.setText("Reading selected files…");
            accept(op, inputs);
        });
    }

    private static List<Uri> selectedUris(Intent data) {
        ClipData clip = data.getClipData();
        if (clip == null) {
            Uri uri = data.getData();
            return uri == null ? Collections.emptyList() : Collections.singletonList(uri);
        }
        List<Uri> uris = new ArrayList<>();
        for (int i = 0; i < clip.getItemCount(); i++) uris.add(clip.getItemAt(i).getUri());
        return uris;
    }

    private void accept(Operation op, List<InputDocument> inputs) {
        try {
            DocumentStore.validateInputs(inputs, op);
            if (op == Operation.BROWSE) {
                start(job -> job.process(inputs, op, null), status::setText);
            } else {
                selection = inputs;
                operation = op;
                startActivityForResult(treeIntent(true), DESTINATION);
            }
        } catch (IOException error) {
            status.setText(error.getMessage());
        }
    }

    private <T> void start(Work<T> work, Consumer<T> completed) {
        if (active != null) return;
        ArchiveJob job = new ArchiveJob(getCacheDir(), getApplicationInfo().nativeLibraryDir + "/libcratezip_cli.so", documents);
        active = job;
        setWorking(true);
        status.setText("Working…");
        new Thread(() -> {
            Runnable done;
            try {
                T value = work.run(job);
                done = () -> {
                    if (job.cancelled) status.setText("Cancelled.");
                    else completed.accept(value);
                };
            } catch (Exception error) {
                done = () -> status.setText(job.cancelled && !(error instanceof CleanupFailure)
                    ? "Cancelled." : Objects.toString(error.getMessage(), "Archive operation failed."));
            }
            Runnable complete = done;
            ui.post(() -> {
                if (finish(job)) complete.run();
            });
        }, "cratezip-archive").start();
    }

    private boolean finish(ArchiveJob job) {
        if (active != job || isFinishing()) return false;
        active = null;
        setWorking(false);
        return true;
    }

    private void setWorking(boolean working) {
        actions.forEach(action -> action.setEnabled(!working));
        cancel.setEnabled(working);
    }

    @Override protected void onDestroy() {
        ArchiveJob job = active;
        active = null;
        if (job != null) job.cancel();
        super.onDestroy();
    }

    private interface Work<T> { T run(ArchiveJob job) throws Exception; }
}
