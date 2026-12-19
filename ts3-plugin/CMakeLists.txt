cmake_minimum_required(VERSION 3.25)
project(ts_overlay_bridge VERSION 1.1.0 LANGUAGES CXX)

if(NOT CMAKE_GENERATOR MATCHES "^Visual Studio " OR NOT WIN32
   OR NOT CMAKE_CXX_COMPILER_ID STREQUAL "MSVC" OR NOT MSVC_CXX_ARCHITECTURE_ID STREQUAL "x64")
    message(FATAL_ERROR "Build with the Visual Studio MSVC generator and -A x64.")
endif()
set(CMAKE_CONFIGURATION_TYPES Release CACHE STRING "Supported plugin build configuration" FORCE)

# Official TeamSpeak 3 Client Plugin SDK release tag 26.
set(ts3_sdk_commit b2f4b8e574d13c584ba8cae0c5ab6e1a0c3048e6)
set(ts3_sdk_archive_sha256 b1a2885207aa1f4768956ca7965a66ea86f0af1878f31dfddefb5fa274bb5dc4)
set(TS3_SDK_DIR "" CACHE PATH "Offline root directory of the pinned TeamSpeak 3 Plugin SDK")

if(TS3_SDK_DIR)
    set(ts3_sdk_root "${TS3_SDK_DIR}")
else()
    include(FetchContent)
    FetchContent_Declare(ts3_sdk
        URL "https://codeload.github.com/teamspeak/ts3client-pluginsdk/tar.gz/${ts3_sdk_commit}"
        URL_HASH "SHA256=${ts3_sdk_archive_sha256}"
        TLS_VERIFY ON
        DOWNLOAD_EXTRACT_TIMESTAMP FALSE
    )
    FetchContent_MakeAvailable(ts3_sdk)
    set(ts3_sdk_root "${ts3_sdk_SOURCE_DIR}")
endif()

# Check the headers even for offline overrides and cached extractions.
# Hash each LF-normalized header, then hash the concatenated hex digests in the order below.
set(ts3_sdk_header_digests "")
foreach(header IN ITEMS
    plugin_definitions.h
    teamlog/logtypes.h
    teamspeak/public_definitions.h
    teamspeak/public_errors.h
    teamspeak/public_errors_rare.h
    teamspeak/public_rare_definitions.h
    ts3_functions.h
)
    set(header_path "${ts3_sdk_root}/include/${header}")
    if(NOT EXISTS "${header_path}")
        message(FATAL_ERROR "Pinned TeamSpeak SDK header missing: ${header_path}")
    endif()
    file(READ "${header_path}" header_contents)
    string(REPLACE "\r\n" "\n" header_contents "${header_contents}")
    string(SHA256 header_digest "${header_contents}")
    string(APPEND ts3_sdk_header_digests "${header_digest}")
endforeach()
string(SHA256 ts3_sdk_headers_sha256 "${ts3_sdk_header_digests}")
if(NOT ts3_sdk_headers_sha256 STREQUAL "9b20c293120a037ef882d469628a9419c1c14d8808c2ccfab31d836eb783d165")
    message(FATAL_ERROR "SDK headers must match TeamSpeak API 26 commit ${ts3_sdk_commit}: ${ts3_sdk_root}")
endif()
message(STATUS "TeamSpeak SDK API 26 headers verified at ${ts3_sdk_root}")

enable_testing()

add_library(ts_overlay_bridge_protocol STATIC
    src/protocol/sha256.cpp
    src/protocol/json.cpp
    src/protocol/messages.cpp
    src/protocol/stream.cpp
)
set_target_properties(ts_overlay_bridge_protocol PROPERTIES
    CXX_STANDARD 17
    CXX_STANDARD_REQUIRED YES
    CXX_EXTENSIONS NO
    MSVC_RUNTIME_LIBRARY MultiThreaded
)
target_compile_options(ts_overlay_bridge_protocol PRIVATE /W4 /EHsc /utf-8)
target_include_directories(ts_overlay_bridge_protocol PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/src")

add_library(ts_overlay_bridge_core STATIC
    src/sdk/ts3_sdk.cpp
    src/queue/event_queue.cpp
    src/state/plugin_state.cpp
    src/bridge/bridge_config.cpp
    src/bridge/bridge_session.cpp
    src/bridge/tcp_socket.cpp
    src/worker/bridge_worker.cpp
    src/plugin/plugin_runtime.cpp
)
set_target_properties(ts_overlay_bridge_core PROPERTIES
    CXX_STANDARD 17
    CXX_STANDARD_REQUIRED YES
    CXX_EXTENSIONS NO
    MSVC_RUNTIME_LIBRARY MultiThreaded
)
target_compile_options(ts_overlay_bridge_core PRIVATE /W4 /EHsc /utf-8)
target_compile_definitions(ts_overlay_bridge_core PRIVATE WIN32_LEAN_AND_MEAN)
target_include_directories(ts_overlay_bridge_core PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/src")
target_include_directories(ts_overlay_bridge_core SYSTEM PUBLIC "${ts3_sdk_root}/include")
target_link_libraries(ts_overlay_bridge_core PUBLIC ts_overlay_bridge_protocol
                      PRIVATE ws2_32 crypt32 bcrypt)

add_library(ts_overlay_bridge SHARED src/plugin.cpp)
set_target_properties(ts_overlay_bridge PROPERTIES
    CXX_STANDARD 17
    CXX_STANDARD_REQUIRED YES
    CXX_EXTENSIONS NO
    MSVC_RUNTIME_LIBRARY MultiThreaded
    OUTPUT_NAME ts_overlay_bridge_win64
)
target_compile_options(ts_overlay_bridge PRIVATE /W4 /EHsc /utf-8)
target_compile_definitions(ts_overlay_bridge PRIVATE WIN32_LEAN_AND_MEAN)
target_include_directories(ts_overlay_bridge SYSTEM PRIVATE "${ts3_sdk_root}/include")
target_link_libraries(ts_overlay_bridge PRIVATE ts_overlay_bridge_core)

add_executable(ts_overlay_bridge_protocol_tests tests/protocol_tests.cpp)
set_target_properties(ts_overlay_bridge_protocol_tests PROPERTIES
    CXX_STANDARD 17
    CXX_STANDARD_REQUIRED YES
    CXX_EXTENSIONS NO
    MSVC_RUNTIME_LIBRARY MultiThreaded
)
target_compile_options(ts_overlay_bridge_protocol_tests PRIVATE /W4 /EHsc /utf-8)
target_link_libraries(ts_overlay_bridge_protocol_tests PRIVATE ts_overlay_bridge_protocol)
get_filename_component(repo_root "${CMAKE_CURRENT_SOURCE_DIR}/.." ABSOLUTE)
file(TO_CMAKE_PATH "${repo_root}/docs/fixtures/bridge" bridge_fixture_dir)
target_compile_definitions(ts_overlay_bridge_protocol_tests PRIVATE
    WIN32_LEAN_AND_MEAN
    TS_OVERLAY_BRIDGE_FIXTURE_DIR="${bridge_fixture_dir}"
)
add_test(NAME bridge_protocol COMMAND ts_overlay_bridge_protocol_tests)

add_executable(ts_overlay_bridge_plugin_tests
    tests/plugin_tests.cpp
    src/plugin.cpp
)
set_target_properties(ts_overlay_bridge_plugin_tests PROPERTIES
    CXX_STANDARD 17
    CXX_STANDARD_REQUIRED YES
    CXX_EXTENSIONS NO
    MSVC_RUNTIME_LIBRARY MultiThreaded
)
target_compile_options(ts_overlay_bridge_plugin_tests PRIVATE /W4 /EHsc /utf-8)
target_compile_definitions(ts_overlay_bridge_plugin_tests PRIVATE WIN32_LEAN_AND_MEAN)
target_link_libraries(ts_overlay_bridge_plugin_tests PRIVATE ts_overlay_bridge_core)
add_test(NAME ts3_plugin_sdk COMMAND ts_overlay_bridge_plugin_tests)
set_tests_properties(ts3_plugin_sdk PROPERTIES
    ENVIRONMENT "APPDATA=${CMAKE_CURRENT_BINARY_DIR}/sdk-test-appdata")

add_executable(ts_overlay_bridge_queue_tests tests/queue_tests.cpp)
set_target_properties(ts_overlay_bridge_queue_tests PROPERTIES
    CXX_STANDARD 17
    CXX_STANDARD_REQUIRED YES
    CXX_EXTENSIONS NO
    MSVC_RUNTIME_LIBRARY MultiThreaded
)
target_compile_options(ts_overlay_bridge_queue_tests PRIVATE /W4 /EHsc /utf-8)
target_link_libraries(ts_overlay_bridge_queue_tests PRIVATE ts_overlay_bridge_core)
add_test(NAME ts3_plugin_queue COMMAND ts_overlay_bridge_queue_tests)
set_tests_properties(ts3_plugin_queue PROPERTIES TIMEOUT 15)

add_executable(ts_overlay_bridge_worker_tests tests/worker_tests.cpp)
set_target_properties(ts_overlay_bridge_worker_tests PROPERTIES
    CXX_STANDARD 17
    CXX_STANDARD_REQUIRED YES
    CXX_EXTENSIONS NO
    MSVC_RUNTIME_LIBRARY MultiThreaded
)
target_compile_options(ts_overlay_bridge_worker_tests PRIVATE /W4 /EHsc /utf-8)
target_compile_definitions(ts_overlay_bridge_worker_tests PRIVATE WIN32_LEAN_AND_MEAN)
target_link_libraries(ts_overlay_bridge_worker_tests PRIVATE ts_overlay_bridge_core)
add_dependencies(ts_overlay_bridge_worker_tests ts_overlay_bridge)
add_test(NAME ts3_plugin_worker
    COMMAND ts_overlay_bridge_worker_tests "$<TARGET_FILE:ts_overlay_bridge>")
set_tests_properties(ts3_plugin_worker PROPERTIES TIMEOUT 30)

# The packer inspects the DLL with DUMPBIN from this build's MSVC toolchain.
get_filename_component(msvc_bin_dir "${CMAKE_LINKER}" DIRECTORY)
file(WRITE "${CMAKE_CURRENT_BINARY_DIR}/dumpbin-path.txt" "${msvc_bin_dir}/dumpbin.exe\n")
