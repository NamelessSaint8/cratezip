package dev.seven.prototype;

import android.app.Activity;
import android.app.Instrumentation;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.os.SystemClock;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.Collections;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

public class StreamProbe extends Instrumentation {


    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle results = new Bundle();
        try {
            runChecks(results);
            finish(Activity.RESULT_OK, results);
        } catch (Exception failure) {
            results.putString("stream", failure.toString());
            finish(Activity.RESULT_CANCELED, results);
        }
    }

    protected void runChecks(Bundle results) throws Exception {
        checkProviderStream();
        checkArchiveEngine();
        checkWorkflowFailures();
        checkInterruptedWorkerReap();
        results.putString("stream", "Android provider pipe has unknown length; bounded copy and cancellation passed.");
        results.putString("archive", "Native Android ZIP create, multipart browse and extraction, payload and missing-part cleanup passed.");
        results.putString("workflow", "Input validation, cancellation and provider staging failures passed.");
    }

    private void checkInterruptedWorkerReap() throws Exception {
        // A real owned process remains blocked on stdin until the test takes
        // its interrupted waiter through the original exception and reap.
        Process worker = new ProcessBuilder("/system/bin/cat").start();
        CountDownLatch ready = new CountDownLatch(1);
        AtomicBoolean restored = new AtomicBoolean();
        Thread reaper = new Thread(() -> {
            Thread.currentThread().interrupt();
            ready.countDown();
            try { ArchiveJob.reapWorker(worker); }
            catch (InterruptedException expected) {
                restored.set(Thread.currentThread().isInterrupted() && !worker.isAlive());
            }
        }, "fixture-worker-reaper");
        try {
            reaper.start();
            awaitInterruptedWait(reaper, worker, ready);
            worker.getOutputStream().close();
            reaper.join(5000);
            require(!reaper.isAlive() && restored.get(), "Worker was not reaped before restoring the interrupt.");
        } finally {
            worker.getOutputStream().close();
            if (worker.isAlive()) worker.destroyForcibly().waitFor();
            reaper.join(5000);
        }
    }

    private static void awaitInterruptedWait(Thread reaper, Process worker, CountDownLatch ready) throws Exception {
        require(ready.await(5, TimeUnit.SECONDS), "Interrupted worker waiter did not start.");
        long deadline = SystemClock.elapsedRealtime() + 5000;
        while (reaper.isInterrupted() && SystemClock.elapsedRealtime() < deadline) SystemClock.sleep(10);
        require(reaper.isAlive() && worker.isAlive() && !reaper.isInterrupted(), "Interrupted waiter did not continue reaping the held worker.");
    }

    private void checkProviderStream() throws Exception {
        checkNumberedNames();
        android.content.ContentResolver provider = getTargetContext().getContentResolver();
        try (ParcelFileDescriptor descriptor = provider.openFileDescriptor(PipeProvider.URI, "r")) {
            require(descriptor != null && descriptor.getStatSize() < 0, "Expected a non-seekable provider pipe.");
        }
        DocumentStore documents = new DocumentStore(provider);
        ByteArrayOutputStream copied = new ByteArrayOutputStream();
        AtomicBoolean cancelled = new AtomicBoolean();
        MobileStreams streams = new MobileStreams(cancelled::get);
        try (InputStream stream = documents.open(PipeProvider.URI)) {
            require(streams.copy(stream, copied, PipeProvider.PAYLOAD.length) == 0,
                "Exact size did not consume the budget.");
        }
        require(Arrays.equals(copied.toByteArray(), PipeProvider.PAYLOAD), "Wrong provider payload.");
        try (InputStream stream = documents.open(PipeProvider.URI)) {
            expectMessage(() -> streams.copy(stream, new ByteArrayOutputStream(), 3),
                "storage limit");
        }
        ByteArrayOutputStream stopAfterWrite = new ByteArrayOutputStream() {
            @Override public synchronized void write(byte[] bytes, int start, int size) {
                super.write(bytes, start, size);
                cancelled.set(true);
            }
        };
        try (InputStream stream = documents.open(PipeProvider.URI)) {
            expectMessage(() -> streams.copy(stream, stopAfterWrite, PipeProvider.PAYLOAD.length),
                "Cancelled");
        }
    }

    private void checkNumberedNames() throws IOException {
        for (String invalid : Arrays.asList(null, "", ".001", "fixture.01", "fixture.000", "fixture.12a", "fixture.００１", "fixture.001\n")) {
            require(MobileStreams.volumeStem(invalid) == null, "Invalid numbered part was accepted: " + invalid);
        }
        require("fixture.zip".equals(MobileStreams.volumeStem("fixture.zip.001")), "Numbered archive stem changed.");
        require("fixture\nzip".equals(MobileStreams.volumeStem("fixture\nzip.00001")), "Numbered stem or leading zeros changed.");
        require(MobileStreams.volumeMember("fixture.zip", "fixture.zip.002"), "Matching volume was rejected.");
        require(!MobileStreams.volumeMember("fixture.zip", "Fixture.zip.002"), "Unrelated volume was accepted.");
        require(!MobileStreams.volumeMember(null, "fixture.zip.002"), "Unnumbered selection gained a volume.");
    }

    private void checkArchiveEngine() throws Exception {
        File root = Files.createTempDirectory(getTargetContext().getCacheDir().toPath(), "mobile-engine-").toFile();
        try {
            File input = new File(root, "expected.bin");
            Files.write(input.toPath(), PipeProvider.PAYLOAD);
            File archive = new File(root, "created.zip");
            run(0, "create", archive.getAbsolutePath(), input.getAbsolutePath());
            byte[] bytes = Files.readAllBytes(archive.toPath());
            int span = (bytes.length + 2) / 3;
            for (int part = 0; part < 3; part++) {
                File path = new File(root, "fixture.zip.00" + (part + 1));
                Files.write(path.toPath(), Arrays.copyOfRange(bytes, part * span, Math.min(bytes.length, (part + 1) * span)));
            }
            File second = new File(root, "fixture.zip.002");
            File third = new File(root, "fixture.zip.003");
            File output = new File(root, "output");
            require(run(0, "list", second.getAbsolutePath()).contains("3 volume(s)"), "Expected three volumes.");
            run(0, "mobile-extract", third.getAbsolutePath(), output.getAbsolutePath());
            require(Arrays.equals(Files.readAllBytes(new File(output, input.getName()).toPath()), PipeProvider.PAYLOAD), "Native extraction changed the payload.");
            Files.delete(second.toPath());
            File rejected = new File(root, "rejected");
            require(run(1, "mobile-extract", third.getAbsolutePath(), rejected.getAbsolutePath())
                .contains("Missing volume 002"), "Expected the missing middle volume error.");
            require(!rejected.exists(), "A rejected archive left output.");
        } finally {
            remove(root);
        }
    }

    private void checkWorkflowFailures() throws Exception {
        DocumentStore documents = new DocumentStore(getTargetContext().getContentResolver());
        File cache = getTargetContext().getCacheDir();
        String executable = getTargetContext().getApplicationInfo().nativeLibraryDir + "/libcratezip_cli.so";
        DocumentStore.InputDocument first = new DocumentStore.InputDocument(PipeProvider.URI, "fixture.zip.001");
        DocumentStore.InputDocument second = new DocumentStore.InputDocument(PipeProvider.URI, "fixture.zip.002");
        DocumentStore.InputDocument unrelated = new DocumentStore.InputDocument(PipeProvider.URI, "other.zip");
        DocumentStore.validateInputs(Arrays.asList(first, second), ArchiveJob.Operation.BROWSE);
        expectMessage(() -> DocumentStore.validateInputs(Collections.emptyList(), ArchiveJob.Operation.BROWSE), "Too many files");
        expectMessage(() -> DocumentStore.validateInputs(Arrays.asList(first, first), ArchiveJob.Operation.COMPRESS), "duplicate input filename");
        for (String name : Arrays.asList(null, "", ".", "..", "a/b", "a\\b", "a\0b")) {
            DocumentStore.InputDocument invalid = new DocumentStore.InputDocument(PipeProvider.URI, name);
            expectMessage(() -> DocumentStore.validateInputs(Collections.singletonList(invalid), ArchiveJob.Operation.COMPRESS), "Invalid or duplicate input filename");
        }
        DocumentStore.validateInputs(Collections.singletonList(new DocumentStore.InputDocument(PipeProvider.URI, "line\nname")), ArchiveJob.Operation.COMPRESS);
        expectMessage(() -> DocumentStore.validateInputs(Arrays.asList(first, unrelated), ArchiveJob.Operation.BROWSE), "numbered parts");
        require(MobileStreams.volumeStem("fixture.zip.000") == null, "Zero part is not valid.");
        ArchiveJob cancelled = new ArchiveJob(cache, executable, documents);
        require(cancelled.cancel(), "Pre-publication cancellation was rejected.");
        expectMessage(() -> cancelled.process(Collections.singletonList(first), ArchiveJob.Operation.BROWSE, null), "Cancelled");
        ArchiveJob published = new ArchiveJob(cache, executable, documents);
        published.beginPublication();
        require(!published.cancel(), "Cancellation won after publication began.");
        expectMessage(() -> new ArchiveJob(cache, executable, documents).process(Collections.singletonList(unrelated), ArchiveJob.Operation.BROWSE, null), "Error");
        checkProviderSaveFailures(cache, executable, documents);
    }

    private void checkProviderSaveFailures(File cache, String executable, DocumentStore documents) throws Exception {
        File result = File.createTempFile("save-failure-", ".zip", cache);
        try {
            expectMessage(() -> documents.export(new ArchiveJob(cache, executable, documents), PipeProvider.ROOT, result), "does not support staged saves");
            require(!PipeProvider.staged, "Rejected staging item was not deleted.");
            PipeProvider.scenario = PipeProvider.Scenario.EMPTY_METADATA;
            expectMessage(() -> documents.export(new ArchiveJob(cache, executable, documents), PipeProvider.ROOT, result), "Cannot inspect staged document");
            require(!PipeProvider.staged, "Missing provider row left a staging item.");
            PipeProvider.scenario = PipeProvider.Scenario.REJECT_CLEANUP;
            expectMessage(() -> documents.export(new ArchiveJob(cache, executable, documents), PipeProvider.ROOT, result), "Remove the CrateZip staging item");
            require(PipeProvider.staged, "Provider rejection was not exercised.");
        } finally {
            PipeProvider.scenario = PipeProvider.Scenario.UNSUPPORTED_SAVE;
            PipeProvider.staged = false;
            Files.deleteIfExists(result.toPath());
        }
    }

    private String run(int expected, String... arguments) throws Exception {
        String[] command = new String[arguments.length + 1];
        command[0] = getTargetContext().getApplicationInfo().nativeLibraryDir + "/libcratezip_cli.so";
        System.arraycopy(arguments, 0, command, 1, arguments.length);
        Process child = new ProcessBuilder(command).redirectErrorStream(true).start();
        ByteArrayOutputStream receipt = new ByteArrayOutputStream();
        int status;
        try (InputStream output = child.getInputStream()) {
            new MobileStreams(() -> false).copy(output, receipt, 128 * 1024);
            status = child.waitFor();
        } finally {
            if (child.isAlive()) child.destroyForcibly();
        }
        String text = new String(receipt.toByteArray(), StandardCharsets.UTF_8);
        require(status == expected, "Native exit was " + status + ": " + text);
        return text;
    }

    private static void remove(File file) throws IOException {
        File[] children = file.listFiles();
        if (children != null) for (File child : children) remove(child);
        Files.delete(file.toPath());
    }

    static void require(boolean passed, String message) throws IOException {
        if (!passed) throw new IOException(message);
    }

    private static void expectMessage(Check test, String message) throws Exception {
        try {
            test.run();
        } catch (IOException failure) {
            require(failure.getMessage().contains(message), failure.toString());
            return;
        }
        throw new IOException("Expected a failure mentioning " + message);
    }

    private interface Check { void run() throws Exception; }

}
