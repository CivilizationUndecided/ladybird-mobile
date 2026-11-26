# vcpkg target triplet for the phone: release-only shared libraries, cross-compiled with
# Meta/CMake/phone/toolchain.cmake.
set(VCPKG_CMAKE_SYSTEM_NAME Linux)
set(VCPKG_TARGET_ARCHITECTURE arm64)
set(VCPKG_CRT_LINKAGE dynamic)
set(VCPKG_LIBRARY_LINKAGE dynamic)
set(VCPKG_BUILD_TYPE release)
set(VCPKG_CHAINLOAD_TOOLCHAIN_FILE "${CMAKE_CURRENT_LIST_DIR}/../../phone/toolchain.cmake")
set(VCPKG_ENV_PASSTHROUGH PHONE_TOOLS PHONE_SYSROOT PATH)

include(${CMAKE_CURRENT_LIST_DIR}/../base-triplets/base.cmake)
