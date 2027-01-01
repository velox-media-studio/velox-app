cmake_minimum_required(VERSION 3.16)
project(velox_ohos_bridge LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(velox_ohos_bridge SHARED
    mpv_ohos_surface.cpp
)

target_link_libraries(velox_ohos_bridge PUBLIC
    libace_napi.z.so
    libace_ndk.z.so
    libnative_window.so
)
