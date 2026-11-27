# The phone browser's bridge to Ladybird (Selected with -DLADYBIRD_GUI_FRAMEWORK=Wayland).
#
# The browser's UI is a Rust app on kite's metro-ui toolkit (apps/browser in the oneplus tree). It drives Ladybird
# through the C interface of this library (LadybirdBridge.h), which runs Ladybird's event loop and the connection to the
# Hub on a thread of its own. The target is called ladybird, as UI/CMakeLists.txt expects of a UI framework.

set(hub_client_endpoint "${CMAKE_BINARY_DIR}/Services/Hub/HubClientEndpoint.h")
set(generated_dir "${CMAKE_CURRENT_BINARY_DIR}/UI/Wayland")
set(hub_client_overrides "${generated_dir}/HubClientOverrides.h")
set(hub_client_defaults "${generated_dir}/HubClientDefaults.cpp")

add_custom_command(
    OUTPUT "${hub_client_overrides}" "${hub_client_defaults}"
    COMMAND "${CMAKE_COMMAND}" -E make_directory "${generated_dir}"
    COMMAND "${Python3_EXECUTABLE}" "${CMAKE_CURRENT_SOURCE_DIR}/generate-hub-client.py"
        "${hub_client_endpoint}" "${CMAKE_CURRENT_SOURCE_DIR}/HubConnection.cpp" "${hub_client_overrides}" "${hub_client_defaults}"
    DEPENDS "${CMAKE_CURRENT_SOURCE_DIR}/generate-hub-client.py" "${CMAKE_CURRENT_SOURCE_DIR}/HubConnection.cpp" "${hub_client_endpoint}"
    VERBATIM
)

add_library(ladybird SHARED
    Bridge.cpp
    HubConnection.cpp
    "${hub_client_overrides}"
    "${hub_client_defaults}"
)
set_target_properties(ladybird PROPERTIES OUTPUT_NAME ladybird-bridge)
target_include_directories(ladybird PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")
# lb_event is a C struct that events fill only in part.
target_compile_options(ladybird PRIVATE -Wno-missing-designated-field-initializers)
target_link_libraries(ladybird PRIVATE LibGfx LibThreading LibWebCommon)
if (TARGET Vulkan::Vulkan)
    # Finding the GPU that frames are painted on (Bridge.cpp).
    target_link_libraries(ladybird PRIVATE Vulkan::Vulkan)
endif()
install(FILES LadybirdBridge.h DESTINATION "${CMAKE_INSTALL_INCLUDEDIR}/ladybird")
