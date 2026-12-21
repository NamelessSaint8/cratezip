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
import android.os.ParcelFileDescriptor;
import android.os.SystemClock;
import android.os.storage.StorageManager;
import android.os.storage.StorageVolume;
import android.system.ErrnoException;
import android.system.Os;
import android.system.OsConstants;
import android.text.TextUtils;
import android.util.Base64;
import dev.seven.prototype.CoverageActivity.Picker;
import dev.seven.prototype.ArchiveJob.Operation;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;
import java.io.BufferedReader;
import java.io.File;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.io.UncheckedIOException;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.HashSet;
import java.util.List;
import java.util.Random;
import java.util.Set;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;
import java.util.function.Predicate;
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
            rejectRenamedMember();
            checkFolderAndSelection();
            cancelActiveCopy();
            cancelNativeWorker();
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
        results.putString("activity", "Real archive browse, compression, extraction, multipart folder, picker, held-provider and paused-worker cancellation verified.");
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
        files(new File(input, "a.txt"));
        reply(Picker.DESTINATION, new ActivityResult(Activity.RESULT_CANCELED, null));
        clickOperation(Operation.COMPRESS);
        awaitStatus("Cancelled.");
        require(output.list().length == 0, "Cancelling the destination picker published an archive.");
        files(new File(input, "b.bin"));
        reply(Picker.DESTINATION, new ActivityResult(Activity.RESULT_OK, new Intent()));
        clickOperation(Operation.COMPRESS);
        awaitStatus("Reading selected files…");
        waitForIdleSync();
        require(output.list().length == 0, "An empty destination result published an archive.");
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

    private void rejectRenamedMember() throws Exception {
        Set<String> before = new HashSet<>(Arrays.asList(output.list()));
        documents.rewriteFileNames = true;
        try {
            files(new File(output, "Archive.zip"));
            folder(output, Picker.DESTINATION);
            choose(Operation.EXTRACT, Picker.FILES);
            awaitStatus("The provider changed an extracted filename.");
            require(before.equals(new HashSet<>(Arrays.asList(output.list()))), "Provider rename left a staged item or changed published output.");
        } finally { documents.rewriteFileNames = false; }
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
        File[] excessive = new File[DocumentStore.MAX_DOCUMENTS + 1];
        Arrays.fill(excessive, new File(input, "a.txt"));
        files(excessive);
        choose(Operation.BROWSE, Picker.FILES);
        awaitStatus("Choose between 1 and");
    }

    private void startBlockedCopy() throws Exception {
        files(new File(input, "hold.bin"));
        choose(Operation.BROWSE, Picker.FILES);
        await(() -> documents.blocked() && workerReading(MobileStreams.class, "copy"),
            "Archive worker did not block reading the held provider pipe.");
    }

    private void cancelActiveCopy() throws Exception {
        startBlockedCopy();
        try {
            clickButton("Cancel");
            awaitStatus("Cancelled.");
            await(this::noStagedJobs, "Cancelled copy left a staged archive job.");
            require(documents.blocked(), "Provider writer was released before copy cancellation completed.");
            require(!new File(output, "Archive 3.zip").exists(), "Cancelled operation published output.");
        } finally { documents.release(); }
    }

    private void closeActiveCopy() throws Exception {
        startBlockedCopy();
        try {
            finishActivity();
            await(this::noStagedJobs, "Closing the activity left a staged archive job.");
            require(documents.blocked(), "Provider writer was released before activity cancellation completed.");
        } finally { documents.release(); }
    }

    private void cancelNativeWorker() throws Exception {
        File source = new File(input, "native-cancel.bin");
        Set<String> before = new HashSet<>(Arrays.asList(output.list()));
        NativeWorker paused = null;
        try {
            writeCompressionFixture(source);
            files(source);
            folder(output, Picker.DESTINATION);
            clickOperation(Operation.COMPRESS);
            paused = pauseNativeWorker();
            NativeWorker observed = paused;
            await(() -> nativeWorkerStopped(observed), "Native compression worker did not stop.");
            clickButton("Cancel");
            awaitStatus("Cancelled.");
            await(this::noStagedJobs, "Cancelled native compression left a staged archive job.");
            require(currentNativeWorker(paused) == null, "Cancelled native compression process is still present.");
            require(before.equals(new HashSet<>(Arrays.asList(output.list()))), "Cancelled native compression changed the destination.");
        } finally {
            try { resumeNativeWorker(paused); }
            finally { Files.deleteIfExists(source.toPath()); }
        }
    }

    private static void writeCompressionFixture(File source) throws IOException {
        Random random = new Random(71);
        byte[] bytes = new byte[64 * 1024];
        try (OutputStream stream = Files.newOutputStream(source.toPath())) {
            for (int block = 0; block < 1536; block++) {
                random.nextBytes(bytes);
                stream.write(bytes);
            }
        }
    }

    private NativeWorker pauseNativeWorker() throws IOException {
        AtomicReference<NativeWorker> paused = new AtomicReference<>();
        await(() -> {
            if (!workerReading(ArchiveJob.class, "run")) return false;
            NativeWorker worker = nativeWorker();
            if (worker == null) return false;
            try { Os.kill(worker.pid, OsConstants.SIGSTOP); }
            catch (ErrnoException error) {
                if (error.errno == OsConstants.ESRCH) return false;
                throw new IllegalStateException("Cannot pause the fixture native worker.", error);
            }
            paused.set(worker);
            return true;
        }, "Archive worker did not enter native compression.");
        return paused.get();
    }

    private boolean nativeWorkerStopped(NativeWorker observed) {
        NativeWorker worker = currentNativeWorker(observed);
        return worker != null && worker.state.startsWith("T");
    }

    private void resumeNativeWorker(NativeWorker paused) throws ErrnoException {
        if (paused == null) return;
        NativeWorker worker = currentNativeWorker(paused);
        if (worker != null) {
            try { Os.kill(worker.pid, OsConstants.SIGCONT); }
            catch (ErrnoException error) { if (error.errno != OsConstants.ESRCH) throw error; }
        }
    }

    private NativeWorker nativeWorker() {
        String parent = Integer.toString(android.os.Process.myPid());
        NativeWorker supervisor = findNativeWorker("-P " + parent, worker -> worker.compressionChild(parent, "mobile-worker create "));
        if (supervisor == null) return null;
        String supervisorPid = Integer.toString(supervisor.pid);
        return findNativeWorker("-P " + supervisorPid, worker -> worker.compressionChild(supervisorPid, "create "));
    }

    private NativeWorker currentNativeWorker(NativeWorker expected) {
        return findNativeWorker("-p " + expected.pid, worker -> worker.pid == expected.pid && worker.arguments.equals(expected.arguments));
    }

    private NativeWorker findNativeWorker(String selector, Predicate<NativeWorker> matches) {
        // Select only this application's supervisor/worker or the previously
        // identified fixture child. The test itself sends stop/resume signals.
        try (BufferedReader reader = new BufferedReader(new InputStreamReader(
                new ParcelFileDescriptor.AutoCloseInputStream(getUiAutomation().executeShellCommand("ps " + selector + " -w -o PID,PPID,STAT,ARGS"))))) {
            for (String line; (line = reader.readLine()) != null; ) {
                NativeWorker worker = NativeWorker.parse(line);
                if (worker != null && matches.test(worker)) return worker;
            }
            return null;
        } catch (IOException error) { throw new UncheckedIOException(error); }
    }

    private static final class NativeWorker {
        final int pid;
        final String parent, state, arguments;
        private NativeWorker(String[] fields) {
            pid = Integer.parseInt(fields[0]);
            parent = fields[1];
            state = fields[2];
            arguments = fields[4];
        }

        static NativeWorker parse(String line) {
            String[] fields = line.trim().split("\\s+", 5);
            if (fields.length != 5) return null;
            if (!"libcratezip_cli.so".equals(new File(fields[3]).getName())) return null;
            return new NativeWorker(fields);
        }

        boolean compressionChild(String parent, String command) {
            return this.parent.equals(parent) && arguments.startsWith(command) && arguments.endsWith("/input/native-cancel.bin");
        }
    }

    private boolean workerReading(Class<?> phase, String method) {
        return Thread.getAllStackTraces().entrySet().stream()
            .filter(entry -> entry.getKey().getName().equals("cratezip-archive"))
            .map(entry -> Arrays.asList(entry.getValue()))
            .anyMatch(stack -> stack.stream().anyMatch(frame -> phase.getName().equals(frame.getClassName()) && method.equals(frame.getMethodName()))
                && stack.stream().anyMatch(frame -> "read".equals(frame.getMethodName())));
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
