package io.github.arzenoxw8.riff;

import android.app.Activity;
import android.app.ActivityManager;
import android.content.ContentValues;
import android.content.Context;
import android.net.Uri;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Environment;
import android.os.Process;
import android.provider.MediaStore;

import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsControllerCompat;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.OutputStream;

public final class PhoneTools {
    private static WifiManager.MulticastLock lock;

    private PhoneTools() {}

    public static int device(Activity activity) {
        if (!(activity instanceof TvActivity)) {
            return 0;
        }
        ActivityManager manager = (ActivityManager) activity.getSystemService(Context.ACTIVITY_SERVICE);
        ActivityManager.MemoryInfo memory = new ActivityManager.MemoryInfo();
        manager.getMemoryInfo(memory);
        boolean weak = manager.isLowRamDevice() || memory.totalMem < 2600L * 1024 * 1024 || !Process.is64Bit();
        return weak ? 3 : 1;
    }

    public static String save(Activity activity, String name, byte[] bytes) {
        try {
            if (Build.VERSION.SDK_INT < 29) {
                File dir = activity.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS);
                try (OutputStream out = new FileOutputStream(new File(dir, name))) {
                    out.write(bytes);
                }
                return "";
            }
            ContentValues about = new ContentValues();
            about.put(MediaStore.Downloads.DISPLAY_NAME, name);
            about.put(MediaStore.Downloads.MIME_TYPE, "application/octet-stream");
            Uri place = activity.getContentResolver().insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, about);
            if (place == null) {
                return "the Download folder refused the file";
            }
            try (OutputStream out = activity.getContentResolver().openOutputStream(place)) {
                if (out == null) {
                    return "the Download folder refused the file";
                }
                out.write(bytes);
            }
            return "";
        } catch (IOException | RuntimeException problem) {
            return String.valueOf(problem.getMessage());
        }
    }

    public static void bright(Activity activity, boolean on) {
        activity.runOnUiThread(() -> {
            WindowInsetsControllerCompat bars = WindowCompat.getInsetsController(activity.getWindow(), activity.getWindow().getDecorView());
            bars.setAppearanceLightStatusBars(on);
            bars.setAppearanceLightNavigationBars(on);
        });
    }

    public static synchronized void hear(Activity activity, boolean on) {
        if (lock == null) {
            WifiManager wifi = (WifiManager) activity.getApplicationContext().getSystemService(Context.WIFI_SERVICE);
            lock = wifi.createMulticastLock("riff");
            lock.setReferenceCounted(false);
        }
        if (on) {
            lock.acquire();
        } else if (lock.isHeld()) {
            lock.release();
        }
    }
}
