package dev.seven.prototype;

import android.net.Uri;
import java.io.BufferedReader;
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
    enum Operation { BROWSE, EXTRACT, COMPRESS }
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
    private volatile InputStream input;
    private volatile Process process;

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

    String process(List<DocumentStore.InputDocument> input, Operation op, Uri destination)
            throws Exception {
        File work = Files.createTempDirectory(cache.toPath(), "cratezip-job-").toFile();
        try {
            File source = new File(work, "input");
            Files.createDirectory(source.toPath());
            List<String> staged = new ArrayList<>();
            long remaining = INPUT_LIMIT;
            for (DocumentStore.InputDocument document : input) {
                check();
                File file = new File(source, document.name);
                try (InputStream in = documents.open(document.uri);
                     OutputStream out = Files.newOutputStream(file.toPath(),
                         java.nio.file.StandardOpenOption.CREATE_NEW,
                         java.nio.file.StandardOpenOption.WRITE)) {
                    this.input = in;
                    remaining = MobileStreams.copy(in, out, remaining, () -> cancelled);
                } finally {
                    this.input = null;
                }
                staged.add(file.getAbsolutePath());
            }
            if (op == Operation.BROWSE) return run(Arrays.asList("list", staged.get(0)));
            File output;
            if (op == Operation.COMPRESS) {
                output = new File(work, "Archive.zip");
                staged.add(0, output.getAbsolutePath());
                staged.add(0, "create");
                run(staged);
            } else {
                output = new File(work, "Extracted");
                run(Arrays.asList("mobile-extract", staged.get(0), output.getAbsolutePath()));
            }
            return "Saved " + documents.export(this, destination, output) + ".";
        } finally {
            remove(work);
        }
    }

    private String run(List<String> arguments) throws Exception {
        check();
        List<String> command = new ArrayList<>();
        command.add(executable);
        command.addAll(arguments);
        Process worker = new ProcessBuilder(command).redirectErrorStream(true).start();
        process = worker;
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
                worker.destroyForcibly().waitFor();
            } finally {
                process = null;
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
