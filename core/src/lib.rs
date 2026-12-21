pub mod api;
pub mod client;
pub mod discovery;
pub mod http;
pub mod state;
pub mod tls;
pub mod util;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::state::{state, AppState, Config};

/// Starts the LocalSend core (HTTP server + discovery). Safe to call once.
pub fn start_core(config: Config) -> Arc<AppState> {
    let st = state();
    let config = config;
    tls::init(&config.save_dir, &config.data_dir);
    st.set_config(config.clone());
    *st.self_fingerprint.lock().unwrap() = config.fingerprint.clone();
    let _ = std::fs::create_dir_all(&config.save_dir);
    if st.running.swap(true, Ordering::SeqCst) {
        return st;
    }
    api::start_server(st.clone());
    api::start_link_server(st.clone());
    discovery::start(st.clone());
    st
}

pub fn stop_core() {
    let st = state();
    st.running.store(false, Ordering::SeqCst);
}

pub fn set_event_sink(f: Arc<dyn Fn(String) + Send + Sync>) {
    *state().event_sink.lock().unwrap() = Some(f);
}

// ---------------------------------------------------------------------------
// JNI bridge
// ---------------------------------------------------------------------------

#[cfg(target_os = "android")]
mod jni_bridge {
    use super::*;
    use jni::objects::{GlobalRef, JClass, JString, JValue};
    use jni::sys::jstring;
    use jni::{JNIEnv, JavaVM};
    use serde_json::json;
    use std::sync::OnceLock;

    struct Bridge {
        vm: JavaVM,
        class: GlobalRef,
    }

    static BRIDGE: OnceLock<Bridge> = OnceLock::new();

    fn java_event(line: String) {
        let Some(bridge) = BRIDGE.get() else { return };
        if let Ok(mut env) = bridge.vm.attach_current_thread() {
            if let Ok(s) = env.new_string(&line) {
                let raw = bridge.class.as_obj().as_raw();
                let class = unsafe { JClass::from_raw(raw) };
                let _ = env.call_static_method(
                    class,
                    "onEvent",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&s)],
                );
            }
        }
    }

    fn install_bridge(env: &mut JNIEnv, class: &JClass) {
        if BRIDGE.get().is_some() {
            return;
        }
        if let (Ok(vm), Ok(global)) = (env.get_java_vm(), env.new_global_ref(class)) {
            let _ = BRIDGE.set(Bridge { vm, class: global });
            set_event_sink(Arc::new(java_event));
        }
    }

    fn parse_config(raw: String) -> Option<Config> {
        serde_json::from_str::<Config>(&raw).ok()
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeStart(
        mut env: JNIEnv,
        class: JClass,
        cfg: JString,
    ) {
        install_bridge(&mut env, &class);
        let raw: String = env.get_string(&cfg).map(|s| s.into()).unwrap_or_default();
        if let Some(config) = parse_config(raw) {
            start_core(config);
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeSetConfig(
        mut env: JNIEnv,
        _class: JClass,
        cfg: JString,
    ) {
        let raw: String = env.get_string(&cfg).map(|s| s.into()).unwrap_or_default();
        if let Some(config) = parse_config(raw) {
            crate::state::state().set_config(config);
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeStop(
        _env: JNIEnv,
        _class: JClass,
    ) {
        stop_core();
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeAnnounce(
        _env: JNIEnv,
        _class: JClass,
    ) {
        discovery::announce(&crate::state::state());
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeScan(
        _env: JNIEnv,
        _class: JClass,
    ) {
        discovery::scan_lan(crate::state::state());
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeAccept(
        mut env: JNIEnv,
        _class: JClass,
        session_id: JString,
    ) {
        let id: String = env.get_string(&session_id).map(|s| s.into()).unwrap_or_default();
        api::accept_session(&crate::state::state(), &id);
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeDecline(
        mut env: JNIEnv,
        _class: JClass,
        session_id: JString,
    ) {
        let id: String = env.get_string(&session_id).map(|s| s.into()).unwrap_or_default();
        api::decline_session(&crate::state::state(), &id);
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeSend(
        mut env: JNIEnv,
        _class: JClass,
        target: JString,
        files: JString,
        pin: JString,
        text: JString,
    ) -> jstring {
        let target: String = env.get_string(&target).map(|s| s.into()).unwrap_or_default();
        let files_raw: String = env.get_string(&files).map(|s| s.into()).unwrap_or_default();
        let pin: String = env.get_string(&pin).map(|s| s.into()).unwrap_or_default();
        let text: String = env.get_string(&text).map(|s| s.into()).unwrap_or_default();
        let files: Vec<client::LocalFile> = serde_json::from_str(&files_raw).unwrap_or_default();
        let job = client::send(
            crate::state::state(),
            &target,
            files,
            if pin.is_empty() { None } else { Some(pin) },
            if text.is_empty() { None } else { Some(text) },
        );
        env.new_string(job).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeInfo(
        env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let info = crate::state::state().self_info();
        let out = serde_json::to_string(&info).unwrap_or_default();
        env.new_string(out).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeCancelSend(
        mut env: JNIEnv,
        _class: JClass,
        job: JString,
    ) {
        let job: String = env.get_string(&job).map(|s| s.into()).unwrap_or_default();
        client::cancel_send(&crate::state::state(), &job);
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeDevices(
        mut env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let devices = crate::state::state().devices.lock().unwrap().values().map(|d| json!({
            "alias": d.info.alias,
            "fingerprint": d.info.fingerprint,
            "deviceModel": d.info.device_model,
            "deviceType": d.info.device_type,
            "ip": d.ip,
            "port": d.info.port,
            "protocol": d.info.protocol,
        })).collect::<Vec<_>>();
        let out = json!(devices).to_string();
        env.new_string(out).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }
}

#[cfg(target_os = "android")]
mod share_bridge {
    use super::*;
    use jni::objects::{JClass, JString};
    use jni::sys::jstring;
    use jni::JNIEnv;

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeStartShare(
        mut env: JNIEnv,
        _class: JClass,
        files: JString,
    ) -> jstring {
        let raw: String = env.get_string(&files).map(|s| s.into()).unwrap_or_default();
        let values: Vec<serde_json::Value> = serde_json::from_str(&raw).unwrap_or_default();
        let shared: Vec<state::SharedFile> = values
            .iter()
            .filter_map(|v| {
                let path = v.get("path")?.as_str()?.to_string();
                let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("file").to_string();
                let mime = v.get("mime").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let size = v.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
                Some(state::SharedFile {
                    id: util::random_hex(6),
                    path,
                    file_name: name,
                    file_type: mime,
                    size,
                })
            })
            .collect();
        let pin = state::state().config().pin;
        let out = api::start_share(&state::state(), shared, pin).to_string();
        env.new_string(out)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeStopShare(
        _env: JNIEnv,
        _class: JClass,
    ) {
        api::stop_share(&state::state());
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeShareStatus(
        env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let out = api::share_status(&state::state()).to_string();
        env.new_string(out)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeReceiveLink(
        mut env: JNIEnv,
        _class: JClass,
        url: JString,
        pin: JString,
    ) {
        let url: String = env.get_string(&url).map(|s| s.into()).unwrap_or_default();
        let pin: String = env.get_string(&pin).map(|s| s.into()).unwrap_or_default();
        client::receive_link(
            state::state(),
            url,
            if pin.is_empty() { None } else { Some(pin) },
        );
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeStartBrowserReceive(
        mut env: JNIEnv,
        _class: JClass,
        pin: JString,
        auto: jni::sys::jboolean,
    ) -> jstring {
        let pin: String = env.get_string(&pin).map(|s| s.into()).unwrap_or_default();
        let out = api::start_browser_receive(&state::state(), pin, auto != 0).to_string();
        env.new_string(out)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeUpdateBrowserReceive(
        mut env: JNIEnv,
        _class: JClass,
        pin: JString,
        auto: jni::sys::jboolean,
    ) -> jstring {
        let pin: String = env.get_string(&pin).map(|s| s.into()).unwrap_or_default();
        let out = api::update_browser_receive(&state::state(), pin, auto != 0).to_string();
        env.new_string(out)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeStopBrowserReceive(
        _env: JNIEnv,
        _class: JClass,
    ) {
        api::stop_browser_receive(&state::state());
    }

    #[no_mangle]
    pub extern "system" fn Java_com_rustysend_Core_nativeBrowserReceiveStatus(
        env: JNIEnv,
        _class: JClass,
    ) -> jstring {
        let out = api::browser_receive_status(&state::state()).to_string();
        env.new_string(out)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }
}
