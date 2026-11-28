/*
 * api-ms-win-core-winrt-error-l1-1-0.dll for Windows 7.
 * Windows 7 has no WinRT error API. The `windows-core` crate calls
 * RoOriginateErrorW only to attach extra debug text to an error.
 * This stub does nothing and returns FALSE, which means "no extra text".
 * Windows 8 and later resolve api-ms-win-* names as API sets and ignore this file.
 */
typedef int BOOL;
typedef long HRESULT;
typedef void *HSTRING;

__declspec(dllexport) BOOL RoOriginateErrorW(HRESULT error, unsigned int length, const unsigned short *message)
{
    (void)error;
    (void)length;
    (void)message;
    return 0;
}

/* The DLL has no C runtime, so it needs its own entry point. */
int __stdcall DllMain(void *instance, unsigned long reason, void *reserved)
{
    (void)instance;
    (void)reason;
    (void)reserved;
    return 1;
}
