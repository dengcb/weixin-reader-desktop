//! 切站过场：**壳层 eval 注入内容层**，与站点页面逻辑隔离。
//!
//! 提交瞬间由壳层 `eval` 调页面的 `__ATREADER_VEIL__.show()` 铺遮罩，紧接着
//! `win.navigate()`——时机完全由壳层决定，页面没有唤起/收起它的命令。遮罩活在
//! 网页内容层，原生标题栏、红绿灯与窗口圆角天然画在它上面（独立窗口做不到：
//! 跨窗口永远压在 chrome 之上，会盖出方角矩形并挡住系统按钮）。
//!
//! 收口只有事件路径，无计时器：导航成功则旧上下文连同遮罩一起销毁，新文档
//! documentStart 的就绪层接力到首绘；导航失败（macOS 上 wry 不发 Finished）
//! 由 `WKWebView.loading` 的 KVO 落定钩子调 hide 撤掉。

use tauri::{AppHandle, Manager, Runtime};

/// 页面侧挂点（inject.ts 在协议守卫前挂载，本地页同样可用）。
const HIDE_JS: &str = "window.__ATREADER_VEIL__ && window.__ATREADER_VEIL__.hide();";
/// 过场节点 id（与 core/site_switch_loading.ts 的 OVERLAY_ID 一致）。
const VEIL_CONTENT_SELECTOR: &str = "#atreader-site-switch-loading main";

/// 导航前废掉旧页「把我们留下」的能力：站点（多看受限书页）会自我跳转取消
/// 我们刚发起的导航。JS 层能覆盖的导航原语全部废掉——事件捕获拦截、清掉已
/// 武装定时器并禁止再武装、停 rAF 循环、废 history 导航与 window.open。
/// 原函数存起来，失败露出旧页时由 REARM_JS 原样恢复。
pub(crate) const DISARM_JS: &str = "(function(){\
if(window.__ATREADER_DISARMED__)return;window.__ATREADER_DISARMED__=true;\
var w=window,h=history;\
w.__ATREADER_ORIG__={st:w.setTimeout,si:w.setInterval,raf:w.requestAnimationFrame,caf:w.cancelAnimationFrame,hp:h.pushState,hr:h.replaceState,hb:h.back,hf:h.forward,hg:h.go,wo:w.open};\
var stop=function(e){e.stopImmediatePropagation();};w.__ATREADER_DISARM_STOP__=stop;\
['pagehide','beforeunload','unload','visibilitychange','blur','freeze','popstate','hashchange'].forEach(function(t){\
w.addEventListener(t,stop,true);document.addEventListener(t,stop,true);});\
var max=w.setTimeout(function(){},0);\
for(var i=0;i<=max;i++){w.clearTimeout(i);w.clearInterval(i);}\
w.setTimeout=w.setInterval=function(){return 0;};\
w.requestAnimationFrame=function(){return 0;};w.cancelAnimationFrame=function(){};\
h.pushState=h.replaceState=function(){};h.back=h.forward=h.go=function(){};\
w.open=function(){return null;};})();";
/// 恢复被废的原语与监听（不碰过场节点：提交收起时过场还要留到导航销毁）。
/// 以 disarm 标记为门禁——新文档从未 disarm，不会误伤它。
pub(crate) const REARM_JS: &str = "(function(){var s=window.__ATREADER_DISARM_STOP__;if(!s)return;\
['pagehide','beforeunload','unload','visibilitychange','blur','freeze','popstate','hashchange'].forEach(function(t){\
window.removeEventListener(t,s,true);document.removeEventListener(t,s,true);});\
var o=window.__ATREADER_ORIG__;if(o){window.setTimeout=o.st;window.setInterval=o.si;\
window.requestAnimationFrame=o.raf;window.cancelAnimationFrame=o.caf;\
history.pushState=o.hp;history.replaceState=o.hr;history.back=o.hb;history.forward=o.hf;history.go=o.hg;window.open=o.wo;}\
window.__ATREADER_DISARMED__=false;})();";
/// 失败露出旧页时清掉过场残留（含滚动条锁定）。
const CLEAN_VEIL_JS: &str = "(function(){\
var n=document.getElementById('atreader-site-switch-loading');if(n)n.remove();\
var sb=document.getElementById('atreader-site-switch-loading-scrollbar-style');if(sb)sb.remove();})();";

/// 指定站点的缩放。过场内容要按它的倒数反向抵消，恒按 100% 呈现。
/// 页面自己测不到倍率：WKWebView 的 `outerWidth` 恒为 0，`devicePixelRatio`
/// 也不含 pageZoom（实测 duokan 1.75 时 innerWidth 864 而 dpr 仍为 2）。
fn site_zoom<R: Runtime>(app: &AppHandle<R>, site_id: &str) -> f64 {
    let settings = crate::settings::read_settings(app)
        .unwrap_or_else(|_| crate::settings::default_settings());
    settings["sites"]
        .get(site_id)
        .and_then(|site| site.get("zoom"))
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(1.0)
}

/// 过场内容的反向缩放。**预铺必须用旧站点的倍率**：调用方要在改写
/// lastSiteId 之前取好，否则旧页面会按目标站的缩放被错误抵消。
pub fn scale_for_site<R: Runtime>(app: &AppHandle<R>, site_id: &str) -> f64 {
    1.0 / site_zoom(app, site_id).max(0.1)
}

/// 提交瞬间铺过场：eval 与随后的 navigate 走同一消息通道，先到先执行。
pub fn show<R: Runtime>(app: &AppHandle<R>, content_scale: f64) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let js = format!(
        "window.__ATREADER_VEIL__ && window.__ATREADER_VEIL__.show({content_scale});"
    );
    match win.eval(&js) {
        Ok(()) => log::info!(target: "bookstore", "过场已铺（内容层）scale={content_scale}"),
        Err(error) => log::warn!("[SiteSwitchMask] 过场注入失败：{error}"),
    }
    // 铺好过场紧接着 disarm：与 navigate 同一消息通道，先于导航执行。
    let _ = win.eval(DISARM_JS);
}

/// 劫持页刚提交时的权威重断：重铺过场（用户全程只见过场）+ disarm 劫持页，
/// 使其无法再发起竞争导航取消接下来的重发。
/// 倍率必须按 **webview 当前实际缩放**（apply_site_zoom 已在导航前设成目标站）
/// 抵消，而不是劫持页归属站的设置值——否则劫持页按目标缩放渲染、却被按归属站
/// 缩放抵消，过场会整体缩小（实测 57%）。
pub fn reassert<R: Runtime>(app: &AppHandle<R>) {
    let settings = crate::settings::read_settings(app)
        .unwrap_or_else(|_| crate::settings::default_settings());
    let site_id = settings["global"]["lastSiteId"]
        .as_str()
        .unwrap_or("local");
    let content_scale = scale_for_site(app, site_id);
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let js = format!(
        "window.__ATREADER_VEIL__ && window.__ATREADER_VEIL__.show({content_scale});"
    );
    let _ = win.eval(&js);
    let _ = win.eval(DISARM_JS);
}

/// 新文档起始时下发缩放抵消并揭示过场内容：既写全局（就绪层随后挂载时读），
/// 也直接校正已挂载的节点——两种时序都覆盖。倍率为 1 也必须跑：就绪层在
/// 倍率未到位前不画内容，靠这次 eval 揭示。
pub fn compensate_veil_zoom<R: Runtime>(app: &AppHandle<R>) {
    let settings = crate::settings::read_settings(app)
        .unwrap_or_else(|_| crate::settings::default_settings());
    let site_id = settings["global"]["lastSiteId"]
        .as_str()
        .unwrap_or("local");
    let scale = scale_for_site(app, site_id);
    log::info!(target: "bookstore", "过场倍率下发 site={site_id} scale={scale}");
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let js = format!(
        "window.__ATREADER_VEIL_SCALE__={scale};\
         (function(){{var m=document.querySelector('{VEIL_CONTENT_SELECTOR}');\
         if(m){{m.style.zoom='{scale}';m.style.visibility='';}}}})();"
    );
    let _ = win.eval(&js);
}

/// 撤掉持久过场（导航失败/URL 非法）。只作用于带持久标记的预铺层，
/// 新文档的就绪层不受影响。
pub fn hide<R: Runtime>(app: &AppHandle<R>) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.eval(HIDE_JS);
    }
}

/// 失败/放弃后露出旧页：撤过场 + 恢复被 disarm 废掉的原语与监听。
pub fn reveal_old_page<R: Runtime>(app: &AppHandle<R>) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.eval(HIDE_JS);
        let _ = win.eval(REARM_JS);
        let _ = win.eval(CLEAN_VEIL_JS);
    }
}

/// macOS：wry 只在 `did_finish_navigation` 发 `Finished`，导航失败（断网/DNS/TLS）
/// 既不 Started 也不 Finished——预铺的过场会永远盖住旧页面。`WKWebView.loading`
/// 是公开 KVO 键，成功与失败都会落到 false，据此事件驱动收口（无计时器）。落定时
/// 再走一次切站权威校验：失败/被取消的目标按既有逻辑重发或放弃，不残留污染后续导航。
/// Windows 的 WebView2 `NavigationCompleted` 不论成败都发 Finished，无需此钩子。
#[cfg(target_os = "macos")]
static OBSERVER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(target_os = "macos")]
static OBSERVED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(target_os = "macos")]
pub fn install_load_settled_hook<R: Runtime>(app: &AppHandle<R>) {
    use objc::declare::ClassDecl;
    use objc::runtime::{Object, Sel};
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::c_void;
    use std::sync::OnceLock;

    type Id = *mut Object;
    static ON_SETTLED: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

    extern "C" fn observe(
        _this: &Object,
        _cmd: Sel,
        _key: Id,
        object: Id,
        _change: Id,
        _context: *mut c_void,
    ) {
        if object.is_null() {
            return;
        }
        let loading: bool = unsafe { msg_send![object, isLoading] };
        if loading {
            return;
        }
        if let Some(callback) = ON_SETTLED.get() {
            callback();
        }
    }

    let Some(main) = app.get_webview_window("main") else {
        return;
    };
    let app_handle = app.clone();
    let _ = ON_SETTLED.set(Box::new(move || {
        // 仍在切站博弈中：保持 disarm 与过场，别把劫持页放活；
        // 无切站意图的落定才是真失败/空闲，恢复旧页。
        if crate::menu::site_switch_pending() {
            hide(&app_handle);
        } else {
            reveal_old_page(&app_handle);
        }
        if let Some(main) = app_handle.get_webview_window("main") {
            if let Ok(url) = main.url() {
                crate::menu::on_main_page_started(&app_handle, &url);
            }
        }
    }));

    let Some(wk) = crate::menu::window_wkwebview(&main) else {
        log::warn!("[SiteSwitchMask] 未找到 WKWebView，导航失败收口钩子未安装");
        return;
    };
    unsafe {
        let Some(mut decl) = ClassDecl::new("AtreaderLoadSettledObserver", class!(NSObject)) else {
            return;
        };
        decl.add_method(
            sel!(observeValueForKeyPath:ofObject:change:context:),
            observe as extern "C" fn(&Object, Sel, Id, Id, Id, *mut c_void),
        );
        let cls = decl.register();
        // observer 与主窗同生命周期，故意持有不释放；主窗关闭前必须摘除注册，
        // 否则 WKWebView 释放时会因「仍有 KVO 观察者」抛异常。
        let observer: Id = msg_send![cls, new];
        let key: Id = msg_send![class!(NSString), stringWithUTF8String: b"loading\0".as_ptr()];
        let _: () = msg_send![
            wk,
            addObserver: observer
            forKeyPath: key
            options: 0usize
            context: std::ptr::null_mut::<c_void>()
        ];
        OBSERVER.store(observer as usize, std::sync::atomic::Ordering::SeqCst);
        OBSERVED.store(wk as usize, std::sync::atomic::Ordering::SeqCst);
    }
    log::info!("[SiteSwitchMask] 导航落定钩子已安装（loading KVO）");
}

/// 主窗关闭前摘除 KVO 注册（必须在 WKWebView 释放之前调用）。
#[cfg(target_os = "macos")]
pub fn remove_load_settled_hook() {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    type Id = *mut Object;
    let observer = OBSERVER.swap(0, std::sync::atomic::Ordering::SeqCst) as Id;
    let observed = OBSERVED.swap(0, std::sync::atomic::Ordering::SeqCst) as Id;
    if observer.is_null() || observed.is_null() {
        return;
    }
    unsafe {
        let key: Id = msg_send![class!(NSString), stringWithUTF8String: b"loading\0".as_ptr()];
        let _: () = msg_send![observed, removeObserver: observer forKeyPath: key];
        let _: () = msg_send![observer, release];
    }
}