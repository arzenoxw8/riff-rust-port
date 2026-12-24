package io.github.arzenoxw8.riff;

import android.Manifest;
import android.app.Activity;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.os.Build;
import android.provider.MediaStore;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

public final class PhoneMusic {
    static final int REQUEST = 71;

    private PhoneMusic() {}

    private static String permission() {
        return Build.VERSION.SDK_INT >= 33 ? Manifest.permission.READ_MEDIA_AUDIO : Manifest.permission.READ_EXTERNAL_STORAGE;
    }

    static boolean allowed(Activity activity) {
        return activity.checkSelfPermission(permission()) == PackageManager.PERMISSION_GRANTED;
    }

    public static boolean ask(Activity activity) {
        if (allowed(activity)) {
            return true;
        }
        activity.runOnUiThread(() -> activity.requestPermissions(new String[] {permission()}, REQUEST));
        return false;
    }

    public static String list(Activity activity) throws JSONException {
        JSONArray songs = new JSONArray();
        if (!allowed(activity)) {
            return songs.toString();
        }
        String[] columns = {
            MediaStore.Audio.Media._ID, MediaStore.Audio.Media.TITLE, MediaStore.Audio.Media.ARTIST,
            MediaStore.Audio.Media.ALBUM, MediaStore.Audio.Media.DURATION, MediaStore.Audio.Media.DATA
        };
        String wanted = MediaStore.Audio.Media.IS_MUSIC + " != 0";
        String order = MediaStore.Audio.Media.TITLE + " COLLATE NOCASE";
        try (Cursor row = activity.getContentResolver().query(MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, columns, wanted, null, order)) {
            while (row != null && row.moveToNext()) {
                String path = row.getString(5);
                if (path == null) {
                    continue;
                }
                String artist = row.getString(2);
                songs.put(new JSONObject()
                    .put("id", "phone-" + row.getLong(0))
                    .put("title", row.getString(1))
                    .put("artist", artist == null || artist.equals(MediaStore.UNKNOWN_STRING) ? "Unknown artist" : artist)
                    .put("album", row.getString(3))
                    .put("duration", row.getLong(4) / 1000.0)
                    .put("path", path)
                    .put("platform", "local"));
            }
        }
        return songs.toString();
    }
}
