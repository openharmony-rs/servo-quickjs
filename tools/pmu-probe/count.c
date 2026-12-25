/*
 * count PROGRAM [ARGS...]: runs the program and prints the user-mode instructions and cycles
 * it executed from exec to exit, read from the hardware counters.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <linux/perf_event.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int open_counter(pid_t pid, uint64_t config)
{
    struct perf_event_attr a;
    memset(&a, 0, sizeof(a));
    a.type = PERF_TYPE_HARDWARE;
    a.size = sizeof(a);
    a.config = config;
    a.disabled = 1;
    a.enable_on_exec = 1;
    a.inherit = 1;
    a.exclude_kernel = 1;
    a.exclude_hv = 1;
    return (int)syscall(SYS_perf_event_open, &a, pid, -1, -1, 0);
}

static uint64_t read_counter(int fd)
{
    uint64_t v = 0;
    if (fd < 0 || read(fd, &v, sizeof(v)) != sizeof(v)) {
        return 0;
    }
    return v;
}

int main(int argc, char **argv)
{
    int go[2], status = 0;
    struct timespec t0, t1;
    char c = 0;
    if (argc < 2 || pipe(go) != 0) {
        return 2;
    }
    pid_t pid = fork();
    if (pid == 0) {
        close(go[1]);
        if (read(go[0], &c, 1) != 1) {
            _exit(126);
        }
        execv(argv[1], argv + 1);
        _exit(127);
    }
    close(go[0]);
    int ins = open_counter(pid, PERF_COUNT_HW_INSTRUCTIONS);
    if (ins < 0) {
        fprintf(stderr, "perf_event_open: %s\n", strerror(errno));
    }
    int cyc = open_counter(pid, PERF_COUNT_HW_CPU_CYCLES);
    clock_gettime(CLOCK_MONOTONIC, &t0);
    if (write(go[1], &c, 1) != 1) {
        return 2;
    }
    waitpid(pid, &status, 0);
    clock_gettime(CLOCK_MONOTONIC, &t1);
    double ms = (t1.tv_sec - t0.tv_sec) * 1e3 + (t1.tv_nsec - t0.tv_nsec) / 1e6;
    fprintf(stderr, "COUNT instructions=%llu cycles=%llu ms=%.0f exit=%d\n", (unsigned long long)read_counter(ins),
            (unsigned long long)read_counter(cyc), ms, WIFEXITED(status) ? WEXITSTATUS(status) : -1);
    return ins < 0;
}
