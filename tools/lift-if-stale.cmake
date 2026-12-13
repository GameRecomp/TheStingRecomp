# SPDX-License-Identifier: MIT
#
# Lifts the installed game before a build when what the lift reads changed since the last lift
# (CMakeLists.txt, target 'lifted'). Decided at build time, not at configure time, so a build
# directory configured before the media were extracted lifts as soon as they are there.
#
#   cmake -DRECOMP=<recomp> -DGAME_DIR=<game> -DMANIFEST=<game.toml> -DSTAMP=<file> -DCODE=rust|native
#         -P lift-if-stale.cmake
cmake_minimum_required(VERSION 3.25)

if(NOT EXISTS "${GAME_DIR}")
  message(WARNING "No installed game at ${GAME_DIR}: build the 'inputs' target or set RC_GAME_DIR. "
                  "The game is built without lifted code.")
  return()
endif()

# The executables the lift reads, whatever their case on the medium (Clou2.exe, Mfc42.dll, ...).
set(_inputs "${RECOMP}" "${MANIFEST}")
file(GLOB _files LIST_DIRECTORIES false "${GAME_DIR}/*")
foreach(_f IN LISTS _files)
  get_filename_component(_name "${_f}" NAME)
  string(TOLOWER "${_name}" _name)
  if(_name MATCHES "^(clou2\\.exe|sting\\.exe|nagybalhe\\.exe|vabank\\.exe|mfc42\\.dll|msvcirt\\.dll)$")
    list(APPEND _inputs "${_f}")
  endif()
endforeach()

# A lift for another game directory, or of the other kind (Rust, native code), does not count.
set(_args "")
if(CODE STREQUAL "native")
  set(_args --native host)
endif()
set(_key "${CODE} ${GAME_DIR}")
set(_stale FALSE)
if(NOT EXISTS "${STAMP}")
  set(_stale TRUE)
else()
  file(READ "${STAMP}" _lifted)
  if(NOT _lifted STREQUAL "${_key}")
    set(_stale TRUE)
  endif()
  foreach(_f IN LISTS _inputs)
    if("${_f}" IS_NEWER_THAN "${STAMP}")
      set(_stale TRUE)
    endif()
  endforeach()
endif()
if(NOT _stale)
  return()
endif()

message(STATUS "recomp lift ${GAME_DIR} (${CODE})")
execute_process(COMMAND "${RECOMP}" lift ${_args} "${GAME_DIR}" RESULT_VARIABLE _rc)
if(NOT _rc EQUAL 0)
  message(FATAL_ERROR "recomp lift ${GAME_DIR} failed (${_rc})")
endif()
file(WRITE "${STAMP}" "${_key}")
