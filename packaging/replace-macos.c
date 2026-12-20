#define _DARWIN_C_SOURCE
#include <stdio.h>
#include <string.h>

// Exchange the entire signed bundle, including the executable mapped by a
// running instance. A concurrent first install must not overwrite another app.
int main(int argc, char **argv) {
    if (argc != 4) {
        return 2;
    }
    unsigned int flags = strcmp(argv[1], "update") == 0 ? RENAME_SWAP : RENAME_EXCL;
    if (renamex_np(argv[2], argv[3], flags) != 0) {
        perror("Cannot install Skills Sync");
        return 1;
    }
    return 0;
}
