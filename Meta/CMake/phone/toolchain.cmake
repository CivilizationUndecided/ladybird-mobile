# Cross-compiling Ladybird for the phone (ThinkPhone, SM8475, aarch64 Arch Linux ARM).
#
# The compilers are wrappers (tools/bin/aarch64-linux-gnu-clang{,++} in the oneplus tree) that pass
# --target, --sysroot and -fuse-ld=lld, so every build system vcpkg drives sees a plain aarch64 compiler.
# PHONE_TOOLS and PHONE_SYSROOT come from the environment (tools/ladybird-next-cross sets them).
set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR aarch64)

set(PHONE_TOOLS "$ENV{PHONE_TOOLS}")
set(PHONE_SYSROOT "$ENV{PHONE_SYSROOT}")
if (NOT PHONE_TOOLS OR NOT PHONE_SYSROOT)
    message(FATAL_ERROR "PHONE_TOOLS and PHONE_SYSROOT must be set (use tools/ladybird-next-cross)")
endif()

set(CMAKE_SYSROOT "${PHONE_SYSROOT}")
set(CMAKE_C_COMPILER "${PHONE_TOOLS}/aarch64-linux-gnu-clang")
set(CMAKE_CXX_COMPILER "${PHONE_TOOLS}/aarch64-linux-gnu-clang++")
set(CMAKE_ASM_COMPILER "${PHONE_TOOLS}/aarch64-linux-gnu-clang")
set(CMAKE_AR "/usr/bin/llvm-ar" CACHE FILEPATH "")
set(CMAKE_RANLIB "/usr/bin/llvm-ranlib" CACHE FILEPATH "")
set(CMAKE_STRIP "/usr/bin/llvm-strip" CACHE FILEPATH "")
set(CMAKE_NM "/usr/bin/llvm-nm" CACHE FILEPATH "")
set(CMAKE_OBJCOPY "/usr/bin/llvm-objcopy" CACHE FILEPATH "")
set(CMAKE_LINKER_TYPE LLD)

# Baseline every core runs (Cortex-A55 level), tuned for the Cortex-X2 in the SM8475.
set(CMAKE_C_FLAGS_INIT "-mcpu=cortex-a55 -mtune=cortex-x2")
set(CMAKE_CXX_FLAGS_INIT "-mcpu=cortex-a55 -mtune=cortex-x2")

set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)
