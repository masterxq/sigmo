# SPDX-License-Identifier: AGPL-3.0-or-later
# cmake -DNM=<nm> -DLIBRARY=<libsigmo_calls.so> -P check-exports.cmake: the library exports its C interface
# (include/sigmo_calls.h) and nothing else.
execute_process(COMMAND "${NM}" -D --defined-only "${LIBRARY}" OUTPUT_VARIABLE out COMMAND_ERROR_IS_FATAL ANY)
string(REGEX MATCHALL "[^\n]+" lines "${out}")
set(count 0)
foreach(line IN LISTS lines)
    if(NOT line MATCHES " T sigmo_calls_[a-z_]+$")
        message(FATAL_ERROR "${LIBRARY} exports more than its interface: ${line}")
    endif()
    math(EXPR count "${count} + 1")
endforeach()
file(STRINGS "${CMAKE_CURRENT_LIST_DIR}/include/sigmo_calls.h" declared REGEX "^[a-z].* sigmo_calls_[a-z_]+\\(")
list(LENGTH declared expected)
if(NOT count EQUAL expected)
    message(FATAL_ERROR "${LIBRARY} exports ${count} functions, include/sigmo_calls.h declares ${expected}")
endif()
message(STATUS "${count} functions exported, nothing else")
