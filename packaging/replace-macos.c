#define _DARWIN_C_SOURCE
#include <stdio.h>
#include <string.h>

// 実行中のプロセスが参照するバイナリを含め、署名済みのアプリ全体を入れ替える。
// 初回インストールが同時に走っても、先に配置されたアプリを上書きしない。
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
