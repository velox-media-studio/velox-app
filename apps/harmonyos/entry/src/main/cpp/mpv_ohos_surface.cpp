// Native XComponent lifecycle bridge shell for HarmonyOS NEXT.
//
// Captures the OHNativeWindow* created by ArkUI's XComponent(SURFACE) so libmpv
// (`vo=gpu-next`, Vulkan/GLES) can render HDR10 / HLG / Dolby Vision RPU frames
// directly to the surface with OH_COLORSPACE_BT2020_PQ_LIMIT / HLG_LIMIT.

#include <ace/xcomponent/native_interface_xcomponent.h>
#include <native_window/external_window.h>
#include <napi/native_api.h>

namespace velox::ohos {

namespace {

void OnSurfaceCreated(OH_NativeXComponent* /*component*/, void* window) {
    auto* native_window = static_cast<OHNativeWindow*>(window);
    if (native_window == nullptr) {
        return;
    }
    // TODO: Forward `native_window` to velox-player / libmpv (`vo=gpu-next`)
    // and configure HDR color space via OH_NativeWindow_SetColorSpace /
    // OH_NativeWindow_NativeWindowHandleOpt once OHOS libmpv builds land.
}

void OnSurfaceChanged(OH_NativeXComponent* /*component*/, void* /*window*/) {
    // TODO: Notify libmpv of physical surface size changes.
}

void OnSurfaceDestroyed(OH_NativeXComponent* /*component*/, void* /*window*/) {
    // TODO: Detach OHNativeWindow from libmpv before releasing the surface.
}

void DispatchTouchEvent(OH_NativeXComponent* /*component*/, void* /*window*/) {}

OH_NativeXComponent_Callback g_surface_callbacks = {
    .OnSurfaceCreated = OnSurfaceCreated,
    .OnSurfaceChanged = OnSurfaceChanged,
    .OnSurfaceDestroyed = OnSurfaceDestroyed,
    .DispatchTouchEvent = DispatchTouchEvent,
};

napi_value InitModule(napi_env env, napi_value exports) {
    napi_value export_instance = nullptr;
    if (napi_get_named_property(env, exports, OH_NATIVE_XCOMPONENT_OBJ, &export_instance) != napi_ok) {
        return exports;
    }

    OH_NativeXComponent* xcomponent = nullptr;
    if (napi_unwrap(env, export_instance, reinterpret_cast<void**>(&xcomponent)) == napi_ok &&
        xcomponent != nullptr) {
        OH_NativeXComponent_RegisterCallback(xcomponent, &g_surface_callbacks);
    }
    return exports;
}

napi_module g_module = {
    .nm_version = 1,
    .nm_flags = 0,
    .nm_filename = nullptr,
    .nm_register_func = InitModule,
    .nm_modname = "velox_ohos_bridge",
    .nm_priv = nullptr,
    .reserved = {0},
};

} // namespace

} // namespace velox::ohos

extern "C" __attribute__((constructor)) void RegisterVeloxOhosBridgeModule(void) {
    napi_module_register(&velox::ohos::g_module);
}
