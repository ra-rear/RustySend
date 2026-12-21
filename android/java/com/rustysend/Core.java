package com.rustysend;

/** Thin JNI facade over the Rust LocalSend core. */
public final class Core {
    static {
        System.loadLibrary("localsend_core");
    }

    private Core() {}

    public static void start(String configJson) {
        nativeStart(configJson);
    }

    public static void setConfig(String configJson) {
        nativeSetConfig(configJson);
    }

    public static void stop() {
        nativeStop();
    }

    public static void announce() {
        nativeAnnounce();
    }

    public static void scan() {
        nativeScan();
    }

    public static void accept(String sessionId) {
        nativeAccept(sessionId);
    }

    public static void decline(String sessionId) {
        nativeDecline(sessionId);
    }

    public static String send(String target, String filesJson, String pin, String text) {
        return nativeSend(target, filesJson, pin, text);
    }

    public static void cancelSend(String jobId) {
        nativeCancelSend(jobId);
    }

    public static String devices() {
        return nativeDevices();
    }

    public static String info() {
        return nativeInfo();
    }

    public static String startShare(String filesJson) {
        return nativeStartShare(filesJson);
    }

    public static void stopShare() {
        nativeStopShare();
    }

    public static String shareStatus() {
        return nativeShareStatus();
    }

    public static void receiveLink(String url, String pin) {
        nativeReceiveLink(url, pin);
    }

    public static String startBrowserReceive(String pin, boolean autoAccept) {
        return nativeStartBrowserReceive(pin, autoAccept);
    }

    public static String updateBrowserReceive(String pin, boolean autoAccept) {
        return nativeUpdateBrowserReceive(pin, autoAccept);
    }

    public static void stopBrowserReceive() {
        nativeStopBrowserReceive();
    }

    public static String browserReceiveStatus() {
        return nativeBrowserReceiveStatus();
    }

    /** Invoked from the Rust core on a native thread. */
    public static void onEvent(String json) {
        MainActivity.dispatchEvent(json);
    }

    private static native void nativeStart(String config);

    private static native void nativeSetConfig(String config);

    private static native void nativeStop();

    private static native void nativeAnnounce();

    private static native void nativeScan();

    private static native void nativeAccept(String sessionId);

    private static native void nativeDecline(String sessionId);

    private static native String nativeSend(String target, String filesJson, String pin, String text);

    private static native void nativeCancelSend(String jobId);

    private static native String nativeDevices();

    private static native String nativeInfo();

    private static native String nativeStartShare(String filesJson);

    private static native void nativeStopShare();

    private static native String nativeShareStatus();

    private static native void nativeReceiveLink(String url, String pin);

    private static native String nativeStartBrowserReceive(String pin, boolean autoAccept);

    private static native String nativeUpdateBrowserReceive(String pin, boolean autoAccept);

    private static native void nativeStopBrowserReceive();

    private static native String nativeBrowserReceiveStatus();
}
