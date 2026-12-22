package dev.seven.prototype;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.function.BooleanSupplier;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

final class MobileStreams {
    // A numbered part has at least three ASCII digits, with a nonzero value.
    private static final Pattern NUMBERED = Pattern.compile("(?s)(.+)\\.(?=[0-9]{3,}\\z)0*[1-9][0-9]*");

    private final byte[] buffer = new byte[64 * 1024];
    private final BooleanSupplier cancelled;
    MobileStreams(BooleanSupplier cancelled) { this.cancelled = cancelled; }

    static String volumeStem(String name) {
        if (name == null) return null;
        Matcher part = NUMBERED.matcher(name);
        return part.matches() ? part.group(1) : null;
    }

    static boolean volumeMember(String stem, String name) {
        return stem != null && stem.equals(volumeStem(name));
    }

    long copy(InputStream input, OutputStream output, long remaining) throws IOException {
        while (!cancelled.getAsBoolean()) {
            int count = input.read(buffer);
            if (count < 0) return remaining;
            if (count > remaining) throw new IOException("The selected files exceed the storage limit.");
            output.write(buffer, 0, count);
            remaining -= count;
        }
        throw new IOException("Cancelled.");
    }
}
