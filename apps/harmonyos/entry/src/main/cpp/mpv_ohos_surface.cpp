// Native XComponent + libmpv (`vo=gpu-next`) HDR bridge for HarmonyOS NEXT.
//
// Captures the OHNativeWindow* created by ArkUI's XComponent(SURFACE), loads
// `libmpv.so` dynamically via dlopen/dlsym, binds `wid` to the OHNativeWindow,
// configures `vo=gpu-next` + `gpu-api=vulkan` + `gpu-context=ohos` +
// `target-colorspace-hint=yes` + `hdr-compute-peak=yes` for HDR10 / HLG /
// Dolby Vision RPU reshaping, and switches the native window colorspace via
// OH_NativeWindow_SetColorSpace (BT2020 PQ / HLG / BT709).

#include <ace/xcomponent/native_interface_xcomponent.h>
#include <native_buffer/native_buffer.h>
#include <native_window/external_window.h>
#include <napi/native_api.h>

#include <cstdint>
#include <cstring>
#include <dlfcn.h>
#include <mutex>
#include <string>

namespace velox::ohos {

namespace {

constexpr int kMpvFormatInt64 = 4;

struct MpvHandle;

using FnMpvCreate = MpvHandle* (*)();
using FnMpvInitialize = int (*)(MpvHandle*);
using FnMpvTerminateDestroy = void (*)(MpvHandle*);
using FnMpvSetOptionString = int (*)(MpvHandle*, const char*, const char*);
using FnMpvSetOption = int (*)(MpvHandle*, const char*, int, void*);
using FnMpvSetPropertyString = int (*)(MpvHandle*, const char*, const char*);
using FnMpvGetPropertyString = char* (*)(MpvHandle*, const char*);
using FnMpvCommand = int (*)(MpvHandle*, const char**);
using FnMpvFree = void (*)(void*);

struct MpvApi {
    void* lib = nullptr;
    FnMpvCreate create = nullptr;
    FnMpvInitialize initialize = nullptr;
    FnMpvTerminateDestroy terminate_destroy = nullptr;
    FnMpvSetOptionString set_option_string = nullptr;
    FnMpvSetOption set_option = nullptr;
    FnMpvSetPropertyString set_property_string = nullptr;
    FnMpvGetPropertyString get_property_string = nullptr;
    FnMpvCommand command = nullptr;
    FnMpvFree free_fn = nullptr;

    bool loaded() const {
        return create && initialize && terminate_destroy && set_option_string &&
               set_option && set_property_string && get_property_string &&
               command && free_fn;
    }
};

class MpvOhosBridge {
public:
    static MpvOhosBridge& Instance() {
        static MpvOhosBridge instance;
        return instance;
    }

    void AttachWindow(OHNativeWindow* window) {
        std::lock_guard<std::mutex> lock(mu_);
        if (window == nullptr) {
            return;
        }
        if (window_ != nullptr) {
            OH_NativeWindow_NativeObjectUnreference(window_);
        }
        OH_NativeWindow_NativeObjectReference(window);
        window_ = window;

        ApplyWindowColorSpaceLocked(hdr_mode_);

        if (mpv_ != nullptr && api_.loaded()) {
            auto wid = static_cast<int64_t>(reinterpret_cast<intptr_t>(window_));
            api_.set_option(mpv_, "wid", kMpvFormatInt64, &wid);
            api_.set_property_string(mpv_, "vo", "gpu-next");
        } else {
            EnsureMpvLocked();
        }
    }

    void ResizeWindow(uint64_t width, uint64_t height) {
        std::lock_guard<std::mutex> lock(mu_);
        if (window_ == nullptr || width == 0 || height == 0) {
            return;
        }
        OH_NativeWindow_NativeWindowHandleOpt(
            window_,
            SET_BUFFER_GEOMETRY,
            static_cast<int32_t>(width),
            static_cast<int32_t>(height));
    }

    void DetachWindow() {
        std::lock_guard<std::mutex> lock(mu_);
        if (mpv_ != nullptr && api_.loaded()) {
            api_.set_property_string(mpv_, "vo", "null");
            int64_t zero = 0;
            api_.set_option(mpv_, "wid", kMpvFormatInt64, &zero);
        }
        if (window_ != nullptr) {
            OH_NativeWindow_NativeObjectUnreference(window_);
            window_ = nullptr;
        }
    }

    bool OpenFile(const std::string& path) {
        std::lock_guard<std::mutex> lock(mu_);
        if (path.empty() || !EnsureMpvLocked()) {
            return false;
        }
        const char* args[] = {"loadfile", path.c_str(), "replace", nullptr};
        if (api_.command(mpv_, args) < 0) {
            return false;
        }
        SyncAutoHdrColorSpaceLocked();
        return true;
    }

    bool TogglePause() {
        std::lock_guard<std::mutex> lock(mu_);
        if (mpv_ == nullptr || !api_.loaded()) {
            return false;
        }
        const char* args[] = {"cycle", "pause", nullptr};
        return api_.command(mpv_, args) >= 0;
    }

    bool SeekRelative(double seconds) {
        std::lock_guard<std::mutex> lock(mu_);
        if (mpv_ == nullptr || !api_.loaded()) {
            return false;
        }
        std::string delta = std::to_string(seconds);
        const char* args[] = {"seek", delta.c_str(), "relative", nullptr};
        return api_.command(mpv_, args) >= 0;
    }

    void Stop() {
        std::lock_guard<std::mutex> lock(mu_);
        if (mpv_ != nullptr && api_.loaded()) {
            const char* args[] = {"stop", nullptr};
            api_.command(mpv_, args);
        }
        if (hdr_mode_ == "auto") {
            ApplyWindowColorSpaceLocked("sdr");
        }
    }

    bool SetHdrMode(const std::string& mode) {
        std::lock_guard<std::mutex> lock(mu_);
        hdr_mode_ = mode.empty() ? "auto" : mode;
        if (hdr_mode_ == "auto") {
            SyncAutoHdrColorSpaceLocked();
        } else {
            ApplyWindowColorSpaceLocked(hdr_mode_);
        }
        return true;
    }

    std::string GetHdrStatus() {
        std::lock_guard<std::mutex> lock(mu_);
        if (mpv_ == nullptr || !api_.loaded()) {
            if (window_ != nullptr) {
                return "Surface ready (bundle libmpv.so in libs/arm64-v8a)";
            }
            return "Waiting for XComponent surface";
        }

        if (hdr_mode_ == "auto") {
            SyncAutoHdrColorSpaceLocked();
        }

        std::string dv_profile = GetMpvStringLocked("current-tracks/video/dolby-vision-profile");
        std::string gamma = GetMpvStringLocked("video-params/gamma");
        std::string primaries = GetMpvStringLocked("video-params/primaries");

        if (!dv_profile.empty()) {
            return "Dolby Vision P" + dv_profile + " -> PQ HDR (libplacebo)";
        }
        if (gamma == "pq") {
            return "HDR10 / PQ (" + (primaries.empty() ? "bt.2020" : primaries) + ")";
        }
        if (gamma == "hlg") {
            return "HLG (" + (primaries.empty() ? "bt.2020" : primaries) + ")";
        }
        if (hdr_mode_ == "pq") {
            return "HDR10 / PQ (forced)";
        }
        if (hdr_mode_ == "hlg") {
            return "HLG (forced)";
        }
        return "SDR";
    }

    void Shutdown() {
        std::lock_guard<std::mutex> lock(mu_);
        if (mpv_ != nullptr && api_.loaded()) {
            api_.terminate_destroy(mpv_);
            mpv_ = nullptr;
        }
        if (window_ != nullptr) {
            OH_NativeWindow_NativeObjectUnreference(window_);
            window_ = nullptr;
        }
    }

private:
    bool LoadMpvLibraryLocked() {
        if (api_.loaded()) {
            return true;
        }
        const char* candidates[] = {"libmpv.so", "libmpv.so.2"};
        for (const char* candidate : candidates) {
            void* handle = dlopen(candidate, RTLD_NOW | RTLD_GLOBAL);
            if (handle == nullptr) {
                continue;
            }
            api_.lib = handle;
            api_.create = reinterpret_cast<FnMpvCreate>(dlsym(handle, "mpv_create"));
            api_.initialize = reinterpret_cast<FnMpvInitialize>(dlsym(handle, "mpv_initialize"));
            api_.terminate_destroy = reinterpret_cast<FnMpvTerminateDestroy>(dlsym(handle, "mpv_terminate_destroy"));
            api_.set_option_string = reinterpret_cast<FnMpvSetOptionString>(dlsym(handle, "mpv_set_option_string"));
            api_.set_option = reinterpret_cast<FnMpvSetOption>(dlsym(handle, "mpv_set_option"));
            api_.set_property_string = reinterpret_cast<FnMpvSetPropertyString>(dlsym(handle, "mpv_set_property_string"));
            api_.get_property_string = reinterpret_cast<FnMpvGetPropertyString>(dlsym(handle, "mpv_get_property_string"));
            api_.command = reinterpret_cast<FnMpvCommand>(dlsym(handle, "mpv_command"));
            api_.free_fn = reinterpret_cast<FnMpvFree>(dlsym(handle, "mpv_free"));
            if (api_.loaded()) {
                return true;
            }
        }
        return false;
    }

    bool EnsureMpvLocked() {
        if (mpv_ != nullptr) {
            return true;
        }
        if (!LoadMpvLibraryLocked()) {
            return false;
        }
        mpv_ = api_.create();
        if (mpv_ == nullptr) {
            return false;
        }

        // Match crates/velox-player PlayerPlatform::HarmonyOs HDR/DV defaults.
        api_.set_option_string(mpv_, "vo", "gpu-next");
        api_.set_option_string(mpv_, "gpu-api", "vulkan");
        api_.set_option_string(mpv_, "gpu-context", "ohos");
        api_.set_option_string(mpv_, "hwdec", "auto-safe");
        api_.set_option_string(mpv_, "ao", "ohaudio");
        api_.set_option_string(mpv_, "target-colorspace-hint", "yes");
        // Best-effort mpv 0.40+ option for strict target colorspace negotiation.
        api_.set_option_string(mpv_, "target-colorspace-hint-mode", "target");
        api_.set_option_string(mpv_, "hdr-compute-peak", "yes");
        api_.set_option_string(mpv_, "tone-mapping", "auto");
        api_.set_option_string(mpv_, "keep-open", "yes");
        api_.set_option_string(mpv_, "idle", "yes");

        if (window_ != nullptr) {
            auto wid = static_cast<int64_t>(reinterpret_cast<intptr_t>(window_));
            api_.set_option(mpv_, "wid", kMpvFormatInt64, &wid);
        }

        if (api_.initialize(mpv_) < 0) {
            api_.terminate_destroy(mpv_);
            mpv_ = nullptr;
            return false;
        }
        return true;
    }

    std::string GetMpvStringLocked(const char* property) const {
        if (mpv_ == nullptr || !api_.loaded()) {
            return {};
        }
        char* raw = api_.get_property_string(mpv_, property);
        if (raw == nullptr) {
            return {};
        }
        std::string value(raw);
        api_.free_fn(raw);
        return value;
    }

    void SyncAutoHdrColorSpaceLocked() {
        if (window_ == nullptr) {
            return;
        }
        std::string dv_profile = GetMpvStringLocked("current-tracks/video/dolby-vision-profile");
        std::string gamma = GetMpvStringLocked("video-params/gamma");
        if (!dv_profile.empty() || gamma == "pq") {
            ApplyWindowColorSpaceLocked("pq");
        } else if (gamma == "hlg") {
            ApplyWindowColorSpaceLocked("hlg");
        } else {
            ApplyWindowColorSpaceLocked("sdr");
        }
    }

    void ApplyWindowColorSpaceLocked(const std::string& mode) {
        if (window_ == nullptr) {
            return;
        }
        OH_NativeBuffer_ColorSpace color_space = OH_COLORSPACE_BT709_LIMIT;
        if (mode == "pq" || mode == "hdr10" || mode == "dolby-vision") {
            color_space = OH_COLORSPACE_BT2020_PQ_LIMIT;
        } else if (mode == "hlg") {
            color_space = OH_COLORSPACE_BT2020_HLG_LIMIT;
        }
        OH_NativeWindow_SetColorSpace(window_, color_space);
    }

    std::mutex mu_;
    MpvApi api_;
    MpvHandle* mpv_ = nullptr;
    OHNativeWindow* window_ = nullptr;
    std::string hdr_mode_ = "auto";
};

void OnSurfaceCreated(OH_NativeXComponent* component, void* window) {
    auto* native_window = static_cast<OHNativeWindow*>(window);
    if (native_window == nullptr) {
        return;
    }
    MpvOhosBridge::Instance().AttachWindow(native_window);

    uint64_t width = 0;
    uint64_t height = 0;
    if (component != nullptr &&
        OH_NativeXComponent_GetXComponentSize(component, window, &width, &height) ==
            OH_NATIVEXCOMPONENT_RESULT_SUCCESS) {
        MpvOhosBridge::Instance().ResizeWindow(width, height);
    }
}

void OnSurfaceChanged(OH_NativeXComponent* component, void* window) {
    uint64_t width = 0;
    uint64_t height = 0;
    if (component != nullptr && window != nullptr &&
        OH_NativeXComponent_GetXComponentSize(component, window, &width, &height) ==
            OH_NATIVEXCOMPONENT_RESULT_SUCCESS) {
        MpvOhosBridge::Instance().ResizeWindow(width, height);
    }
}

void OnSurfaceDestroyed(OH_NativeXComponent* /*component*/, void* /*window*/) {
    MpvOhosBridge::Instance().DetachWindow();
}

void DispatchTouchEvent(OH_NativeXComponent* /*component*/, void* /*window*/) {}

OH_NativeXComponent_Callback g_surface_callbacks = {
    .OnSurfaceCreated = OnSurfaceCreated,
    .OnSurfaceChanged = OnSurfaceChanged,
    .OnSurfaceDestroyed = OnSurfaceDestroyed,
    .DispatchTouchEvent = DispatchTouchEvent,
};

std::string ReadStringArg(napi_env env, napi_value value) {
    size_t len = 0;
    if (napi_get_value_string_utf8(env, value, nullptr, 0, &len) != napi_ok) {
        return {};
    }
    std::string out(len, '\0');
    size_t copied = 0;
    napi_get_value_string_utf8(env, value, out.data(), len + 1, &copied);
    out.resize(copied);
    return out;
}

napi_value MakeBool(napi_env env, bool value) {
    napi_value result = nullptr;
    napi_get_boolean(env, value, &result);
    return result;
}

napi_value NapiOpenFile(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argv[1] = {nullptr};
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 1) {
        return MakeBool(env, false);
    }
    return MakeBool(env, MpvOhosBridge::Instance().OpenFile(ReadStringArg(env, argv[0])));
}

napi_value NapiTogglePause(napi_env env, napi_callback_info /*info*/) {
    return MakeBool(env, MpvOhosBridge::Instance().TogglePause());
}

napi_value NapiSeekRelative(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argv[1] = {nullptr};
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    double seconds = 0.0;
    if (argc < 1 || napi_get_value_double(env, argv[0], &seconds) != napi_ok) {
        return MakeBool(env, false);
    }
    return MakeBool(env, MpvOhosBridge::Instance().SeekRelative(seconds));
}

napi_value NapiStop(napi_env env, napi_callback_info /*info*/) {
    MpvOhosBridge::Instance().Stop();
    napi_value undef = nullptr;
    napi_get_undefined(env, &undef);
    return undef;
}

napi_value NapiSetHdrMode(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argv[1] = {nullptr};
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    std::string mode = argc >= 1 ? ReadStringArg(env, argv[0]) : "auto";
    return MakeBool(env, MpvOhosBridge::Instance().SetHdrMode(mode));
}

napi_value NapiGetHdrStatus(napi_env env, napi_callback_info /*info*/) {
    std::string status = MpvOhosBridge::Instance().GetHdrStatus();
    napi_value out = nullptr;
    napi_create_string_utf8(env, status.c_str(), status.size(), &out);
    return out;
}

napi_value NapiShutdown(napi_env env, napi_callback_info /*info*/) {
    MpvOhosBridge::Instance().Shutdown();
    napi_value undef = nullptr;
    napi_get_undefined(env, &undef);
    return undef;
}

napi_value InitModule(napi_env env, napi_value exports) {
    napi_property_descriptor descriptors[] = {
        {"openFile", nullptr, NapiOpenFile, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"togglePause", nullptr, NapiTogglePause, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"seekRelative", nullptr, NapiSeekRelative, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"stop", nullptr, NapiStop, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"setHdrMode", nullptr, NapiSetHdrMode, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"getHdrStatus", nullptr, NapiGetHdrStatus, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"shutdown", nullptr, NapiShutdown, nullptr, nullptr, nullptr, napi_default, nullptr},
    };
    napi_define_properties(
        env,
        exports,
        sizeof(descriptors) / sizeof(descriptors[0]),
        descriptors);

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
