// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
//
// Two programs that try to outlive a kill, for the container tests of the helper (caps_container.rs):
//
//   escape mainless   the main thread leaves and another thread goes on: /proc shows the process as a zombie
//   escape chain      forks again and again and lets the parent leave, so that the process number never stays the same
//
// Both end by themselves after a minute, so that a test that fails leaves nothing running for long.

#include <pthread.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define LIFETIME 60

static void *stay(void *unused) {
    (void)unused;
    sleep(LIFETIME);
    _exit(0);
}

int main(int argc, char **argv) {
    if (argc != 2) return 64;
    if (strcmp(argv[1], "mainless") == 0) {
        pthread_t other;
        if (pthread_create(&other, NULL, stay, NULL) != 0) return 1;
        pthread_exit(NULL);
    }
    if (strcmp(argv[1], "chain") == 0) {
        time_t started = time(NULL);
        while (time(NULL) - started < LIFETIME) {
            pid_t child = fork();
            if (child > 0) _exit(0);
            if (child < 0) usleep(1000);
        }
        return 0;
    }
    return 64;
}
