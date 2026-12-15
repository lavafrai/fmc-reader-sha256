use jni::JNIEnv;
use jni::objects::JObject;
use jni::sys::{jbyteArray, jint};

#[unsafe(no_mangle)]
pub extern "system" fn Java_ru_lavafrai_reader_NativeBridge_invoke(
    env: JNIEnv,
    _this: JObject,
    op: jint,
    bytes: jbyteArray,
) -> jbyteArray {
    let result = env
        .convert_byte_array(bytes)
        .map_err(|_| "Cannot read bridge input")
        .and_then(|input| super::invoke(op, &input))
        .and_then(|output| {
            env.byte_array_from_slice(&output)
                .map_err(|_| "Cannot create bridge result")
        });
    result.unwrap_or_else(|message| {
        if !env.exception_check().unwrap_or(true) {
            let _ = env.throw_new("java/lang/IllegalArgumentException", message);
        }
        std::ptr::null_mut()
    })
}
