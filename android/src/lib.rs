//! The native half of the Android app: the engine and the console page's
//! local server, started once per process from `MainActivity`.

use jni::objects::JClass;
use jni::sys::jstring;
use jni::JNIEnv;
use std::sync::OnceLock;

static URL: OnceLock<String> = OnceLock::new();

/// Returns the address of the console page ("" if the local server could not start).
#[no_mangle]
pub extern "system" fn Java_fr_openmindlab_tutti_MainActivity_startEngine<'l>(env: JNIEnv<'l>, _class: JClass<'l>) -> jstring {
    let url = URL.get_or_init(|| tutti_ui::start(4811, "android").map(|ui| ui.url()).unwrap_or_default());
    env.new_string(url).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}
