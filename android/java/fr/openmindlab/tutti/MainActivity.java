package fr.openmindlab.tutti;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.media.AudioManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.view.WindowManager;
import android.webkit.JavascriptInterface;
import android.webkit.PermissionRequest;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;

/**
 * The whole app is one screen: a WebView showing the console page that the
 * native engine serves on 127.0.0.1. The audio never goes through the WebView.
 */
public class MainActivity extends Activity {
    /** Why the native engine could not be loaded, shown on screen instead of a silent crash. */
    private static String loadError;

    static {
        try {
            System.loadLibrary("tutti_android");
        } catch (Throwable e) {
            loadError = String.valueOf(e);
        }
    }

    /** Starts the engine once per process; returns the console page's address. */
    private static native String startEngine();

    private static final int ASK_MICROPHONE = 1;
    private static final int PICK_TRACK = 2;
    private static final int ASK_CAMERA = 3;
    private static final int ASK_NOTIFY = 4;

    private WebView web;
    private ValueCallback<Uri[]> trackPick;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        setVolumeControlStream(AudioManager.STREAM_MUSIC);
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO}, ASK_MICROPHONE);
        }

        web = new WebView(this);
        web.setBackgroundColor(0xFF0E0C0A);
        web.setOverScrollMode(WebView.OVER_SCROLL_NEVER);
        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);   // the page keeps the musician's settings
        settings.setTextZoom(100);
        web.setWebViewClient(new WebViewClient());
        web.setWebChromeClient(new WebChromeClient() {
            // "Caméra": the page may use the camera once Android has granted it to the app.
            @Override
            public void onPermissionRequest(final PermissionRequest request) {
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        boolean wantsCamera = false;
                        for (String r : request.getResources()) {
                            wantsCamera |= PermissionRequest.RESOURCE_VIDEO_CAPTURE.equals(r);
                        }
                        if (!wantsCamera) {
                            request.deny();
                        } else if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
                            request.grant(new String[] {PermissionRequest.RESOURCE_VIDEO_CAPTURE});
                        } else {
                            // Ask Android; the musician taps "Caméra" again once it is allowed.
                            request.deny();
                            requestPermissions(new String[] {Manifest.permission.CAMERA}, ASK_CAMERA);
                        }
                    }
                });
            }

            // "Charger un morceau": let the musician pick an audio file.
            @Override
            public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> callback, FileChooserParams params) {
                if (trackPick != null) {
                    trackPick.onReceiveValue(null);
                }
                trackPick = callback;
                Intent pick = new Intent(Intent.ACTION_GET_CONTENT);
                pick.addCategory(Intent.CATEGORY_OPENABLE);
                pick.setType("audio/*");
                try {
                    startActivityForResult(pick, PICK_TRACK);
                } catch (Exception e) {
                    trackPick = null;
                    return false;
                }
                return true;
            }
        });
        web.addJavascriptInterface(new Host(), "TuttiHost");
        setContentView(web);
        open(getIntent());
    }

    /** Loads the console, with the room of an invitation link if there is one. */
    private void open(Intent intent) {
        String base = null;
        String why = loadError;
        if (why == null) {
            try {
                base = startEngine();
            } catch (Throwable e) {
                why = String.valueOf(e);
            }
        }
        if (base == null || base.isEmpty()) {
            web.loadData("<body style='background:#0e0c0a;color:#ece3d3;font:18px sans-serif;padding:24px'>"
                    + "Tutti could not start its audio engine.<br><br><small style='color:#9c8f7c;word-break:break-all'>"
                    + android.text.TextUtils.htmlEncode(why == null ? "local server" : why)
                    + "<br>" + android.os.Build.MODEL + " · Android " + android.os.Build.VERSION.RELEASE
                    + " · " + android.os.Build.SUPPORTED_ABIS[0] + "</small></body>", "text/html", "utf-8");
            return;
        }
        Uri link = intent == null ? null : intent.getData();
        if (link != null && "tutti".equals(link.getScheme())) {
            String server = link.getQueryParameter("server");
            String room = link.getQueryParameter("room");
            if (server != null && room != null) {
                base += "&server=" + Uri.encode(server) + "&room=" + Uri.encode(room);
                // A protected room: its secret, or the door to knock at.
                for (String extra : new String[] {"key", "door"}) {
                    String value = link.getQueryParameter(extra);
                    if (value != null) {
                        base += "&" + extra + "=" + Uri.encode(value);
                    }
                }
            }
        }
        web.loadUrl(base);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (intent != null && intent.getData() != null) {
            open(intent);
        }
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == PICK_TRACK && trackPick != null) {
            Uri file = (result == RESULT_OK && data != null) ? data.getData() : null;
            trackPick.onReceiveValue(file == null ? null : new Uri[] {file});
            trackPick = null;
        }
    }

    /** The back key hides the app instead of cutting the rehearsal. */
    @Override
    public void onBackPressed() {
        moveTaskToBack(true);
    }

    @Override
    protected void onDestroy() {
        SessionService.set(this, false);
        super.onDestroy();
    }

    /** What the console page may ask of the phone. */
    private final class Host {
        /** A rehearsal starts or ends: keep the app and the Wi-Fi awake meanwhile. */
        @JavascriptInterface
        public void session(final boolean on) {
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    if (on && Build.VERSION.SDK_INT >= 33
                            && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                        requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, ASK_NOTIFY);
                    }
                    SessionService.set(MainActivity.this, on);
                }
            });
        }

        /** Opens the file of a new version in the phone's browser: Android asks before installing it. */
        @JavascriptInterface
        public void open(final String link) {
            if (link == null || !link.startsWith("https://github.com/benasterisk/tutti/releases/")) return;
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    try {
                        startActivity(new Intent(Intent.ACTION_VIEW, android.net.Uri.parse(link)));
                    } catch (Exception e) { /* no browser */ }
                }
            });
        }

        /** Opens Android's share sheet with an invitation. */
        @JavascriptInterface
        public void share(final String text) {
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    Intent send = new Intent(Intent.ACTION_SEND);
                    send.setType("text/plain");
                    send.putExtra(Intent.EXTRA_TEXT, text);
                    startActivity(Intent.createChooser(send, "Inviter"));
                }
            });
        }
    }
}
