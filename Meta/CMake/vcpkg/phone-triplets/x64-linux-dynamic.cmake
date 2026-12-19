# Host tools (code generators, ICU data tools) built for this computer while cross-compiling for the phone.
include(${CMAKE_CURRENT_LIST_DIR}/../release-triplets/x64-linux-dynamic.cmake)
# base.cmake hands vcpkg the project's compiler, which is the phone cross compiler; host tools need the native one.
set(ENV{CC} /usr/bin/clang)
set(ENV{CXX} /usr/bin/clang++)
set(VCPKG_ENV_PASSTHROUGH PATH ACLOCAL_PATH)
