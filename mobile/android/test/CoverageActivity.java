package dev.seven.prototype;

import android.app.Instrumentation.ActivityResult;
import android.content.Intent;
import android.os.Handler;
import android.os.Looper;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.TextView;
import java.util.ArrayDeque;

/** Replaces only the system picker result; the actual activity, views and work queue run unchanged. */
public final class CoverageActivity extends MainActivity {
    enum Picker {
        FILES(Intent.ACTION_OPEN_DOCUMENT), SOURCE(Intent.ACTION_OPEN_DOCUMENT_TREE), DESTINATION(Intent.ACTION_OPEN_DOCUMENT_TREE);
        final String action;
        Picker(String action) { this.action = action; }
        boolean matches(Intent intent) {
            if (!action.equals(intent.getAction())) return false;
            if (this == FILES) return intent.getBooleanExtra(Intent.EXTRA_ALLOW_MULTIPLE, false);
            return this != DESTINATION || (intent.getFlags() & Intent.FLAG_GRANT_WRITE_URI_PERMISSION) != 0;
        }
    }

    private final ArrayDeque<PickerReply> replies = new ArrayDeque<>();

    void enqueue(Picker picker, ActivityResult result) { replies.add(new PickerReply(picker, result)); }

    @Override public void startActivityForResult(Intent intent, int requestCode) {
        PickerReply reply = replies.removeFirst();
        if (!reply.picker.matches(intent)) throw new AssertionError("Unexpected picker: " + intent);
        new Handler(Looper.getMainLooper()).post(() -> onActivityResult(requestCode, reply.result.getResultCode(), reply.result.getResultData()));
    }

    private ViewGroup panel() { return (ViewGroup) ((ViewGroup) findViewById(android.R.id.content)).getChildAt(0); }

    Button button(String label) {
        ViewGroup panel = panel();
        for (int i = 0; i < panel.getChildCount(); i++) {
            if (panel.getChildAt(i) instanceof Button) {
                Button button = (Button) panel.getChildAt(i);
                if (label.contentEquals(button.getText())) return button;
            }
        }
        throw new AssertionError("Missing button " + label);
    }

    String status() {
        ViewGroup panel = panel();
        ViewGroup scroll = (ViewGroup) panel.getChildAt(panel.getChildCount() - 1);
        return ((TextView) scroll.getChildAt(0)).getText().toString();
    }

    private static final class PickerReply {
        final Picker picker;
        final ActivityResult result;
        PickerReply(Picker picker, ActivityResult result) { this.picker = picker; this.result = result; }
    }
}
