package dev.seven.prototype;

import android.net.Uri;
import android.provider.DocumentsContract.Document;
import java.io.BufferedReader;
import java.io.Closeable;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

final class ArchiveJob {
    enum OutputKind {
        FOLDER(Document.MIME_TYPE_DIR, "Extracted", ""), ZIP("application/zip", "Archive", ".zip");
        final String mime, basename, extension;
        OutputKind(String mime, String basename, String extension) {
            this.mime = mime;
            this.basename = basename;
            this.extension = extension;
        }
    }

    enum Operation {
        BROWSE(null), EXTRACT(OutputKind.FOLDER), COMPRESS(OutputKind.ZIP);
        final OutputKind output;
        Operation(OutputKind output) { this.output = output; }
    }
    private static final long INPUT_LIMIT = 256L * 1024 * 1024;
    private final File cache;
    private final String executable;
    private final DocumentStore documents;

    ArchiveJob(File cache, String executable, DocumentStore documents) {
        this.cache = cache;
        this.executable = executable;
        this.documents = documents;
    }

    volatile boolean cancelled;
    private boolean publishing;
    // Staging input and running the native worker are disjoint job phases.
    private volatile Runnable interrupt;

    synchronized boolean cancel() {
        if (publishing) return false;
        cancelled = true;
        Runnable running = interrupt;
        if (running != null) running.run();
        return true;
    }

    private static void closeInput(InputStream stream) {
        new Thread(() -> close(stream), "cratezip-close-input").start();
    }

    private static void close(Closeable stream) {
        try { stream.close(); } catch (IOException ignored) {}
    }

    static void reapWorker(Process worker) throws InterruptedException {
        InterruptedException interrupted = null;
        for (;;) {
            try { worker.waitFor(); break; }
            catch (InterruptedException failure) { interrupted = failure; }
        }
        if (interrupted != null) {
            Thread.currentThread().interrupt();
            throw interrupted;
        }
    }

    void check() throws IOException {
        if (cancelled) throw new IOException("Cancelled.");
    }

    synchronized void beginPublication() throws IOException {
        check();
        publishing = true;
    }

    String process(List<DocumentStore.InputDocument> input, Operation op, Uri destination)
            throws Exception {
        File work = Files.createTempDirectory(cache.toPath(), "cratezip-job-").toFile();
        try {
            File source = new File(work, "input");
            Files.createDirectory(source.toPath());
            List<String> staged = new ArrayList<>();
            long remaining = INPUT_LIMIT;
            MobileStreams streams = new MobileStreams(() -> cancelled);
            for (DocumentStore.InputDocument document : input) {
                check();
                File file = new File(source, document.name);
                try (InputStream in = documents.open(document.uri);
                     OutputStream out = Files.newOutputStream(file.toPath(),
                         java.nio.file.StandardOpenOption.CREATE_NEW,
                         java.nio.file.StandardOpenOption.WRITE)) {
                    interrupt = () -> closeInput(in);
                    remaining = streams.copy(in, out, remaining);
                } finally {
                    interrupt = null;
                }
                staged.add(file.getAbsolutePath());
            }
            if (op == Operation.BROWSE) return run(Arrays.asList("list", staged.get(0)));
            File output = new File(work, op.output.basename + op.output.extension);
            if (op == Operation.COMPRESS) {
                staged.add(0, output.getAbsolutePath());
                staged.add(0, "create");
                run(staged);
            } else {
                run(Arrays.asList("mobile-extract", staged.get(0), output.getAbsolutePath()));
            }
            return "Saved " + documents.export(this, destination, output) + ".";
        } finally {
            remove(work);
        }
    }

    private String run(List<String> arguments) throws Exception {
        check();
        List<String> command = new ArrayList<>(Arrays.asList(executable, "mobile-worker"));
        command.addAll(arguments);
        Process worker = new ProcessBuilder(command).redirectErrorStream(true).start();
        // The native supervisor owns the actual worker and reaps it on EOF.
        interrupt = () -> close(worker.getOutputStream());
        try {
            check();
            StringBuilder output = new StringBuilder();
            try (BufferedReader reader = new BufferedReader(new InputStreamReader(worker.getInputStream()))) {
                char[] buffer = new char[4096];
                for (int count; (count = reader.read(buffer)) != -1; ) {
                    if (output.length() < 128_000) output.append(buffer, 0, count);
                }
            }
            int code = worker.waitFor();
            check();
            if (code != 0) {
                throw new IOException(output.length() == 0 ? "Archive operation failed." : output.toString());
            }
            return output.toString();
        } finally {
            try {
                close(worker.getOutputStream());
                reapWorker(worker);
            } finally {
                interrupt = null;
            }
        }
    }

    private static void remove(File file) throws IOException {
        File[] children = file.listFiles();
        if (children != null) {
            for (File child : children) remove(child);
        }
        Files.deleteIfExists(file.toPath());
    }

}
