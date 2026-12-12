/*
 * Fluxa Download Manager — Pure-MIT Windows 7 SP1 (NT 6.1) Linker Thunk
 *
 * Compiled to a standalone COFF object (.obj) and linked ahead of Windows SDK /
 * windows-targets import libraries on both x64 (x86_64-pc-windows-msvc) and
 * x86 (i686-pc-windows-msvc) with static CRT (/MT).
 *
 * On Windows 8 / 10 / 11: dynamically probes and forwards to native OS exports.
 * On Windows 7 SP1: provides thread-safe Vista/Win7-native fallbacks so zero
 * Windows 8+ DLLs or entry points appear in the PE Import Directory.
 */

#include <stdint.h>
#include <stddef.h>
#include <string.h>

#if defined(_WIN32) && defined(_MSC_VER)

#define FLUXA_WINAPI __stdcall
#define FLUXA_TRUE   1
#define FLUXA_FALSE  0
#define FLUXA_ERROR_INVALID_PARAMETER 87u
#define FLUXA_ERROR_NOT_SUPPORTED     50u

typedef int32_t  FLUXA_BOOL;
typedef uint32_t FLUXA_DWORD;
typedef uint32_t FLUXA_ULONG;
typedef int32_t  FLUXA_HRESULT;
typedef uint16_t FLUXA_WCHAR;
typedef void*    FLUXA_HANDLE;
typedef void*    FLUXA_HMODULE;
typedef void*    FLUXA_FARPROC;

typedef struct _FLUXA_FILETIME {
    FLUXA_DWORD dwLowDateTime;
    FLUXA_DWORD dwHighDateTime;
} FLUXA_FILETIME;

typedef struct _FLUXA_SRWLOCK {
    void* Ptr;
} FLUXA_SRWLOCK;

typedef struct _FLUXA_CONDITION_VARIABLE {
    void* Ptr;
} FLUXA_CONDITION_VARIABLE;

typedef union _FLUXA_INIT_ONCE {
    void* Ptr;
} FLUXA_INIT_ONCE;

typedef struct _FLUXA_RTL_OSVERSIONINFOW {
    FLUXA_ULONG dwOSVersionInfoSize;
    FLUXA_ULONG dwMajorVersion;
    FLUXA_ULONG dwMinorVersion;
    FLUXA_ULONG dwBuildNumber;
    FLUXA_ULONG dwPlatformId;
    FLUXA_WCHAR szCSDVersion[128];
} FLUXA_RTL_OSVERSIONINFOW;

typedef FLUXA_BOOL (FLUXA_WINAPI *FLUXA_PINIT_ONCE_FN)(
    FLUXA_INIT_ONCE* InitOnce,
    void* Parameter,
    void** Context
);

/* Base Vista/Windows 7 kernel32.dll imports only (guaranteed on NT 6.0 / 6.1+) */
__declspec(dllimport) FLUXA_HMODULE FLUXA_WINAPI GetModuleHandleW(const FLUXA_WCHAR* lpModuleName);
__declspec(dllimport) FLUXA_HMODULE FLUXA_WINAPI LoadLibraryW(const FLUXA_WCHAR* lpLibFileName);
__declspec(dllimport) FLUXA_FARPROC FLUXA_WINAPI GetProcAddress(FLUXA_HMODULE hModule, const char* lpProcName);
__declspec(dllimport) uint32_t      FLUXA_WINAPI GetSystemDirectoryW(FLUXA_WCHAR* lpBuffer, uint32_t uSize);
__declspec(dllimport) void          FLUXA_WINAPI GetSystemTimeAsFileTime(FLUXA_FILETIME* lpSystemTimeAsFileTime);
__declspec(dllimport) FLUXA_DWORD   FLUXA_WINAPI GetLastError(void);
__declspec(dllimport) void          FLUXA_WINAPI SetLastError(FLUXA_DWORD dwErrCode);
__declspec(dllimport) FLUXA_BOOL    FLUXA_WINAPI InitOnceExecuteOnce(
    FLUXA_INIT_ONCE* InitOnce,
    FLUXA_PINIT_ONCE_FN InitFn,
    void* Parameter,
    void** Context
);
__declspec(dllimport) void FLUXA_WINAPI AcquireSRWLockExclusive(FLUXA_SRWLOCK* SRWLock);
__declspec(dllimport) void FLUXA_WINAPI ReleaseSRWLockExclusive(FLUXA_SRWLOCK* SRWLock);
__declspec(dllimport) FLUXA_BOOL FLUXA_WINAPI SleepConditionVariableSRW(
    FLUXA_CONDITION_VARIABLE* ConditionVariable,
    FLUXA_SRWLOCK* SRWLock,
    FLUXA_DWORD dwMilliseconds,
    FLUXA_ULONG Flags
);
__declspec(dllimport) void FLUXA_WINAPI WakeConditionVariable(FLUXA_CONDITION_VARIABLE* ConditionVariable);
__declspec(dllimport) void FLUXA_WINAPI WakeAllConditionVariable(FLUXA_CONDITION_VARIABLE* ConditionVariable);

/* Load a DLL strictly from %SystemRoot%\System32 (Win7 SP1 RTM safe, immune to CWD hijacking) */
static FLUXA_HMODULE fluxa_load_system32_dll(const FLUXA_WCHAR* dll_name) {
    FLUXA_WCHAR path[512];
    uint32_t sys_len = GetSystemDirectoryW(path, 260);
    if (sys_len == 0 || sys_len >= 260) {
        return NULL;
    }
    if (path[sys_len - 1] != (FLUXA_WCHAR)'\\') {
        path[sys_len++] = (FLUXA_WCHAR)'\\';
    }
    size_t i = 0;
    while (dll_name[i] != 0 && (sys_len + i) < 511) {
        path[sys_len + i] = dll_name[i];
        i++;
    }
    path[sys_len + i] = 0;
    return LoadLibraryW(path);
}

/* =========================================================================
 * Accurate Windows Version Detection via ntdll!RtlGetVersion
 * ========================================================================= */
typedef int32_t (FLUXA_WINAPI *PFN_RtlGetVersion)(FLUXA_RTL_OSVERSIONINFOW*);

static FLUXA_INIT_ONCE g_osver_once = { NULL };
static FLUXA_BOOL g_is_win7_or_older = FLUXA_FALSE;

static FLUXA_BOOL FLUXA_WINAPI fluxa_init_osver(FLUXA_INIT_ONCE* once, void* param, void** ctx) {
    (void)once;
    (void)param;
    (void)ctx;
    FLUXA_HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
    if (ntdll != NULL) {
        PFN_RtlGetVersion fn = (PFN_RtlGetVersion)GetProcAddress(ntdll, "RtlGetVersion");
        if (fn != NULL) {
            FLUXA_RTL_OSVERSIONINFOW vi;
            memset(&vi, 0, sizeof(vi));
            vi.dwOSVersionInfoSize = (FLUXA_ULONG)sizeof(vi);
            if (fn(&vi) == 0) {
                if (vi.dwMajorVersion < 6u || (vi.dwMajorVersion == 6u && vi.dwMinorVersion <= 1u)) {
                    g_is_win7_or_older = FLUXA_TRUE;
                }
            }
        }
    }
    return FLUXA_TRUE;
}

static FLUXA_BOOL fluxa_is_win7_or_older(void) {
    InitOnceExecuteOnce(&g_osver_once, fluxa_init_osver, NULL, NULL);
    return g_is_win7_or_older;
}

/* =========================================================================
 * 1. WaitOnAddress / WakeByAddressSingle / WakeByAddressAll
 *    (Win8+ api-ms-win-core-synch-l1-2-0.dll -> Win7 SRWLOCK + CONDITION_VARIABLE)
 * ========================================================================= */
typedef FLUXA_BOOL (FLUXA_WINAPI *PFN_WaitOnAddress)(volatile void*, void*, size_t, FLUXA_DWORD);
typedef void       (FLUXA_WINAPI *PFN_WakeByAddressSingle)(void*);
typedef void       (FLUXA_WINAPI *PFN_WakeByAddressAll)(void*);

static FLUXA_INIT_ONCE g_synch_once = { NULL };
static PFN_WaitOnAddress       g_pfn_WaitOnAddress = NULL;
static PFN_WakeByAddressSingle g_pfn_WakeByAddressSingle = NULL;
static PFN_WakeByAddressAll    g_pfn_WakeByAddressAll = NULL;

static FLUXA_BOOL FLUXA_WINAPI fluxa_init_synch(FLUXA_INIT_ONCE* once, void* param, void** ctx) {
    (void)once;
    (void)param;
    (void)ctx;
    FLUXA_HMODULE mod = GetModuleHandleW(L"kernelbase.dll");
    if (mod == NULL) {
        mod = fluxa_load_system32_dll(L"api-ms-win-core-synch-l1-2-0.dll");
    }
    if (mod != NULL) {
        PFN_WaitOnAddress p_wait = (PFN_WaitOnAddress)GetProcAddress(mod, "WaitOnAddress");
        PFN_WakeByAddressSingle p_single = (PFN_WakeByAddressSingle)GetProcAddress(mod, "WakeByAddressSingle");
        PFN_WakeByAddressAll p_all = (PFN_WakeByAddressAll)GetProcAddress(mod, "WakeByAddressAll");
        if (p_wait != NULL && p_single != NULL && p_all != NULL) {
            g_pfn_WaitOnAddress = p_wait;
            g_pfn_WakeByAddressSingle = p_single;
            g_pfn_WakeByAddressAll = p_all;
        }
    }
    return FLUXA_TRUE;
}

#define FLUXA_WAIT_BUCKETS 64u

typedef struct _FLUXA_WAIT_NODE {
    const volatile void*      addr;
    FLUXA_CONDITION_VARIABLE  cv;
    int                       woken;
    struct _FLUXA_WAIT_NODE*  prev;
    struct _FLUXA_WAIT_NODE*  next;
} FLUXA_WAIT_NODE;

typedef struct _FLUXA_WAIT_BUCKET {
    FLUXA_SRWLOCK    lock;
    FLUXA_WAIT_NODE* head;
} FLUXA_WAIT_BUCKET;

static FLUXA_WAIT_BUCKET g_wait_buckets[FLUXA_WAIT_BUCKETS];

static FLUXA_WAIT_BUCKET* fluxa_wait_bucket_for(const volatile void* addr) {
    uintptr_t v = (uintptr_t)addr;
    /* Mix address bits across cache lines and pointer alignments */
    uintptr_t h = (v >> 2) ^ (v >> 8) ^ (v >> 14);
    return &g_wait_buckets[h & (FLUXA_WAIT_BUCKETS - 1u)];
}

static FLUXA_BOOL fluxa_values_equal(const volatile void* addr, const void* cmp, size_t size) {
    switch (size) {
        case 1:
            return (*(const volatile uint8_t*)addr) == (*(const uint8_t*)cmp);
        case 2:
            return (*(const volatile uint16_t*)addr) == (*(const uint16_t*)cmp);
        case 4:
            return (*(const volatile uint32_t*)addr) == (*(const uint32_t*)cmp);
        case 8:
            return (*(const volatile uint64_t*)addr) == (*(const uint64_t*)cmp);
        default:
            return FLUXA_FALSE;
    }
}

/* Exposed with C linkage for deterministic unit testing on Windows 10/11 hosts */
FLUXA_BOOL fluxa_win7_fallback_wait_on_address(
    volatile void* Address,
    void* CompareAddress,
    size_t AddressSize,
    FLUXA_DWORD dwMilliseconds
) {
    if (Address == NULL || CompareAddress == NULL ||
        (AddressSize != 1 && AddressSize != 2 && AddressSize != 4 && AddressSize != 8)) {
        SetLastError(FLUXA_ERROR_INVALID_PARAMETER);
        return FLUXA_FALSE;
    }

    FLUXA_WAIT_BUCKET* bucket = fluxa_wait_bucket_for(Address);
    AcquireSRWLockExclusive(&bucket->lock);

    if (!fluxa_values_equal(Address, CompareAddress, AddressSize)) {
        ReleaseSRWLockExclusive(&bucket->lock);
        return FLUXA_TRUE;
    }

    FLUXA_WAIT_NODE node;
    node.addr = Address;
    node.cv.Ptr = NULL;
    node.woken = 0;
    node.prev = NULL;
    node.next = bucket->head;
    if (bucket->head != NULL) {
        bucket->head->prev = &node;
    }
    bucket->head = &node;

    FLUXA_BOOL ok = SleepConditionVariableSRW(&node.cv, &bucket->lock, dwMilliseconds, 0);
    FLUXA_DWORD err = ok ? 0u : GetLastError();

    if (node.prev != NULL) {
        node.prev->next = node.next;
    } else {
        bucket->head = node.next;
    }
    if (node.next != NULL) {
        node.next->prev = node.prev;
    }

    ReleaseSRWLockExclusive(&bucket->lock);
    if (!ok) {
        SetLastError(err);
    }
    return ok;
}

void fluxa_win7_fallback_wake_single(void* Address) {
    if (Address == NULL) {
        return;
    }
    FLUXA_WAIT_BUCKET* bucket = fluxa_wait_bucket_for(Address);
    AcquireSRWLockExclusive(&bucket->lock);
    for (FLUXA_WAIT_NODE* n = bucket->head; n != NULL; n = n->next) {
        if (n->addr == Address && !n->woken) {
            n->woken = 1;
            WakeConditionVariable(&n->cv);
            break;
        }
    }
    ReleaseSRWLockExclusive(&bucket->lock);
}

void fluxa_win7_fallback_wake_all(void* Address) {
    if (Address == NULL) {
        return;
    }
    FLUXA_WAIT_BUCKET* bucket = fluxa_wait_bucket_for(Address);
    AcquireSRWLockExclusive(&bucket->lock);
    for (FLUXA_WAIT_NODE* n = bucket->head; n != NULL; n = n->next) {
        if (n->addr == Address && !n->woken) {
            n->woken = 1;
            WakeConditionVariable(&n->cv);
        }
    }
    ReleaseSRWLockExclusive(&bucket->lock);
}

FLUXA_BOOL FLUXA_WINAPI WaitOnAddress(
    volatile void* Address,
    void* CompareAddress,
    size_t AddressSize,
    FLUXA_DWORD dwMilliseconds
) {
    InitOnceExecuteOnce(&g_synch_once, fluxa_init_synch, NULL, NULL);
    if (g_pfn_WaitOnAddress != NULL) {
        return g_pfn_WaitOnAddress(Address, CompareAddress, AddressSize, dwMilliseconds);
    }
    return fluxa_win7_fallback_wait_on_address(Address, CompareAddress, AddressSize, dwMilliseconds);
}

void FLUXA_WINAPI WakeByAddressSingle(void* Address) {
    InitOnceExecuteOnce(&g_synch_once, fluxa_init_synch, NULL, NULL);
    if (g_pfn_WakeByAddressSingle != NULL) {
        g_pfn_WakeByAddressSingle(Address);
        return;
    }
    fluxa_win7_fallback_wake_single(Address);
}

void FLUXA_WINAPI WakeByAddressAll(void* Address) {
    InitOnceExecuteOnce(&g_synch_once, fluxa_init_synch, NULL, NULL);
    if (g_pfn_WakeByAddressAll != NULL) {
        g_pfn_WakeByAddressAll(Address);
        return;
    }
    fluxa_win7_fallback_wake_all(Address);
}

/* =========================================================================
 * 2. ProcessPrng (Win8/10+ bcryptprimitives.dll -> advapi32!SystemFunction036)
 * ========================================================================= */
typedef FLUXA_BOOL (FLUXA_WINAPI *PFN_ProcessPrng)(uint8_t*, size_t);
typedef uint8_t    (FLUXA_WINAPI *PFN_RtlGenRandom)(void*, FLUXA_ULONG);

static FLUXA_INIT_ONCE g_prng_once = { NULL };
static PFN_ProcessPrng  g_pfn_ProcessPrng = NULL;
static PFN_RtlGenRandom g_pfn_RtlGenRandom = NULL;

static FLUXA_BOOL FLUXA_WINAPI fluxa_init_prng(FLUXA_INIT_ONCE* once, void* param, void** ctx) {
    (void)once;
    (void)param;
    (void)ctx;
    FLUXA_HMODULE mod = fluxa_load_system32_dll(L"bcryptprimitives.dll");
    if (mod != NULL) {
        g_pfn_ProcessPrng = (PFN_ProcessPrng)GetProcAddress(mod, "ProcessPrng");
    }
    FLUXA_HMODULE advapi = GetModuleHandleW(L"advapi32.dll");
    if (advapi == NULL) {
        advapi = fluxa_load_system32_dll(L"advapi32.dll");
    }
    if (advapi != NULL) {
        g_pfn_RtlGenRandom = (PFN_RtlGenRandom)GetProcAddress(advapi, "SystemFunction036");
    }
    return FLUXA_TRUE;
}

FLUXA_BOOL fluxa_win7_fallback_process_prng(uint8_t* pbData, size_t cbData) {
    if (cbData == 0) {
        return FLUXA_TRUE;
    }
    if (pbData == NULL) {
        SetLastError(FLUXA_ERROR_INVALID_PARAMETER);
        return FLUXA_FALSE;
    }
    InitOnceExecuteOnce(&g_prng_once, fluxa_init_prng, NULL, NULL);
    if (g_pfn_RtlGenRandom == NULL) {
        return FLUXA_FALSE;
    }
    size_t offset = 0;
    while (offset < cbData) {
        size_t rem = cbData - offset;
        FLUXA_ULONG chunk = rem > 0x7FFFFFFFu ? 0x7FFFFFFFu : (FLUXA_ULONG)rem;
        if (!g_pfn_RtlGenRandom(pbData + offset, chunk)) {
            return FLUXA_FALSE;
        }
        offset += (size_t)chunk;
    }
    return FLUXA_TRUE;
}

FLUXA_BOOL FLUXA_WINAPI ProcessPrng(uint8_t* pbData, size_t cbData) {
    InitOnceExecuteOnce(&g_prng_once, fluxa_init_prng, NULL, NULL);
    if (g_pfn_ProcessPrng != NULL) {
        return g_pfn_ProcessPrng(pbData, cbData);
    }
    return fluxa_win7_fallback_process_prng(pbData, cbData);
}

/* =========================================================================
 * 3. GetSystemTimePreciseAsFileTime (Win8+ kernel32 -> GetSystemTimeAsFileTime)
 * ========================================================================= */
typedef void (FLUXA_WINAPI *PFN_GetSystemTimePreciseAsFileTime)(FLUXA_FILETIME*);

static FLUXA_INIT_ONCE g_time_once = { NULL };
static PFN_GetSystemTimePreciseAsFileTime g_pfn_PreciseTime = NULL;

static FLUXA_BOOL FLUXA_WINAPI fluxa_init_time(FLUXA_INIT_ONCE* once, void* param, void** ctx) {
    (void)once;
    (void)param;
    (void)ctx;
    FLUXA_HMODULE k32 = GetModuleHandleW(L"kernel32.dll");
    if (k32 != NULL) {
        g_pfn_PreciseTime = (PFN_GetSystemTimePreciseAsFileTime)GetProcAddress(
            k32, "GetSystemTimePreciseAsFileTime"
        );
    }
    return FLUXA_TRUE;
}

void fluxa_win7_fallback_precise_time(FLUXA_FILETIME* lpSystemTimeAsFileTime) {
    GetSystemTimeAsFileTime(lpSystemTimeAsFileTime);
}

void FLUXA_WINAPI GetSystemTimePreciseAsFileTime(FLUXA_FILETIME* lpSystemTimeAsFileTime) {
    InitOnceExecuteOnce(&g_time_once, fluxa_init_time, NULL, NULL);
    if (g_pfn_PreciseTime != NULL) {
        g_pfn_PreciseTime(lpSystemTimeAsFileTime);
        return;
    }
    fluxa_win7_fallback_precise_time(lpSystemTimeAsFileTime);
}

/* =========================================================================
 * 4. CoCreateFreeThreadedMarshaler / CoTaskMemAlloc / CoTaskMemFree
 *    (Eliminates Win8+ combase.dll by resolving from ole32.dll on Win7–Win11)
 * ========================================================================= */
typedef FLUXA_HRESULT (FLUXA_WINAPI *PFN_CoCreateFreeThreadedMarshaler)(void*, void**);
typedef void*         (FLUXA_WINAPI *PFN_CoTaskMemAlloc)(size_t);
typedef void          (FLUXA_WINAPI *PFN_CoTaskMemFree)(void*);

static FLUXA_INIT_ONCE g_ole32_once = { NULL };
static PFN_CoCreateFreeThreadedMarshaler g_pfn_CoCreateFTM = NULL;
static PFN_CoTaskMemAlloc                g_pfn_CoTaskMemAlloc = NULL;
static PFN_CoTaskMemFree                 g_pfn_CoTaskMemFree = NULL;

static FLUXA_BOOL FLUXA_WINAPI fluxa_init_ole32(FLUXA_INIT_ONCE* once, void* param, void** ctx) {
    (void)once;
    (void)param;
    (void)ctx;
    FLUXA_HMODULE ole32 = GetModuleHandleW(L"ole32.dll");
    if (ole32 == NULL) {
        ole32 = fluxa_load_system32_dll(L"ole32.dll");
    }
    if (ole32 != NULL) {
        g_pfn_CoCreateFTM = (PFN_CoCreateFreeThreadedMarshaler)GetProcAddress(
            ole32, "CoCreateFreeThreadedMarshaler"
        );
        g_pfn_CoTaskMemAlloc = (PFN_CoTaskMemAlloc)GetProcAddress(ole32, "CoTaskMemAlloc");
        g_pfn_CoTaskMemFree  = (PFN_CoTaskMemFree)GetProcAddress(ole32, "CoTaskMemFree");
    }
    return FLUXA_TRUE;
}

FLUXA_HRESULT FLUXA_WINAPI CoCreateFreeThreadedMarshaler(void* punkOuter, void** ppunkMarshal) {
    InitOnceExecuteOnce(&g_ole32_once, fluxa_init_ole32, NULL, NULL);
    if (g_pfn_CoCreateFTM != NULL) {
        return g_pfn_CoCreateFTM(punkOuter, ppunkMarshal);
    }
    if (ppunkMarshal != NULL) {
        *ppunkMarshal = NULL;
    }
    return (FLUXA_HRESULT)0x80004001L; /* E_NOTIMPL */
}

void* FLUXA_WINAPI CoTaskMemAlloc(size_t cb) {
    InitOnceExecuteOnce(&g_ole32_once, fluxa_init_ole32, NULL, NULL);
    if (g_pfn_CoTaskMemAlloc != NULL) {
        return g_pfn_CoTaskMemAlloc(cb);
    }
    return NULL;
}

void FLUXA_WINAPI CoTaskMemFree(void* pv) {
    if (pv == NULL) {
        return;
    }
    InitOnceExecuteOnce(&g_ole32_once, fluxa_init_ole32, NULL, NULL);
    if (g_pfn_CoTaskMemFree != NULL) {
        g_pfn_CoTaskMemFree(pv);
    }
}

/* =========================================================================
 * 5. RoOriginateErrorW (Eliminates Win8+ api-ms-win-core-winrt-error-l1-1-0.dll)
 * ========================================================================= */
typedef FLUXA_BOOL (FLUXA_WINAPI *PFN_RoOriginateErrorW)(FLUXA_HRESULT, uint32_t, const FLUXA_WCHAR*);

static FLUXA_INIT_ONCE g_ro_once = { NULL };
static PFN_RoOriginateErrorW g_pfn_RoOriginateErrorW = NULL;

static FLUXA_BOOL FLUXA_WINAPI fluxa_init_ro(FLUXA_INIT_ONCE* once, void* param, void** ctx) {
    (void)once;
    (void)param;
    (void)ctx;
    FLUXA_HMODULE combase = fluxa_load_system32_dll(L"combase.dll");
    if (combase != NULL) {
        g_pfn_RoOriginateErrorW = (PFN_RoOriginateErrorW)GetProcAddress(combase, "RoOriginateErrorW");
    }
    return FLUXA_TRUE;
}

FLUXA_BOOL FLUXA_WINAPI RoOriginateErrorW(
    FLUXA_HRESULT error,
    uint32_t cchMax,
    const FLUXA_WCHAR* message
) {
    InitOnceExecuteOnce(&g_ro_once, fluxa_init_ro, NULL, NULL);
    if (g_pfn_RoOriginateErrorW != NULL) {
        return g_pfn_RoOriginateErrorW(error, cchMax, message);
    }
    return FLUXA_FALSE;
}

/* =========================================================================
 * 6. EventSetInformation (Win8+ advapi32.dll -> ERROR_NOT_SUPPORTED on Win7)
 * ========================================================================= */
typedef FLUXA_ULONG (FLUXA_WINAPI *PFN_EventSetInformation)(uint64_t, uint32_t, void*, FLUXA_ULONG);

static FLUXA_INIT_ONCE g_etw_once = { NULL };
static PFN_EventSetInformation g_pfn_EventSetInformation = NULL;

static FLUXA_BOOL FLUXA_WINAPI fluxa_init_etw(FLUXA_INIT_ONCE* once, void* param, void** ctx) {
    (void)once;
    (void)param;
    (void)ctx;
    FLUXA_HMODULE advapi = GetModuleHandleW(L"advapi32.dll");
    if (advapi == NULL) {
        advapi = fluxa_load_system32_dll(L"advapi32.dll");
    }
    if (advapi != NULL) {
        g_pfn_EventSetInformation = (PFN_EventSetInformation)GetProcAddress(
            advapi, "EventSetInformation"
        );
    }
    return FLUXA_TRUE;
}

FLUXA_ULONG FLUXA_WINAPI EventSetInformation(
    uint64_t RegHandle,
    uint32_t InformationClass,
    void* EventInformation,
    FLUXA_ULONG InformationLength
) {
    InitOnceExecuteOnce(&g_etw_once, fluxa_init_etw, NULL, NULL);
    if (g_pfn_EventSetInformation != NULL) {
        return g_pfn_EventSetInformation(
            RegHandle, InformationClass, EventInformation, InformationLength
        );
    }
    return FLUXA_ERROR_NOT_SUPPORTED;
}

/* =========================================================================
 * 7. crypt32!CertGetCertificateChain & CertCreateCertificateChainEngine
 *    Guards rustls-platform-verifier Win8 cbSize structs on Windows 7 SP1
 * ========================================================================= */
typedef struct _FLUXA_CTL_USAGE {
    uint32_t cUsageIdentifier;
    char**   rgpszUsageIdentifier;
} FLUXA_CTL_USAGE;

typedef struct _FLUXA_CERT_USAGE_MATCH {
    uint32_t        dwType;
    FLUXA_CTL_USAGE Usage;
} FLUXA_CERT_USAGE_MATCH;

typedef struct _FLUXA_CERT_CHAIN_PARA_WIN7 {
    uint32_t               cbSize;
    FLUXA_CERT_USAGE_MATCH RequestedUsage;
    FLUXA_CERT_USAGE_MATCH RequestedIssuancePolicy;
    uint32_t               dwUrlRetrievalTimeout;
    int32_t                fCheckRevocationFreshnessTime;
    uint32_t               dwRevocationFreshnessTime;
    void*                  pftCacheResync;
} FLUXA_CERT_CHAIN_PARA_WIN7;

typedef struct _FLUXA_CERT_CHAIN_ENGINE_CONFIG_WIN7 {
    uint32_t cbSize;
    void*    hRestrictedRoot;
    void*    hRestrictedTrust;
    void*    hRestrictedOther;
    uint32_t cAdditionalStore;
    void**   rghAdditionalStore;
    uint32_t dwFlags;
    uint32_t dwUrlRetrievalTimeout;
    uint32_t MaximumCachedCertificates;
    uint32_t CycleDetectionModulus;
    void*    hExclusiveRoot;
    void*    hExclusiveTrustedPeople;
} FLUXA_CERT_CHAIN_ENGINE_CONFIG_WIN7;

typedef FLUXA_BOOL (FLUXA_WINAPI *PFN_CertGetCertificateChain)(
    void*, const void*, void*, void*, const void*, FLUXA_DWORD, void*, void**
);
typedef FLUXA_BOOL (FLUXA_WINAPI *PFN_CertCreateCertificateChainEngine)(
    const void*, void**
);

static FLUXA_INIT_ONCE g_crypt32_once = { NULL };
static PFN_CertGetCertificateChain          g_pfn_CertGetCertificateChain = NULL;
static PFN_CertCreateCertificateChainEngine g_pfn_CertCreateCertificateChainEngine = NULL;

static FLUXA_BOOL FLUXA_WINAPI fluxa_init_crypt32(FLUXA_INIT_ONCE* once, void* param, void** ctx) {
    (void)once;
    (void)param;
    (void)ctx;
    FLUXA_HMODULE c32 = GetModuleHandleW(L"crypt32.dll");
    if (c32 == NULL) {
        c32 = fluxa_load_system32_dll(L"crypt32.dll");
    }
    if (c32 != NULL) {
        g_pfn_CertGetCertificateChain = (PFN_CertGetCertificateChain)GetProcAddress(
            c32, "CertGetCertificateChain"
        );
        g_pfn_CertCreateCertificateChainEngine = (PFN_CertCreateCertificateChainEngine)GetProcAddress(
            c32, "CertCreateCertificateChainEngine"
        );
    }
    return FLUXA_TRUE;
}

/* Exposed for unit-testing exact architecture-matched struct clamping on x64 and x86 */
uint32_t fluxa_win7_cert_chain_para_size(void) {
    return (uint32_t)sizeof(FLUXA_CERT_CHAIN_PARA_WIN7);
}

uint32_t fluxa_win7_cert_chain_engine_config_size(void) {
    return (uint32_t)sizeof(FLUXA_CERT_CHAIN_ENGINE_CONFIG_WIN7);
}

FLUXA_BOOL FLUXA_WINAPI CertGetCertificateChain(
    void* hChainEngine,
    const void* pCertContext,
    void* pTime,
    void* hAdditionalStore,
    const void* pChainPara,
    FLUXA_DWORD dwFlags,
    void* pvReserved,
    void** ppChainContext
) {
    InitOnceExecuteOnce(&g_crypt32_once, fluxa_init_crypt32, NULL, NULL);
    if (g_pfn_CertGetCertificateChain == NULL) {
        SetLastError(FLUXA_ERROR_NOT_SUPPORTED);
        return FLUXA_FALSE;
    }

    if (pChainPara != NULL && fluxa_is_win7_or_older()) {
        uint32_t caller_size = *(const uint32_t*)pChainPara;
        if (caller_size > (uint32_t)sizeof(FLUXA_CERT_CHAIN_PARA_WIN7)) {
            FLUXA_CERT_CHAIN_PARA_WIN7 win7_para;
            memcpy(&win7_para, pChainPara, sizeof(win7_para));
            win7_para.cbSize = (uint32_t)sizeof(win7_para);
            return g_pfn_CertGetCertificateChain(
                hChainEngine, pCertContext, pTime, hAdditionalStore,
                &win7_para, dwFlags, pvReserved, ppChainContext
            );
        }
    }

    return g_pfn_CertGetCertificateChain(
        hChainEngine, pCertContext, pTime, hAdditionalStore,
        pChainPara, dwFlags, pvReserved, ppChainContext
    );
}

FLUXA_BOOL FLUXA_WINAPI CertCreateCertificateChainEngine(
    const void* pConfig,
    void** phChainEngine
) {
    InitOnceExecuteOnce(&g_crypt32_once, fluxa_init_crypt32, NULL, NULL);
    if (g_pfn_CertCreateCertificateChainEngine == NULL) {
        SetLastError(FLUXA_ERROR_NOT_SUPPORTED);
        return FLUXA_FALSE;
    }

    if (pConfig != NULL && fluxa_is_win7_or_older()) {
        uint32_t caller_size = *(const uint32_t*)pConfig;
        if (caller_size > (uint32_t)sizeof(FLUXA_CERT_CHAIN_ENGINE_CONFIG_WIN7)) {
            FLUXA_CERT_CHAIN_ENGINE_CONFIG_WIN7 win7_cfg;
            memcpy(&win7_cfg, pConfig, sizeof(win7_cfg));
            win7_cfg.cbSize = (uint32_t)sizeof(win7_cfg);
            return g_pfn_CertCreateCertificateChainEngine(&win7_cfg, phChainEngine);
        }
    }

    return g_pfn_CertCreateCertificateChainEngine(pConfig, phChainEngine);
}

/* =========================================================================
 * Indirect IAT pointer symbols (__imp_<Name>) for x64 (_M_X64).
 * (On x86 _M_IX86, strong __imp__<Name>@<N> symbols are emitted by
 *  win7_thunk_x86_iat.asm via MASM ml.exe so link.exe overrides every
 *  windows-targets / SDK import library entry unconditionally.)
 * ========================================================================= */
#if defined(_M_X64) || defined(_M_AMD64)
const void* const __imp_WaitOnAddress                    = (const void*)&WaitOnAddress;
const void* const __imp_WakeByAddressSingle              = (const void*)&WakeByAddressSingle;
const void* const __imp_WakeByAddressAll                 = (const void*)&WakeByAddressAll;
const void* const __imp_ProcessPrng                      = (const void*)&ProcessPrng;
const void* const __imp_GetSystemTimePreciseAsFileTime   = (const void*)&GetSystemTimePreciseAsFileTime;
const void* const __imp_CoCreateFreeThreadedMarshaler    = (const void*)&CoCreateFreeThreadedMarshaler;
const void* const __imp_CoTaskMemAlloc                   = (const void*)&CoTaskMemAlloc;
const void* const __imp_CoTaskMemFree                    = (const void*)&CoTaskMemFree;
const void* const __imp_RoOriginateErrorW                = (const void*)&RoOriginateErrorW;
const void* const __imp_EventSetInformation              = (const void*)&EventSetInformation;
const void* const __imp_CertGetCertificateChain          = (const void*)&CertGetCertificateChain;
const void* const __imp_CertCreateCertificateChainEngine = (const void*)&CertCreateCertificateChainEngine;
#endif

#endif /* _WIN32 && _MSC_VER */
