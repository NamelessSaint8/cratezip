package dev.seven.prototype;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.ContentProvider;
import android.content.ContentValues;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicBoolean;

public final class StreamProbe extends Instrumentation {
    private static final Uri URI = Uri.parse("content://dev.seven.streamprobe/fixture");
    private static final byte[] PAYLOAD = {1, 2, 3, 4, 5, 6, 7};

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle results = new Bundle();
        try {
            checkProviderStream();
            checkArchiveEngine();
            results.putString("stream", "Android provider pipe has unknown length; bounded copy and cancellation passed.");
            results.putString("archive", "Native Android ZIP create, multipart browse and extraction, payload and missing-part cleanup passed.");
            finish(Activity.RESULT_OK, results);
        } catch (Exception failure) {
            results.putString("stream", failure.toString());
            finish(Activity.RESULT_CANCELED, results);
        }
    }

    private void checkProviderStream() throws IOException {
        android.content.ContentResolver provider = getTargetContext().getContentResolver();
        try (ParcelFileDescriptor descriptor = provider.openFileDescriptor(URI, "r")) {
            require(descriptor != null && descriptor.getStatSize() < 0, "Expected a non-seekable provider pipe.");
        }
        ByteArrayOutputStream copied = new ByteArrayOutputStream();
        try (InputStream stream = provider.openInputStream(URI)) {
            require(MobileStreams.copy(stream, copied, PAYLOAD.length, () -> false) == 0,
                "Exact size did not consume the budget.");
        }
        require(Arrays.equals(copied.toByteArray(), PAYLOAD), "Wrong provider payload.");
        try (InputStream stream = provider.openInputStream(URI)) {
            expectMessage(() -> MobileStreams.copy(stream, new ByteArrayOutputStream(), 3, () -> false),
                "storage limit");
        }
        AtomicBoolean cancelled = new AtomicBoolean();
        ByteArrayOutputStream stopAfterWrite = new ByteArrayOutputStream() {
            @Override public synchronized void write(byte[] bytes, int start, int size) {
                super.write(bytes, start, size);
                cancelled.set(true);
            }
        };
        try (InputStream stream = provider.openInputStream(URI)) {
            expectMessage(() -> MobileStreams.copy(stream, stopAfterWrite, PAYLOAD.length, cancelled::get),
                "Cancelled");
        }
    }

    private void checkArchiveEngine() throws Exception {
        File root = Files.createTempDirectory(getTargetContext().getCacheDir().toPath(), "mobile-engine-").toFile();
        try {
            File input = new File(root, "expected.bin");
            Files.write(input.toPath(), PAYLOAD);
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
            require(Arrays.equals(Files.readAllBytes(new File(output, input.getName()).toPath()), PAYLOAD), "Native extraction changed the payload.");
            Files.delete(second.toPath());
            File rejected = new File(root, "rejected");
            require(run(1, "mobile-extract", third.getAbsolutePath(), rejected.getAbsolutePath())
                .contains("Missing volume 002"), "Expected the missing middle volume error.");
            require(!rejected.exists(), "A rejected archive left output.");
        } finally {
            remove(root);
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
            MobileStreams.copy(output, receipt, 128 * 1024, () -> false);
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

    private static void require(boolean passed, String message) throws IOException {
        if (!passed) throw new IOException(message);
    }

    private static void expectMessage(Check test, String message) throws IOException {
        try {
            test.run();
        } catch (IOException failure) {
            require(failure.getMessage().contains(message), failure.toString());
            return;
        }
        throw new IOException("Expected a failure mentioning " + message);
    }

    private interface Check { void run() throws IOException; }

    public static final class PipeProvider extends ContentProvider {
        @Override public boolean onCreate() { return true; }
        @Override public String getType(Uri uri) { return "application/octet-stream"; }
        @Override public Cursor query(Uri uri, String[] fields, String filter, String[] args, String sorting) { return null; }
        @Override public Uri insert(Uri uri, ContentValues values) { throw new UnsupportedOperationException(); }
        @Override public int delete(Uri uri, String filter, String[] args) { throw new UnsupportedOperationException(); }
        @Override public int update(Uri uri, ContentValues values, String filter, String[] args) { throw new UnsupportedOperationException(); }

        @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
            if (!URI.equals(uri) || !"r".equals(mode)) throw new FileNotFoundException(uri.toString());
            try {
                ParcelFileDescriptor[] pipe = ParcelFileDescriptor.createPipe();
                new Thread(() -> {
                    try (OutputStream out = new ParcelFileDescriptor.AutoCloseOutputStream(pipe[1])) {
                        out.write(PAYLOAD);
                    } catch (IOException closedByReader) {
                        // The instrumented client can close the read end at any time.
                    }
                }, "cratezip-fixture-pipe").start();
                return pipe[0];
            } catch (IOException failure) {
                throw new FileNotFoundException(failure.toString());
            }
        }
    }
}
