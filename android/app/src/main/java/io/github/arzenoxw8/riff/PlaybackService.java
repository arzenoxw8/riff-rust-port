package io.github.arzenoxw8.riff;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.drawable.Icon;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.util.Log;

public final class PlaybackService extends Service {
    static final int PAUSE = 0;
    static final int PLAY = 1;
    static final int NEXT = 2;
    static final int PREVIOUS = 3;
    static final int SEEK = 4;
    static final int LIKE = 5;
    static final int HIDDEN = 6;
    static final int MUSIC_ALLOWED = 7;
    static final int KEYBOARD = 8;

    static Class<?> screen = RiffActivity.class;
    private static final String TAG = "RiffPlayback";
    private static final String CHANNEL = "playback";
    private static final String ACTION = "io.github.arzenoxw8.riff.ACTION";
    private static final int NOTE = 1;
    private static final long REST = 10 * 60 * 1000;

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static PlaybackService service;
    private static String title = "";
    private static String artist = "";
    private static long duration;
    private static long position;
    private static boolean playing;
    private static boolean liked;
    private static Bitmap art;

    private MediaSession session;
    private AudioManager audio;
    private AudioFocusRequest focus;
    private PowerManager.WakeLock awake;
    private WifiManager.WifiLock wifi;
    private boolean focused;
    private boolean resumeAfter;
    private boolean front;

    private static native void nativeTell(int what, long value);

    static void tell(int what, long value) {
        try {
            nativeTell(what, value);
        } catch (UnsatisfiedLinkError e) {
            Log.w(TAG, "Riff is not ready yet");
        }
    }

    public static void update(Context context, String newTitle, String newArtist, long newDuration, long newPosition, boolean nowPlaying, boolean isLiked) {
        Context app = context.getApplicationContext();
        MAIN.post(() -> {
            title = newTitle;
            artist = newArtist;
            duration = newDuration;
            position = newPosition;
            playing = nowPlaying;
            liked = isLiked;
            if (service != null) {
                service.show();
            } else if (playing) {
                begin(app);
            }
        });
    }

    public static void setArt(byte[] bytes) {
        Bitmap found = bytes.length == 0 ? null : BitmapFactory.decodeByteArray(bytes, 0, bytes.length);
        MAIN.post(() -> {
            art = found;
            if (service != null) {
                service.show();
            }
        });
    }

    static void finish(Context context) {
        context.stopService(new Intent(context, PlaybackService.class));
    }

    private static void begin(Context context) {
        try {
            context.startForegroundService(new Intent(context, PlaybackService.class));
        } catch (IllegalStateException e) {
            Log.w(TAG, "Playback could not move to the background: " + e.getMessage());
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        service = this;
        audio = getSystemService(AudioManager.class);
        awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "riff:playback");
        awake.setReferenceCounted(false);
        wifi = getApplicationContext().getSystemService(WifiManager.class).createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "riff:playback");
        wifi.setReferenceCounted(false);
        NotificationChannel channel = new NotificationChannel(CHANNEL, "Playback", NotificationManager.IMPORTANCE_LOW);
        channel.setShowBadge(false);
        getSystemService(NotificationManager.class).createNotificationChannel(channel);
        AudioAttributes music = new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build();
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN).setAudioAttributes(music).setOnAudioFocusChangeListener(this::onFocus, MAIN).build();
        session = new MediaSession(this, "Riff");
        session.setCallback(new MediaSession.Callback() {
            @Override
            public void onPlay() {
                tell(PLAY, 0);
            }

            @Override
            public void onPause() {
                resumeAfter = false;
                tell(PAUSE, 0);
            }

            @Override
            public void onStop() {
                tell(PAUSE, 0);
            }

            @Override
            public void onSkipToNext() {
                tell(NEXT, 0);
            }

            @Override
            public void onSkipToPrevious() {
                tell(PREVIOUS, 0);
            }

            @Override
            public void onSeekTo(long at) {
                tell(SEEK, at);
            }

            @Override
            public void onCustomAction(String name, Bundle extras) {
                tell(LIKE, 0);
            }
        }, MAIN);
        session.setSessionActivity(open());
        session.setActive(true);
        IntentFilter unplugged = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(noisy, unplugged, Context.RECEIVER_NOT_EXPORTED);
        } else {
            registerReceiver(noisy, unplugged);
        }
    }

    private final BroadcastReceiver noisy = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            tell(PAUSE, 0);
        }
    };

    @Override
    public int onStartCommand(Intent intent, int flags, int id) {
        if (intent != null && ACTION.equals(intent.getAction())) {
            tell(intent.getIntExtra("what", PAUSE), 0);
        }
        show();
        return START_NOT_STICKY;
    }

    private void onFocus(int change) {
        if (change == AudioManager.AUDIOFOCUS_GAIN) {
            focused = true;
            if (resumeAfter) {
                resumeAfter = false;
                tell(PLAY, 0);
            }
        } else if (change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
            resumeAfter = playing;
            tell(PAUSE, 0);
        } else if (change == AudioManager.AUDIOFOCUS_LOSS) {
            focused = false;
            resumeAfter = false;
            tell(PAUSE, 0);
        }
    }

    private final Runnable rest = () -> {
        front = false;
        stopForeground(STOP_FOREGROUND_DETACH);
    };

    private PendingIntent open() {
        Intent intent = new Intent(this, screen).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP);
        return PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE);
    }

    private Notification.Action button(int icon, String name, int what) {
        Intent intent = new Intent(this, PlaybackService.class).setAction(ACTION).putExtra("what", what);
        PendingIntent press = PendingIntent.getService(this, what + 10, intent, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        return new Notification.Action.Builder(Icon.createWithResource(this, icon), name, press).build();
    }

    private void show() {
        MAIN.removeCallbacks(rest);
        if (playing) {
            if (!focused) {
                focused = audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
                if (!focused) {
                    tell(PAUSE, 0);
                }
            }
            awake.acquire(60 * 60 * 1000L);
            wifi.acquire();
        } else {
            awake.release();
            wifi.release();
        }
        MediaMetadata.Builder about = new MediaMetadata.Builder()
            .putString(MediaMetadata.METADATA_KEY_TITLE, title)
            .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
            .putLong(MediaMetadata.METADATA_KEY_DURATION, duration > 0 ? duration : -1);
        if (art != null) {
            about.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, art);
        }
        session.setMetadata(about.build());
        long can = PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE | PlaybackState.ACTION_PLAY_PAUSE | PlaybackState.ACTION_STOP
            | PlaybackState.ACTION_SKIP_TO_NEXT | PlaybackState.ACTION_SKIP_TO_PREVIOUS | PlaybackState.ACTION_SEEK_TO;
        int heart = liked ? R.drawable.heart_full : R.drawable.heart;
        String like = liked ? "Remove from Liked Songs" : "Like";
        session.setPlaybackState(new PlaybackState.Builder()
            .setActions(can)
            .addCustomAction(like, like, heart)
            .setState(playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED, position, playing ? 1f : 0f)
            .build());
        Notification note = new Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.note)
            .setLargeIcon(art)
            .setContentTitle(title)
            .setContentText(artist)
            .setContentIntent(open())
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setOngoing(playing)
            .setShowWhen(false)
            .addAction(button(R.drawable.previous, "Previous", PREVIOUS))
            .addAction(playing ? button(R.drawable.pause, "Pause", PAUSE) : button(R.drawable.play, "Play", PLAY))
            .addAction(button(R.drawable.next, "Next", NEXT))
            .addAction(button(heart, like, LIKE))
            .setStyle(new Notification.MediaStyle().setMediaSession(session.getSessionToken()).setShowActionsInCompactView(0, 1, 2))
            .build();
        if (playing || !front) {
            try {
                if (Build.VERSION.SDK_INT >= 29) {
                    startForeground(NOTE, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
                } else {
                    startForeground(NOTE, note);
                }
                front = true;
            } catch (IllegalStateException e) {
                Log.w(TAG, "Playback could not stay in front: " + e.getMessage());
            }
        }
        getSystemService(NotificationManager.class).notify(NOTE, note);
        if (!playing) {
            MAIN.postDelayed(rest, REST);
        }
    }

    @Override
    public void onDestroy() {
        MAIN.removeCallbacks(rest);
        unregisterReceiver(noisy);
        audio.abandonAudioFocusRequest(focus);
        session.release();
        awake.release();
        wifi.release();
        stopForeground(STOP_FOREGROUND_REMOVE);
        service = null;
        super.onDestroy();
    }
}
