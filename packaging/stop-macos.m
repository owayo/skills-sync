#import <AppKit/AppKit.h>
#include <libproc.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/sysctl.h>
#include <unistd.h>

// インストール先と実行ファイルが一致するプロセスだけに終了を要求する。
// 旧版の実行ファイルをインストーラーの権限で起動しない。
int main(int argc, char **argv) {
    int capacity;
    size_t length = sizeof(capacity);
    if (argc != 2 || sysctlbyname("kern.maxproc", &capacity, &length, NULL, 0) != 0)
        return 1;
    pid_t *pids = calloc(capacity, sizeof(*pids));
    if (!pids) return 1;
    for (int tick = 0; tick <= 48; ++tick) {
        @autoreleasepool {
            int count = proc_listallpids(pids, (int)(capacity * sizeof(*pids)));
            if (count <= 0) return 1;
            bool running = false;
            for (int i = 0; i < count; ++i) {
                pid_t pid = pids[i];
                char path[PROC_PIDPATHINFO_MAXSIZE];
                if (pid <= 1 || proc_pidpath(pid, path, sizeof(path)) <= 0 || strcmp(path, argv[1]))
                    continue;
                running = true;
                if (tick == 0) {
                    NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
                    if (![app terminate]) kill(pid, SIGTERM);
                } else if (tick == 32) {
                    kill(pid, SIGTERM);
                } else if (tick >= 40) {
                    kill(pid, SIGKILL);
                }
            }
            if (!running) {
                free(pids);
                return 0;
            }
        }
        usleep(250000);
    }
    fprintf(stderr, "Could not stop %s\n", argv[1]);
    free(pids);
    return 1;
}
