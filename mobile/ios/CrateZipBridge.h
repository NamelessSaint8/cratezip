#ifndef CRATEZIP_BRIDGE_H
#define CRATEZIP_BRIDGE_H

#include <stdint.h>

// The underlying Rust extraction control remains opaque to C and Swift.
typedef struct CrateZipExtractionControl CrateZipExtractionControl;

typedef struct CrateZipArchiveRequest {
    int32_t mode;
    const char *_Nullable source;
    const char *_Nullable destination;
    const char *_Nullable password;
    const CrateZipExtractionControl *_Nullable control;
} CrateZipArchiveRequest;

CrateZipExtractionControl *_Nonnull seven_ios_control_new(void);
void seven_ios_control_cancel(const CrateZipExtractionControl *_Nullable control);
void seven_ios_control_free(CrateZipExtractionControl *_Nullable control);

// Strings are NUL-terminated and borrowed until the call returns. The
// returned message is owned by Rust and must be released with seven_ios_free.
char *_Nonnull seven_ios_run_request(const CrateZipArchiveRequest *_Nullable request);
char *_Nonnull seven_ios_run(int32_t mode, const char *_Nullable source,
                           const char *_Nullable destination, const char *_Nullable password,
                           const CrateZipExtractionControl *_Nullable control);
void seven_ios_free(char *_Nullable message);

#endif
