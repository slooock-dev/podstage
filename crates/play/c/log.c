/* moonlight-common-c logs through a printf-style variadic callback, which
 * Rust cannot define. This formats one message and hands it to
 * play_log_line (src/ffi.rs). Without the callback the library prints to
 * stdout and breaks the JSON lines there. A message longer than the buffer
 * is cut. */
#include <stdarg.h>
#include <stdio.h>

extern void play_log_line(const char *line);

void play_log(const char *format, ...)
{
    char line[1024];
    va_list args;

    va_start(args, format);
    vsnprintf(line, sizeof line, format, args);
    va_end(args);
    play_log_line(line);
}
