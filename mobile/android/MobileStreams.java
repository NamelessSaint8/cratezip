package dev.seven.prototype;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.function.BooleanSupplier;

final class MobileStreams {
    private MobileStreams() {}

    static String volumeStem(String name) {
        if (name == null) return null;
        int dot = name.lastIndexOf('.');
        if (dot <= 0 || name.length() - dot < 4) return null;
        boolean positive = false;
        for (int i = dot + 1; i < name.length(); i++) {
            char digit = name.charAt(i);
            if (digit < '0' || digit > '9') return null;
            positive |= digit != '0';
        }
        return positive ? name.substring(0, dot) : null;
    }

    static long copy(InputStream input, OutputStream output, long remaining,
                     BooleanSupplier cancelled) throws IOException {
        if (input == null || output == null) throw new IOException("Cannot open document.");
        byte[] buffer = new byte[64 * 1024];
        while (true) {
            if (cancelled.getAsBoolean()) throw new IOException("Cancelled.");
            int count = input.read(buffer);
            if (count < 0) return remaining;
            if (count > remaining) throw new IOException("The selected files exceed the storage limit.");
            output.write(buffer, 0, count);
            remaining -= count;
        }
    }
}
