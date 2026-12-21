package com.rustysend;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentValues;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.database.Cursor;
import android.graphics.Color;
import android.net.Uri;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.Handler;
import android.os.Looper;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import android.view.View;
import android.webkit.JavascriptInterface;
import android.webkit.WebChromeClient;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Enumeration;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public class MainActivity extends Activity {
    private static final int REQ_PICK = 1001;
    private static MainActivity instance;
    private static final Handler UI = new Handler(Looper.getMainLooper());
    private static final ArrayDeque<String> PENDING_EVENTS = new ArrayDeque<>();

    private WebView web;
    private boolean pageReady;
    private SharedPreferences prefs;
    private WifiManager.MulticastLock multicastLock;
    private ExecutorService io;
    private final ArrayList<JSONObject> pendingShares = new ArrayList<>();

    // ------------------------------------------------------------------ lifecycle

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        instance = this;
        prefs = getSharedPreferences("settings", MODE_PRIVATE);
        io = Executors.newSingleThreadExecutor();

        web = new WebView(this);
        web.setBackgroundColor(Color.TRANSPARENT);
        setContentView(web);

        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setAllowFileAccess(true);
        s.setCacheMode(WebSettings.LOAD_NO_CACHE);

        web.addJavascriptInterface(new Bridge(), "Android");
        web.setWebChromeClient(new WebChromeClient());
        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String url) {
                pageReady = true;
                flushEvents();
                flushShares();
            }
        });
        web.loadUrl("file:///android_asset/www/index.html");

        acquireMulticastLock();
        startCore();
        startTransferService();
        applyBars(prefs.getString("theme", "system"));
        handleIntent(getIntent());
    }

    private void startTransferService() {
        try {
            Intent svc = new Intent(this, TransferService.class);
            if (Build.VERSION.SDK_INT >= 26) {
                startForegroundService(svc);
            } else {
                startService(svc);
            }
        } catch (Throwable ignored) {
        }
        if (Build.VERSION.SDK_INT >= 33
                && checkSelfPermission("android.permission.POST_NOTIFICATIONS") != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, 2001);
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleIntent(intent);
    }

    @Override
    protected void onDestroy() {
        if (multicastLock != null && multicastLock.isHeld()) {
            multicastLock.release();
        }
        if (io != null) {
            io.shutdown();
        }
        if (web != null) {
            web.destroy();
            web = null;
        }
        instance = null;
        super.onDestroy();
    }

    @Override
    public void onBackPressed() {
        if (web != null && pageReady) {
            web.evaluateJavascript("window.handleBack ? window.handleBack() : false", value -> {
                if (!"true".equals(value)) {
                    finish();
                }
            });
        } else {
            finish();
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != REQ_PICK || resultCode != RESULT_OK || data == null) {
            return;
        }
        ArrayList<Uri> uris = new ArrayList<>();
        ClipData clip = data.getClipData();
        if (clip != null) {
            for (int i = 0; i < clip.getItemCount(); i++) {
                uris.add(clip.getItemAt(i).getUri());
            }
        } else if (data.getData() != null) {
            uris.add(data.getData());
        }
        io.execute(() -> {
            JSONArray out = new JSONArray();
            for (Uri uri : uris) {
                JSONObject f = copyToCache(uri);
                if (f != null) {
                    out.put(f);
                }
            }
            UI.post(() -> js("window.onFilesPicked && window.onFilesPicked(" + out + ")"));
        });
    }

    // ------------------------------------------------------------------ events

    public static void dispatchEvent(String json) {
        UI.post(() -> {
            MainActivity a = instance;
            if (a != null) {
                a.deliverEvent(json);
            }
        });
    }

    private void deliverEvent(String json) {
        if (web != null && pageReady) {
            js("window.LS && window.LS.event(" + json + ")");
        } else {
            synchronized (PENDING_EVENTS) {
                PENDING_EVENTS.add(json);
            }
        }
    }

    private void flushEvents() {
        synchronized (PENDING_EVENTS) {
            while (!PENDING_EVENTS.isEmpty()) {
                String ev = PENDING_EVENTS.poll();
                if (ev != null) {
                    js("window.LS && window.LS.event(" + ev + ")");
                }
            }
        }
    }

    private void js(String code) {
        if (web != null) {
            web.evaluateJavascript(code, null);
        }
    }

    // ------------------------------------------------------------------ core

    private String fingerprint() {
        String fp = prefs.getString("fingerprint", "");
        if (fp.isEmpty()) {
            fp = UUID.randomUUID().toString();
            prefs.edit().putString("fingerprint", fp).apply();
        }
        return fp;
    }

    private File saveDir() {
        File dir = new File(getExternalFilesDir(null), "received");
        if (!dir.exists()) {
            dir.mkdirs();
        }
        return dir;
    }

    private String buildConfig() {
        JSONObject cfg = new JSONObject();
        try {
            cfg.put("alias", prefs.getString("alias", defaultAlias()));
            cfg.put("port", prefs.getInt("port", 53317));
            cfg.put("fingerprint", fingerprint());
            cfg.put("deviceModel", Build.MODEL);
            cfg.put("deviceType", "mobile");
            boolean pinOn = prefs.getBoolean("pinEnabled", false);
            cfg.put("pin", pinOn ? prefs.getString("pin", "") : "");
            cfg.put("saveDir", saveDir().getAbsolutePath());
            cfg.put("quickSave", prefs.getBoolean("quickSave", false));
            cfg.put("encryption", prefs.getBoolean("encryption", true));
        } catch (Exception ignored) {
        }
        return cfg.toString();
    }

    private String defaultAlias() {
        String model = Build.MODEL == null ? "Android" : Build.MODEL;
        return model;
    }

    private void startCore() {
        try {
            Core.start(buildConfig());
        } catch (Throwable t) {
            toast("Core failed: " + t.getMessage());
        }
    }

    // ------------------------------------------------------------------ wifi / bars

    private void acquireMulticastLock() {
        try {
            WifiManager wm = (WifiManager) getApplicationContext().getSystemService(WIFI_SERVICE);
            if (wm != null) {
                multicastLock = wm.createMulticastLock("localsend-lite");
                multicastLock.setReferenceCounted(true);
                multicastLock.acquire();
            }
        } catch (Throwable ignored) {
        }
    }

    private boolean isDark(String theme) {
        if ("dark".equals(theme) || "amoled".equals(theme)) return true;
        if ("light".equals(theme)) return false;
        int mode = getResources().getConfiguration().uiMode & android.content.res.Configuration.UI_MODE_NIGHT_MASK;
        return mode == android.content.res.Configuration.UI_MODE_NIGHT_YES;
    }

    private void applyBars(String theme) {
        runOnUiThread(() -> {
            boolean dark = isDark(theme);
            String hex;
            if ("amoled".equals(theme)) {
                hex = "#000000";
            } else {
                hex = dark ? "#0E1512" : "#F6FAF8";
            }
            int color = Color.parseColor(hex);
            getWindow().setStatusBarColor(color);
            getWindow().setNavigationBarColor(color);
            int flags = View.SYSTEM_UI_FLAG_LAYOUT_STABLE;
            if (!dark) {
                flags |= View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
                if (Build.VERSION.SDK_INT >= 26) {
                    flags |= View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
                }
            }
            getWindow().getDecorView().setSystemUiVisibility(flags);
        });
    }

    private String localIp() {
        try {
            Enumeration<NetworkInterface> ifaces = NetworkInterface.getNetworkInterfaces();
            String fallback = null;
            while (ifaces != null && ifaces.hasMoreElements()) {
                NetworkInterface ni = ifaces.nextElement();
                if (!ni.isUp() || ni.isLoopback()) continue;
                String name = ni.getName() == null ? "" : ni.getName().toLowerCase();
                boolean wifi = name.startsWith("wlan") || name.startsWith("ap") || name.contains("wifi");
                Enumeration<InetAddress> addrs = ni.getInetAddresses();
                while (addrs.hasMoreElements()) {
                    InetAddress a = addrs.nextElement();
                    if (a instanceof Inet4Address && !a.isLoopbackAddress()) {
                        if (wifi) return a.getHostAddress();
                        if (fallback == null) fallback = a.getHostAddress();
                    }
                }
            }
            if (fallback != null) return fallback;
        } catch (Throwable ignored) {
        }
        return "0.0.0.0";
    }

    // ------------------------------------------------------------------ intents / files

    private void handleIntent(Intent intent) {
        if (intent == null) return;
        String action = intent.getAction();
        if (!Intent.ACTION_SEND.equals(action) && !Intent.ACTION_SEND_MULTIPLE.equals(action)) {
            return;
        }
        ArrayList<Uri> uris = new ArrayList<>();
        if (intent.getClipData() != null) {
            for (int i = 0; i < intent.getClipData().getItemCount(); i++) {
                uris.add(intent.getClipData().getItemAt(i).getUri());
            }
        } else if (intent.getParcelableExtra(Intent.EXTRA_STREAM) instanceof Uri) {
            uris.add(intent.getParcelableExtra(Intent.EXTRA_STREAM));
        }
        if (uris.isEmpty()) return;
        io.execute(() -> {
            JSONArray out = new JSONArray();
            for (Uri uri : uris) {
                JSONObject f = copyToCache(uri);
                if (f != null) out.put(f);
            }
            UI.post(() -> {
                if (pageReady) {
                    js("window.onShareFiles && window.onShareFiles(" + out + ")");
                } else {
                    for (int i = 0; i < out.length(); i++) {
                        pendingShares.add(out.optJSONObject(i));
                    }
                }
            });
        });
    }

    private void flushShares() {
        if (pendingShares.isEmpty()) return;
        JSONArray arr = new JSONArray();
        for (JSONObject o : pendingShares) arr.put(o);
        pendingShares.clear();
        js("window.onShareFiles && window.onShareFiles(" + arr + ")");
    }

    private String queryName(Uri uri) {
        String name = null;
        try (Cursor c = getContentResolver().query(uri, null, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                int idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (idx >= 0) name = c.getString(idx);
            }
        } catch (Exception ignored) {
        }
        if (name == null) {
            name = uri.getLastPathSegment();
        }
        return name == null ? "file" : name;
    }

    private JSONObject copyToCache(Uri uri) {
        try {
            String name = queryName(uri).replace('/', '_').replace('\\', '_');
            File dir = new File(getCacheDir(), "picked");
            if (!dir.exists()) dir.mkdirs();
            File out = new File(dir, name);
            int n = 1;
            while (out.exists()) {
                out = new File(dir, n + "_" + name);
                n++;
            }
            try (InputStream in = getContentResolver().openInputStream(uri);
                 OutputStream os = new FileOutputStream(out)) {
                if (in == null) return null;
                byte[] buf = new byte[64 * 1024];
                int r;
                while ((r = in.read(buf)) > 0) {
                    os.write(buf, 0, r);
                }
            }
            String mime = getContentResolver().getType(uri);
            JSONObject o = new JSONObject();
            o.put("name", name);
            o.put("path", out.getAbsolutePath());
            o.put("size", out.length());
            o.put("mime", mime == null ? "application/octet-stream" : mime);
            return o;
        } catch (Exception e) {
            return null;
        }
    }

    private String mimeFor(String name) {
        String lower = name.toLowerCase();
        int dot = lower.lastIndexOf('.');
        String ext = dot >= 0 ? lower.substring(dot + 1) : "";
        String mime = android.webkit.MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext);
        return mime == null ? "application/octet-stream" : mime;
    }

    private void toast(String msg) {
        runOnUiThread(() -> Toast.makeText(this, msg, Toast.LENGTH_SHORT).show());
    }

    // ------------------------------------------------------------------ settings

    private JSONObject settingsJson() {
        JSONObject o = new JSONObject();
        try {
            o.put("alias", prefs.getString("alias", defaultAlias()));
            o.put("port", prefs.getInt("port", 53317));
            o.put("pinEnabled", prefs.getBoolean("pinEnabled", false));
            o.put("pin", prefs.getString("pin", ""));
            o.put("quickSave", prefs.getBoolean("quickSave", false));
            o.put("encryption", prefs.getBoolean("encryption", true));
            o.put("theme", prefs.getString("theme", "system"));
            o.put("version", "1.0.0");
            o.put("deviceModel", Build.MODEL);
            o.put("saveDir", saveDir().getAbsolutePath());
            o.put("ip", localIp());
            o.put("fingerprint", fingerprint());
        } catch (Exception ignored) {
        }
        return o;
    }

    // ------------------------------------------------------------------ bridge

    public class Bridge {
        @JavascriptInterface
        public String getSettings() {
            return settingsJson().toString();
        }

        @JavascriptInterface
        public void applySettings(String json) {
            try {
                JSONObject o = new JSONObject(json);
                prefs.edit()
                        .putString("alias", o.optString("alias", defaultAlias()))
                        .putInt("port", o.optInt("port", 53317))
                        .putBoolean("pinEnabled", o.optBoolean("pinEnabled", false))
                        .putString("pin", o.optString("pin", ""))
                        .putBoolean("quickSave", o.optBoolean("quickSave", false))
                        .putBoolean("encryption", o.optBoolean("encryption", true))
                        .putString("theme", o.optString("theme", "system"))
                        .apply();
                Core.setConfig(buildConfig());
                applyBars(o.optString("theme", "system"));
            } catch (Exception e) {
                toast("Settings error: " + e.getMessage());
            }
        }

        @JavascriptInterface
        public void pickFiles() {
            runOnUiThread(() -> {
                Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                i.addCategory(Intent.CATEGORY_OPENABLE);
                i.setType("*/*");
                i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
                startActivityForResult(i, REQ_PICK);
            });
        }

        @JavascriptInterface
        public void accept(String sessionId) {
            Core.accept(sessionId);
        }

        @JavascriptInterface
        public void decline(String sessionId) {
            Core.decline(sessionId);
        }

        @JavascriptInterface
        public String send(String target, String filesJson, String pin, String text) {
            return Core.send(target, filesJson, pin == null ? "" : pin, text == null ? "" : text);
        }

        @JavascriptInterface
        public void cancelSend(String jobId) {
            Core.cancelSend(jobId);
        }

        @JavascriptInterface
        public String devices() {
            return Core.devices();
        }

        @JavascriptInterface
        public String getCoreInfo() {
            return Core.info();
        }

        @JavascriptInterface
        public String startShare(String filesJson) {
            return Core.startShare(filesJson);
        }

        @JavascriptInterface
        public void stopShare() {
            Core.stopShare();
        }

        @JavascriptInterface
        public String shareStatus() {
            return Core.shareStatus();
        }

        @JavascriptInterface
        public void receiveLink(String url, String pin) {
            Core.receiveLink(url, pin == null ? "" : pin);
        }

        @JavascriptInterface
        public String startBrowserReceive(String pin, boolean autoAccept) {
            return Core.startBrowserReceive(pin == null ? "" : pin, autoAccept);
        }

        @JavascriptInterface
        public String updateBrowserReceive(String pin, boolean autoAccept) {
            return Core.updateBrowserReceive(pin == null ? "" : pin, autoAccept);
        }

        @JavascriptInterface
        public void stopBrowserReceive() {
            Core.stopBrowserReceive();
        }

        @JavascriptInterface
        public String browserReceiveStatus() {
            return Core.browserReceiveStatus();
        }

        @JavascriptInterface
        public void openUrl(String url) {
            runOnUiThread(() -> {
                try {
                    startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
                } catch (Exception ignored) {
                }
            });
        }

        @JavascriptInterface
        public void copyText(String text) {
            runOnUiThread(() -> {
                ClipboardManager cm = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
                if (cm != null) cm.setPrimaryClip(ClipData.newPlainText("RustySend", text));
            });
        }

        @JavascriptInterface
        public void shareText(String text) {
            runOnUiThread(() -> {
                Intent i = new Intent(Intent.ACTION_SEND);
                i.setType("text/plain");
                i.putExtra(Intent.EXTRA_TEXT, text);
                startActivity(Intent.createChooser(i, "Share link"));
            });
        }

        @JavascriptInterface
        public void announce() {
            Core.announce();
        }

        @JavascriptInterface
        public void scan() {
            Core.scan();
        }

        @JavascriptInterface
        public void openFile(String path) {
            runOnUiThread(() -> {
                try {
                    File f = new File(path);
                    Uri uri = SimpleFileProvider.uriFor(f);
                    Intent i = new Intent(Intent.ACTION_VIEW);
                    i.setDataAndType(uri, mimeFor(f.getName()));
                    i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                    startActivity(i);
                } catch (Exception e) {
                    toast("No app can open this file");
                }
            });
        }

        @JavascriptInterface
        public void shareFile(String path) {
            runOnUiThread(() -> {
                try {
                    File f = new File(path);
                    Uri uri = SimpleFileProvider.uriFor(f);
                    Intent i = new Intent(Intent.ACTION_SEND);
                    i.setType(mimeFor(f.getName()));
                    i.putExtra(Intent.EXTRA_STREAM, uri);
                    i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                    List<ResolveInfo> targets = getPackageManager().queryIntentActivities(i, PackageManager.MATCH_DEFAULT_ONLY);
                    if (targets.isEmpty()) {
                        toast("No app can share this file");
                        return;
                    }
                    startActivity(Intent.createChooser(i, "Share file"));
                } catch (Exception e) {
                    toast("Share failed");
                }
            });
        }

        @JavascriptInterface
        public String listReceivedFiles() {
            JSONArray arr = new JSONArray();
            try {
                File dir = saveDir();
                File[] files = dir.listFiles();
                if (files != null) {
                    Arrays.sort(files, (a, b) -> Long.compare(b.lastModified(), a.lastModified()));
                    for (File f : files) {
                        if (!f.isFile()) continue;
                        JSONObject o = new JSONObject();
                        o.put("path", f.getAbsolutePath());
                        o.put("fileName", f.getName());
                        o.put("fileType", mimeFor(f.getName()));
                        o.put("size", f.length());
                        arr.put(o);
                    }
                }
            } catch (Exception ignored) {
            }
            return arr.toString();
        }

        @JavascriptInterface
        public String readTextFile(String path) {
            try {
                File f = new File(path);
                if (f.length() > 2 * 1024 * 1024) return "";
                try (FileInputStream in = new FileInputStream(f)) {
                    byte[] data = new byte[(int) f.length()];
                    int off = 0;
                    while (off < data.length) {
                        int r = in.read(data, off, data.length - off);
                        if (r < 0) break;
                        off += r;
                    }
                    return new String(data, 0, off, "UTF-8");
                }
            } catch (Exception e) {
                return "";
            }
        }

        @JavascriptInterface
        public void saveToDownloads(String path, String name, String mime) {
            io.execute(() -> {
                try {
                    File src = new File(path);
                    if (Build.VERSION.SDK_INT >= 29) {
                        ContentValues v = new ContentValues();
                        v.put(MediaStore.MediaColumns.DISPLAY_NAME, name);
                        v.put(MediaStore.MediaColumns.MIME_TYPE, mime);
                        v.put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/LocalSend");
                        v.put(MediaStore.MediaColumns.IS_PENDING, 1);
                        Uri uri = getContentResolver().insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, v);
                        if (uri == null) throw new RuntimeException("insert failed");
                        try (OutputStream os = getContentResolver().openOutputStream(uri);
                             InputStream in = new FileInputStream(src)) {
                            byte[] buf = new byte[64 * 1024];
                            int r;
                            while ((r = in.read(buf)) > 0) os.write(buf, 0, r);
                        }
                        v.clear();
                        v.put(MediaStore.MediaColumns.IS_PENDING, 0);
                        getContentResolver().update(uri, v, null, null);
                        toast("Saved to Downloads/LocalSend");
                    } else {
                        File dir = new File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "LocalSend");
                        if (!dir.exists()) dir.mkdirs();
                        File dst = new File(dir, name);
                        try (InputStream in = new FileInputStream(src);
                             OutputStream os = new FileOutputStream(dst)) {
                            byte[] buf = new byte[64 * 1024];
                            int r;
                            while ((r = in.read(buf)) > 0) os.write(buf, 0, r);
                        }
                        toast("Saved to Downloads/LocalSend");
                    }
                } catch (Exception e) {
                    toast("Save failed: " + e.getMessage());
                }
            });
        }

        @JavascriptInterface
        public void setBars(String theme) {
            applyBars(theme);
        }

        @JavascriptInterface
        public void toast(String msg) {
            MainActivity.this.toast(msg);
        }
    }
}
