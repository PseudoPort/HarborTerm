# Builds OpenConnect as one DLL for the app, without its command-line tool.
#
# The file list follows OpenConnect's own Makefile.am for a Windows build with
# GnuTLS. config.h next to this file replaces what ./configure would write.
#
#   OPENCONNECT_SOURCE  the unpacked and patched release
#   OPENCONNECT_LIBS    a folder with bin, include and lib of the libraries

cmake_minimum_required(VERSION 3.25)
project(openconnect LANGUAGES C)

if(NOT WIN32)
  message(FATAL_ERROR "Only the Windows build is written so far.")
endif()

foreach(folder OPENCONNECT_SOURCE OPENCONNECT_LIBS)
  if(NOT IS_DIRECTORY "${${folder}}")
    message(FATAL_ERROR "Set ${folder} to an existing folder.")
  endif()
endforeach()

# Gateways can see this text, so it stays the same as in the official release.
file(CONFIGURE OUTPUT version.c
  CONTENT "const char openconnect_version_str[] = \"v9.21\";\n")

# Export the public names only, the same ones as OpenConnect's own version map.
file(STRINGS "${OPENCONNECT_SOURCE}/libopenconnect.map.in" map_lines)
set(exports "EXPORTS\n")
foreach(line IN LISTS map_lines)
  if(line MATCHES "OPENCONNECT_PRIVATE")
    break()
  elseif(line MATCHES "^[ \t]+(openconnect_[A-Za-z0-9_]+)")
    string(APPEND exports "  ${CMAKE_MATCH_1}\n")
  endif()
endforeach()
file(CONFIGURE OUTPUT openconnect.def CONTENT "${exports}" @ONLY)

set(sources
  # common
  ssl.c http.c textbuf.c http-auth.c auth-common.c auth-html.c library.c
  compat.c lzs.c mainloop.c script.c ntlm.c digest.c mtucalc.c
  # protocols
  auth.c cstp.c hpke.c multicert.c oncp.c lzo.c auth-juniper.c pulse.c gpst.c
  auth-globalprotect.c array.c oath.c oidc.c ppp.c nullppp.c f5.c fortinet.c
  jsondump.c json/json.c
  # GnuTLS
  gnutls.c gnutls_tpm.c gnutls_tpm2.c gnutls-esp.c gnutls-dtls.c
  esp.c esp-seqno.c dtls.c
  # Windows
  wintun.c tun-win32.c sspi.c)
list(TRANSFORM sources PREPEND "${OPENCONNECT_SOURCE}/")

add_library(openconnect SHARED ${sources}
  "${CMAKE_CURRENT_BINARY_DIR}/version.c"
  "${CMAKE_CURRENT_BINARY_DIR}/openconnect.def")

set_target_properties(openconnect PROPERTIES
  C_STANDARD 11
  C_VISIBILITY_PRESET hidden
  OUTPUT_NAME openconnect-5
  PREFIX lib)

target_include_directories(openconnect PRIVATE
  "${CMAKE_CURRENT_SOURCE_DIR}"
  "${OPENCONNECT_SOURCE}"
  "${OPENCONNECT_SOURCE}/json"
  "${OPENCONNECT_LIBS}/include"
  "${OPENCONNECT_LIBS}/include/libxml2")
target_link_directories(openconnect PRIVATE "${OPENCONNECT_LIBS}/lib")
target_link_libraries(openconnect PRIVATE
  gnutls hogweed nettle gmp xml2 z lz4
  ws2_32 iphlpapi secur32 shlwapi)
