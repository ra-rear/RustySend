//! LocalSend for Windows - native WebView2 shell around the Rust LocalSend core.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;

use std::borrow::Cow;
use std::sync::Arc;

use serde_json::json;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};
use wry::http::{header::CONTENT_TYPE, Request, Response};
use wry::{Rect, WebContext, WebView, WebViewBuilder};

use bridge::{Bridge, Eval, UserEvent};
use localsend_core::set_event_sink;

const APP_TITLE: &str = "RustySend";

fn asset_response(request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let path = request.uri().path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let (body, mime): (&'static str, &'static str) = match path {
        "index.html" => (include_str!("../ui/index.html"), "text/html; charset=utf-8"),
        "app.css" => (include_str!("../ui/app.css"), "text/css; charset=utf-8"),
        "app.js" => (include_str!("../ui/app.js"), "text/javascript; charset=utf-8"),
        "browser.js" => (include_str!("../ui/browser.js"), "text/javascript; charset=utf-8"),
        "bridge.js" => (include_str!("../ui/bridge.js"), "text/javascript; charset=utf-8"),
        _ => ("Not found", "text/plain; charset=utf-8"),
    };
    let status = if matches!(path, "index.html" | "app.css" | "app.js" | "browser.js" | "bridge.js") {
        200
    } else {
        404
    };
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, mime)
        .body(Cow::Borrowed(body.as_bytes()))
        .unwrap()
}

struct App {
    window: Option<Window>,
    webview: Option<WebView>,
    bridge: Arc<Bridge>,
    proxy: EventLoopProxy<UserEvent>,
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title(APP_TITLE)
            .with_inner_size(LogicalSize::new(460.0, 900.0))
            .with_min_inner_size(LogicalSize::new(380.0, 640.0));
        let window = event_loop.create_window(attributes).unwrap();

        let init_script = format!(
            "window.__BRIDGE_INIT__ = {};",
            serde_json::to_string(&json!({
                "settings": self.bridge.settings_json(),
                "coreInfo": self.bridge.core_info_json(),
                "receivedFiles": self.bridge.received_files_json(),
                "devices": self.bridge.devices_json(),
            }))
            .unwrap()
        );

        let eval: Eval = {
            let proxy = self.proxy.clone();
            Arc::new(move |js: String| {
                let _ = proxy.send_event(UserEvent::Eval(js));
            })
        };

        let ipc_bridge = self.bridge.clone();
        let ipc_eval = eval.clone();
        let drop_eval = eval.clone();
        // Keep WebView2's profile (cookies, localStorage) in %APPDATA% so the
        // app also works when installed in a read-only directory.
        let mut web_context = WebContext::new(Some(self.bridge.data_dir.join("WebView2")));
        let webview = WebViewBuilder::new_with_web_context(&mut web_context)
            .with_initialization_script(init_script)
            .with_custom_protocol("localsend".into(), move |_webview_id, request| {
                asset_response(&request)
            })
            .with_ipc_handler(move |request: Request<String>| {
                ipc_bridge.handle_ipc(request.body(), ipc_eval.clone());
            })
            .with_drag_drop_handler(move |event| {
                if let wry::DragDropEvent::Drop { paths, .. } = event {
                    let items: Vec<serde_json::Value> = paths
                        .iter()
                        .filter(|p| p.is_file())
                        .map(|p| {
                            json!({
                                "path": p.to_string_lossy(),
                                "name": p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into()),
                                "size": std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                                "mime": mime_guess::from_path(p).first_or_octet_stream().to_string(),
                            })
                        })
                        .collect();
                    if !items.is_empty() {
                        drop_eval(format!(
                            "window.onFilesPicked && window.onFilesPicked({})",
                            serde_json::to_string(&items).unwrap()
                        ));
                    }
                }
                false
            })
            .with_url("localsend://localhost")
            .build_as_child(&window)
            .unwrap();

        self.window = Some(window);
        self.webview = Some(webview);
        eprintln!("[app] webview ready");
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        let UserEvent::Eval(js) = event;
        if let Some(webview) = &self.webview {
            let _ = webview.evaluate_script(&js);
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::Resized(size) => {
                if let (Some(window), Some(webview)) = (&self.window, &self.webview) {
                    let logical = size.to_logical::<u32>(window.scale_factor());
                    let _ = webview.set_bounds(Rect {
                        position: LogicalPosition::new(0, 0).into(),
                        size: LogicalSize::new(logical.width, logical.height).into(),
                    });
                }
            }
            WindowEvent::CloseRequested => event_loop.exit(),
            _ => {}
        }
    }
}

/// Holds an exclusive lock for the lifetime of the process so a second
/// instance does not fight over ports or the WebView2 profile.
fn acquire_single_instance() -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = bridge::app_data_dir();
    let _ = std::fs::create_dir_all(&dir);
    std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .share_mode(0)
        .open(dir.join("app.lock"))
        .ok()
}

fn main() -> wry::Result<()> {
    let _instance_lock = match acquire_single_instance() {
        Some(lock) => lock,
        None => {
            rfd::MessageDialog::new()
                .set_title(APP_TITLE)
                .set_description("RustySend is already running.")
                .set_level(rfd::MessageLevel::Info)
                .show();
            return Ok(());
        }
    };

    let bridge = Bridge::new();

    let event_loop = EventLoop::<UserEvent>::with_user_event().build().unwrap();
    let proxy = event_loop.create_proxy();

    // Forward every core event to the web UI.
    let sink_proxy = proxy.clone();
    set_event_sink(Arc::new(move |line: String| {
        let _ = sink_proxy.send_event(UserEvent::Eval(format!(
            "window.LS && window.LS.event({});",
            line
        )));
    }));

    // Start HTTP server + discovery before the UI loads.
    bridge.start();
    eprintln!("[app] core started");

    let mut app = App {
        window: None,
        webview: None,
        bridge,
        proxy,
    };
    event_loop.run_app(&mut app).unwrap();
    Ok(())
}
