/*
 * Clean-room, strictly opt-in NVML unified-memory shim for GB10.
 *
 * Intercepts nvmlDeviceGetMemoryInfo and nvmlDeviceGetMemoryInfo_v2 when
 * explicitly loaded via LD_PRELOAD (e.g. `bb shim-nvml -- <cmd...>`).
 * Never install into /etc/ld.so.preload or global LD_PRELOAD.
 *
 * Memory reporting:
 *   - Reads MemTotal and MemAvailable from /proc/meminfo.
 *   - If BB_NVML_SHIM_LIMIT_MIB is set, parses it strictly as a positive
 *     decimal integer (MiB) and fails closed (NVML_ERROR_INVALID_ARGUMENT)
 *     on empty, non-numeric, zero, negative, or overflowing values.
 *   - When the real NVML call returns NVML_SUCCESS and no explicit limit is
 *     set, passes through the real values unchanged.
 *   - When the real NVML call is unavailable or returns NOT_SUPPORTED (typical
 *     on GB10 unified memory), reports host MemTotal/MemAvailable (clamped by
 *     BB_NVML_SHIM_LIMIT_MIB if set).
 */

#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define NVML_SUCCESS 0
#define NVML_ERROR_INVALID_ARGUMENT 2
#define NVML_ERROR_NOT_SUPPORTED 3
#define NVML_ERROR_UNKNOWN 999

typedef void *nvmlDevice_t;
typedef int nvmlReturn_t;

typedef struct {
    unsigned long long total;
    unsigned long long free;
    unsigned long long used;
} bb_nvml_memory_v1_t;

typedef struct {
    unsigned int version;
    unsigned long long total;
    unsigned long long reserved;
    unsigned long long free;
    unsigned long long used;
} bb_nvml_memory_v2_t;

typedef nvmlReturn_t (*fn_get_mem_v1_t)(nvmlDevice_t, bb_nvml_memory_v1_t *);
typedef nvmlReturn_t (*fn_get_mem_v2_t)(nvmlDevice_t, bb_nvml_memory_v2_t *);

static fn_get_mem_v1_t real_get_mem_v1 = NULL;
static fn_get_mem_v2_t real_get_mem_v2 = NULL;

static void resolve_real_symbols(void) {
    if (!real_get_mem_v1) {
        real_get_mem_v1 = (fn_get_mem_v1_t)dlsym(RTLD_NEXT, "nvmlDeviceGetMemoryInfo");
    }
    if (!real_get_mem_v2) {
        real_get_mem_v2 = (fn_get_mem_v2_t)dlsym(RTLD_NEXT, "nvmlDeviceGetMemoryInfo_v2");
    }
}

/*
 * Returns:
 *   0  -> no limit set (*has_limit = 0)
 *   1  -> valid positive limit set (*has_limit = 1, *limit_bytes populated)
 *  -1  -> invalid limit value (fail closed)
 */
static int parse_limit_bytes(int *has_limit, unsigned long long *limit_bytes) {
    const char *raw = getenv("BB_NVML_SHIM_LIMIT_MIB");
    *has_limit = 0;
    *limit_bytes = 0;
    if (raw == NULL) {
        return 0;
    }
    if (raw[0] == '\0') {
        fprintf(stderr, "bb-nvml-shim: invalid BB_NVML_SHIM_LIMIT_MIB (empty)\n");
        return -1;
    }
    for (const char *p = raw; *p != '\0'; ++p) {
        if (*p < '0' || *p > '9') {
            fprintf(stderr, "bb-nvml-shim: invalid BB_NVML_SHIM_LIMIT_MIB '%s'\n", raw);
            return -1;
        }
    }
    errno = 0;
    char *end = NULL;
    unsigned long long mib = strtoull(raw, &end, 10);
    if (errno == ERANGE || end == raw || *end != '\0' || mib == 0) {
        fprintf(stderr, "bb-nvml-shim: invalid BB_NVML_SHIM_LIMIT_MIB '%s'\n", raw);
        return -1;
    }
    const unsigned long long mib_bytes = 1024ULL * 1024ULL;
    if (mib > ULLONG_MAX / mib_bytes) {
        fprintf(stderr, "bb-nvml-shim: BB_NVML_SHIM_LIMIT_MIB overflow '%s'\n", raw);
        return -1;
    }
    *has_limit = 1;
    *limit_bytes = mib * mib_bytes;
    return 1;
}

static int read_meminfo_bytes(unsigned long long *total_out, unsigned long long *avail_out) {
    FILE *f = fopen("/proc/meminfo", "r");
    if (!f) {
        return -1;
    }
    char line[256];
    unsigned long long total_kb = 0;
    unsigned long long avail_kb = 0;
    int got_total = 0;
    int got_avail = 0;
    while (fgets(line, sizeof(line), f)) {
        unsigned long long val = 0;
        if (!got_total && sscanf(line, "MemTotal: %llu kB", &val) == 1) {
            total_kb = val;
            got_total = 1;
        } else if (!got_avail && sscanf(line, "MemAvailable: %llu kB", &val) == 1) {
            avail_kb = val;
            got_avail = 1;
        }
        if (got_total && got_avail) {
            break;
        }
    }
    fclose(f);
    if (!got_total || !got_avail || total_kb == 0) {
        return -1;
    }
    *total_out = total_kb * 1024ULL;
    *avail_out = avail_kb * 1024ULL;
    return 0;
}

static int compute_unified_memory(
    int has_limit,
    unsigned long long limit_bytes,
    unsigned long long *total_out,
    unsigned long long *free_out,
    unsigned long long *used_out
) {
    unsigned long long mem_total = 0;
    unsigned long long mem_avail = 0;
    if (read_meminfo_bytes(&mem_total, &mem_avail) != 0) {
        return -1;
    }
    unsigned long long total = mem_total;
    if (has_limit && limit_bytes < total) {
        total = limit_bytes;
    }
    unsigned long long free_b = (mem_avail < total) ? mem_avail : total;
    unsigned long long used_b = total - free_b;
    *total_out = total;
    *free_out = free_b;
    *used_out = used_b;
    return 0;
}

nvmlReturn_t nvmlDeviceGetMemoryInfo(nvmlDevice_t device, bb_nvml_memory_v1_t *memory) {
    if (!memory) {
        return NVML_ERROR_INVALID_ARGUMENT;
    }
    int has_limit = 0;
    unsigned long long limit_bytes = 0;
    if (parse_limit_bytes(&has_limit, &limit_bytes) < 0) {
        return NVML_ERROR_INVALID_ARGUMENT;
    }

    resolve_real_symbols();
    if (real_get_mem_v1 && !has_limit) {
        nvmlReturn_t rc = real_get_mem_v1(device, memory);
        if (rc == NVML_SUCCESS) {
            return NVML_SUCCESS;
        }
        if (rc != NVML_ERROR_NOT_SUPPORTED) {
            return rc;
        }
    }

    unsigned long long total = 0, free_b = 0, used_b = 0;
    if (compute_unified_memory(has_limit, limit_bytes, &total, &free_b, &used_b) != 0) {
        return NVML_ERROR_UNKNOWN;
    }
    memory->total = total;
    memory->free = free_b;
    memory->used = used_b;
    return NVML_SUCCESS;
}

nvmlReturn_t nvmlDeviceGetMemoryInfo_v2(nvmlDevice_t device, bb_nvml_memory_v2_t *memory) {
    if (!memory) {
        return NVML_ERROR_INVALID_ARGUMENT;
    }
    int has_limit = 0;
    unsigned long long limit_bytes = 0;
    if (parse_limit_bytes(&has_limit, &limit_bytes) < 0) {
        return NVML_ERROR_INVALID_ARGUMENT;
    }

    resolve_real_symbols();
    if (real_get_mem_v2 && !has_limit) {
        nvmlReturn_t rc = real_get_mem_v2(device, memory);
        if (rc == NVML_SUCCESS) {
            return NVML_SUCCESS;
        }
        if (rc != NVML_ERROR_NOT_SUPPORTED) {
            return rc;
        }
    }

    unsigned long long total = 0, free_b = 0, used_b = 0;
    if (compute_unified_memory(has_limit, limit_bytes, &total, &free_b, &used_b) != 0) {
        return NVML_ERROR_UNKNOWN;
    }
    memory->total = total;
    memory->reserved = 0;
    memory->free = free_b;
    memory->used = used_b;
    return NVML_SUCCESS;
}
