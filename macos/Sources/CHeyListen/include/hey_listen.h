// Interface to the Rust core. See src/ffi.rs.
#ifndef HEY_LISTEN_H
#define HEY_LISTEN_H

// Start the dictation pipeline in the background. Safe to call again after a
// failed start.
void hl_start(void);

// Answer one JSON request, e.g. {"op":"tick"}. Returns {"ok":...} or
// {"error":"..."}; release the result with hl_free.
char *hl_request(const char *request);

void hl_free(char *text);

#endif
