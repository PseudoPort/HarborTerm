/*
 * Build settings for OpenConnect 9.21 on Windows with GnuTLS and llvm-mingw.
 *
 * This replaces the file that OpenConnect's ./configure writes. The values for
 * the C library come from a real run of ./configure with the same compiler.
 */

#define _WIN32_WINNT 0x600
#define _GNU_SOURCE 1
#define MINGW_HAS_SECURE_API 1

/* C library */
#define HAVE_STRINGS_H 1
#define HAVE_STRNDUP 1
#define HAVE_ASPRINTF 1
#define HAVE_VASPRINTF 1
#define HAVE_BUILTIN_CLZ 1
#define HAVE_LOCALTIME_S 1

/* TLS, DTLS and ESP through GnuTLS */
#define OPENCONNECT_GNUTLS 1
#define HAVE_DTLS 1
#define HAVE_ESP 1
#define HAVE_GNUTLS_SYSTEM_KEYS 1
#define HAVE_HPKE_SUPPORT 1

/* Other libraries */
#define HAVE_JSON 1
#define HAVE_LZ4 1
#define HAVE_LZ4_COMPRESS_DEFAULT 1

/* The app never runs a network script. It carries the packets itself. */
#define DEFAULT_VPNCSCRIPT "none"
#define DEFAULT_EXTERNAL_BROWSER "open"
