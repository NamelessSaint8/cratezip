package dev.seven.prototype;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.Activity;
import android.app.Instrumentation.ActivityResult;
import android.app.UiAutomation;
import android.content.ClipData;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.os.Environment;
import android.os.SystemClock;
import android.os.storage.StorageManager;
import android.os.storage.StorageVolume;
import android.text.TextUtils;
import android.util.Base64;
import dev.seven.prototype.CoverageActivity.Picker;
import dev.seven.prototype.ArchiveJob.Operation;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;
import java.io.File;
import java.io.IOException;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;
import org.jacoco.agent.rt.RT;

public class CoverageProbe extends StreamProbe {
    private String fixtureVolume;
    private CoverageActivity activity;
    private File root;
    private FixtureDocuments documents;
    private File input, output, empty, volumes;

    @Override public void onCreate(Bundle arguments) {
        fixtureVolume = arguments.getString("fixtureVolume", "");
        super.onCreate(arguments);
    }

    @Override protected void runChecks(Bundle results) throws Exception {
        super.runChecks(results);
        root = Files.createTempDirectory(fixtureStorage().toPath(), "cratezip-coverage-").toFile();
        prepareFiles();
        documents = new FixtureDocuments(root, getTargetContext().getPackageName());
        PipeProvider.fixtures = documents;
        try {
            configureAccessibility();
            Intent intent = new Intent(getTargetContext(), CoverageActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            activity = (CoverageActivity) startActivitySync(intent);
            checkPrivacyAndCancellation();
            createAndRestore();
            checkFolderAndSelection();
            cancelActiveCopy();
            closeActiveCopy();
        } finally {
            documents.release();
            finishActivity();
            waitForIdleSync();
            PipeProvider.fixtures = null;
        }
        File coverage = new File(root, "coverage.exec");
        byte[] executionData = RT.getAgent().getExecutionData(false);
        Files.write(coverage.toPath(), executionData);
        results.putString("coverageFile", coverage.getAbsolutePath());
        results.putString("coverageData", Base64.encodeToString(executionData, Base64.NO_WRAP));
        results.putString("activity", "Real archive browse, compression, extraction, multipart folder, picker and active-copy cancellation verified.");
    }

    private File fixtureStorage() throws IOException {
        StorageManager manager = getTargetContext().getSystemService(StorageManager.class);
        for (File directory : getTargetContext().getExternalFilesDirs(null)) {
            if (directory == null || !Environment.MEDIA_MOUNTED.equals(Environment.getExternalStorageState(directory))) continue;
            StorageVolume volume = manager.getStorageVolume(directory);
            if (volume == null) continue;
            String uuid = volume.isEmulated() ? "emulated" : volume.getUuid();
            if (fixtureVolume.equals(uuid)) return directory;
        }
        throw new IOException("Requested fixture volume is unavailable: " + fixtureVolume);
    }

    private void prepareFiles() throws IOException {
        input = new File(root, "input");
        output = new File(root, "output");
        empty = new File(root, "empty");
        volumes = new File(root, "volumes");
        for (File folder : Arrays.asList(input, output, empty, volumes)) Files.createDirectory(folder.toPath());
        Files.write(new File(input, "a.txt").toPath(), new byte[]{1, 2, 3});
        Files.write(new File(input, "b.bin").toPath(), PipeProvider.PAYLOAD);
        Files.createFile(new File(input, "hold.bin").toPath());
    }

    private void checkPrivacyAndCancellation() throws Exception {
        clickButton("Privacy policy");
        clickDialog(new DialogItem(activity.getText(android.R.string.ok), android.R.id.button1));
        reply(Picker.FILES, new ActivityResult(Activity.RESULT_CANCELED, null));
        clickOperation(Operation.COMPRESS);
        awaitStatus("Cancelled.");
    }

    private void createAndRestore() throws Exception {
        files(new File(input, "a.txt"), new File(input, "b.bin"));
        folder(output, Picker.DESTINATION);
        clickOperation(Operation.COMPRESS);
        awaitStatus("Saved Archive.zip.");
        require(new File(output, "Archive.zip").isFile(), "Compression result was not published.");
        files(new File(output, "Archive.zip"));
        choose(Operation.BROWSE, Picker.FILES);
        awaitStatus("a.txt");
        files(new File(output, "Archive.zip"));
        folder(output, Picker.DESTINATION);
        choose(Operation.EXTRACT, Picker.FILES);
        awaitStatus("Saved Extracted.");
        require(Arrays.equals(Files.readAllBytes(new File(output, "Extracted/a.txt").toPath()), new byte[]{1, 2, 3}), "Extracted text changed.");
        require(Arrays.equals(Files.readAllBytes(new File(output, "Extracted/b.bin").toPath()), PipeProvider.PAYLOAD), "Extracted bytes changed.");
        files(new File(input, "a.txt"));
        folder(output, Picker.DESTINATION);
        clickOperation(Operation.COMPRESS);
        awaitStatus("Saved Archive 2.zip.");
        require(new File(output, "Archive 2.zip").isFile(), "Existing output was overwritten.");
    }

    private void checkFolderAndSelection() throws Exception {
        byte[] zip = Files.readAllBytes(new File(output, "Archive.zip").toPath());
        int length = (zip.length + 2) / 3;
        for (int part = 0; part < 3; part++)
            Files.write(new File(volumes, "fixture.zip.00" + (part + 1)).toPath(), Arrays.copyOfRange(zip, part * length, Math.min(zip.length, (part + 1) * length)));
        folder(volumes, Picker.SOURCE);
        choose(Operation.BROWSE, Picker.SOURCE);
        clickDialog("fixture.zip.002");
        awaitStatus("3 volume(s)");
        folder(empty, Picker.SOURCE);
        choose(Operation.BROWSE, Picker.SOURCE);
        awaitStatus("No files in the selected folder.");
        files(new File(output, "Archive.zip"), new File(output, "Archive 2.zip"));
        choose(Operation.BROWSE, Picker.FILES);
        awaitStatus("Select one archive or the numbered parts of one archive.");
        reply(Picker.FILES, new ActivityResult(Activity.RESULT_OK, new Intent()));
        choose(Operation.BROWSE, Picker.FILES);
        awaitStatus("Choose between 1 and");
    }

    private void startBlockedCopy() throws Exception {
        files(new File(input, "hold.bin"));
        choose(Operation.BROWSE, Picker.FILES);
        await(documents::blocked, "Provider did not open the blocked stream.");
    }

    private void cancelActiveCopy() throws Exception {
        startBlockedCopy();
        clickButton("Cancel");
        documents.release();
        awaitStatus("Cancelled.");
        require(!new File(output, "Archive 3.zip").exists(), "Cancelled operation published output.");
    }

    private void closeActiveCopy() throws Exception {
        startBlockedCopy();
        finishActivity();
        documents.release();
        await(this::noStagedJobs, "Closing the activity left a staged archive job.");
    }

    private boolean noStagedJobs() {
        String[] jobs = getTargetContext().getCacheDir().list((directory, name) -> name.startsWith("cratezip-job-"));
        return jobs != null && jobs.length == 0;
    }

    private void finishActivity() throws IOException {
        if (activity == null || activityState(activity::isDestroyed)) return;
        runOnMainSync(activity::finish);
        await(() -> activityState(activity::isDestroyed), "Activity did not finish.");
    }

    private void files(File... paths) {
        Intent data = new Intent();
        Uri first = documents.documentUri(paths[0]);
        if (paths.length == 1) data.setData(first);
        else {
            ClipData clip = ClipData.newRawUri("Fixture", first);
            for (int i = 1; i < paths.length; i++) clip.addItem(new ClipData.Item(documents.documentUri(paths[i])));
            data.setClipData(clip);
        }
        reply(Picker.FILES, new ActivityResult(Activity.RESULT_OK, data));
    }

    private void folder(File path, Picker picker) {
        Intent data = new Intent().setData(documents.treeUri(path));
        reply(picker, new ActivityResult(Activity.RESULT_OK, data));
    }

    private void reply(Picker picker, ActivityResult result) {
        runOnMainSync(() -> activity.enqueue(picker, result));
    }

    private boolean activityState(BooleanSupplier condition) {
        AtomicBoolean state = new AtomicBoolean();
        runOnMainSync(() -> state.set(condition.getAsBoolean()));
        return state.get();
    }

    private void clickButton(String text) throws IOException {
        await(() -> activityState(activity::hasWindowFocus), "Activity window did not gain focus before: " + text);
        runOnMainSync(() -> {
            if (!activity.button(text).isEnabled() || !activity.button(text).performClick()) throw new AssertionError("Button disabled: " + text);
        });
    }

    private void clickOperation(Operation operation) throws IOException {
        switch (operation) {
            case BROWSE: clickButton("Browse archive"); break;
            case EXTRACT: clickButton("Extract archive"); break;
            case COMPRESS: clickButton("Compress files to ZIP"); break;
        }
    }

    private void choose(Operation operation, Picker picker) throws Exception {
        clickOperation(operation);
        clickDialog(picker == Picker.FILES ? "Choose files" : "Choose source folder");
    }

    private void clickDialog(CharSequence text) throws IOException {
        clickDialog(new DialogItem(text, 0));
    }

    private void clickDialog(DialogItem item) throws IOException {
        try { await(() -> clickAccessibleText(item), "Dialog item unavailable: " + item.text); }
        catch (IOException error) { throw new IOException(error.getMessage() + "; activity focused: " + activityState(activity::hasWindowFocus) + "; observed: " + status(), error); }
    }

    private void configureAccessibility() {
        UiAutomation automation = getUiAutomation();
        AccessibilityServiceInfo service = automation.getServiceInfo();
        service.flags |= AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS | AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS;
        automation.setServiceInfo(service);
    }

    private boolean clickAccessibleText(DialogItem item) {
        for (AccessibilityWindowInfo window : getUiAutomation().getWindows()) {
            if (clickApplicationWindow(window.getRoot(), item)) return true;
        }
        return false;
    }

    private boolean clickApplicationWindow(AccessibilityNodeInfo window, DialogItem item) {
        if (window == null) return false;
        if (!TextUtils.equals(getTargetContext().getPackageName(), window.getPackageName())) return false;
        List<AccessibilityNodeInfo> nodes = item.id == 0
            ? window.findAccessibilityNodeInfosByText(item.text)
            : window.findAccessibilityNodeInfosByViewId(activity.getResources().getResourceName(item.id));
        for (AccessibilityNodeInfo node : nodes) {
            if (item.matches(node) && clickNode(node)) return true;
        }
        return false;
    }

    private static final class DialogItem {
        final String text;
        final int id;

        DialogItem(CharSequence text, int id) { this.text = text.toString(); this.id = id; }

        boolean matches(AccessibilityNodeInfo node) {
            return node.isVisibleToUser() && text.equalsIgnoreCase(String.valueOf(node.getText()));
        }
    }

    private static boolean clickNode(AccessibilityNodeInfo node) {
        for (AccessibilityNodeInfo item = node; item != null; item = item.getParent()) {
            if (item.isClickable() && item.performAction(AccessibilityNodeInfo.ACTION_CLICK)) return true;
        }
        return false;
    }

    private String status() {
        AtomicReference<String> message = new AtomicReference<>();
        runOnMainSync(() -> message.set(activity.status()));
        return message.get();
    }

    private void awaitStatus(String text) throws Exception {
        try { await(() -> status().contains(text), "Expected activity status: " + text); }
        catch (IOException error) { throw new IOException(error.getMessage() + "; observed: " + status(), error); }
    }

    private static void await(BooleanSupplier condition, String failure) throws IOException {
        long deadline = SystemClock.elapsedRealtime() + 30_000;
        do {
            if (condition.getAsBoolean()) return;
            SystemClock.sleep(50);
        } while (SystemClock.elapsedRealtime() < deadline);
        throw new IOException(failure);
    }
}
