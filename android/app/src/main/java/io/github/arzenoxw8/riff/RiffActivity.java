package io.github.arzenoxw8.riff;

import android.os.Build;
import android.os.Bundle;
import android.os.Process;
import android.view.WindowInsets;

import dev.gpui.mobile.GpuiActivity;

public class RiffActivity extends GpuiActivity {
    private int keyboard = -1;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        PlaybackService.screen = getClass();
        getWindow().getDecorView().setOnApplyWindowInsetsListener((view, insets) -> {
            int height = Build.VERSION.SDK_INT >= 30
                ? insets.getInsets(WindowInsets.Type.ime()).bottom
                : insets.getSystemWindowInsetBottom() - insets.getStableInsetBottom();
            if (height != keyboard) {
                keyboard = height;
                PlaybackService.tell(PlaybackService.KEYBOARD, Math.round(height / getResources().getDisplayMetrics().density));
            }
            return view.onApplyWindowInsets(insets);
        });
    }

    @Override
    public void onBackPressed() {
        moveTaskToBack(true);
    }

    @Override
    protected void onStop() {
        super.onStop();
        PlaybackService.tell(PlaybackService.HIDDEN, 0);
    }

    @Override
    protected void onDestroy() {
        PlaybackService.finish(this);
        super.onDestroy();
        Process.killProcess(Process.myPid());
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] names, int[] results) {
        super.onRequestPermissionsResult(code, names, results);
        if (code == PhoneMusic.REQUEST) {
            PlaybackService.tell(PlaybackService.MUSIC_ALLOWED, PhoneMusic.allowed(this) ? 1 : 0);
        }
    }
}
