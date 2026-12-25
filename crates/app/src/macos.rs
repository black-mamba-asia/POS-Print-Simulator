//! macOS: opening an app that already runs (Finder or Dock) does not start a
//! second process, it sends a "reopen" event. winit ignores it, so a window
//! hidden to the tray would stay hidden. This adds the missing handler.

use std::ffi::c_char;
use std::sync::OnceLock;

use objc2::runtime::{AnyObject, Bool, Imp, Sel};
use objc2::{class, ffi, msg_send, sel};

type Callback = Box<dyn Fn() + Send + Sync>;
static ON_REOPEN: OnceLock<Callback> = OnceLock::new();

extern "C-unwind" fn should_handle_reopen(_this: &AnyObject, _cmd: Sel, _app: *mut AnyObject, _visible: Bool) -> Bool {
    if let Some(f) = ON_REOPEN.get() {
        f();
    }
    Bool::YES
}

/// Calls `f` when the user opens the running app again. Main thread only,
/// once the event loop has installed its application delegate.
pub fn on_reopen(f: impl Fn() + Send + Sync + 'static) {
    let _ = ON_REOPEN.set(Box::new(f));
    // BOOL is `bool` on arm64 and `signed char` on x86_64.
    let types: &std::ffi::CStr = if cfg!(target_arch = "aarch64") { c"B@:@B" } else { c"c@:@c" };
    // SAFETY: the function matches the selector's signature and type encoding,
    // and this runs on the main thread while the delegate is alive.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        let Some(obj) = delegate.as_ref() else {
            log::warn!("no application delegate; reopening from the Dock will not show the window");
            return;
        };
        let imp: Imp = std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject, Bool) -> Bool, Imp>(should_handle_reopen);
        let class = std::ptr::from_ref(obj.class()).cast_mut();
        let _ = ffi::class_addMethod(class, sel!(applicationShouldHandleReopen:hasVisibleWindows:), imp, types.as_ptr() as *const c_char);
    }
}
