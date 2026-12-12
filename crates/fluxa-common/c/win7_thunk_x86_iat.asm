; Fluxa Download Manager — Strong x86 (__stdcall) IAT pointer symbols for win7_thunk.c
; Assembled only for i686-pc-windows-msvc via ml.exe (/coff) and linked directly as an .obj
; ahead of Windows SDK / windows-targets import libraries.

.model flat

EXTERN _WaitOnAddress@16:PROC
EXTERN _WakeByAddressSingle@4:PROC
EXTERN _WakeByAddressAll@4:PROC
EXTERN _ProcessPrng@8:PROC
EXTERN _GetSystemTimePreciseAsFileTime@4:PROC
EXTERN _CoCreateFreeThreadedMarshaler@8:PROC
EXTERN _CoTaskMemAlloc@4:PROC
EXTERN _CoTaskMemFree@4:PROC
EXTERN _RoOriginateErrorW@12:PROC
EXTERN _EventSetInformation@20:PROC
EXTERN _CertGetCertificateChain@32:PROC
EXTERN _CertCreateCertificateChainEngine@8:PROC

PUBLIC __imp__WaitOnAddress@16
PUBLIC __imp__WakeByAddressSingle@4
PUBLIC __imp__WakeByAddressAll@4
PUBLIC __imp__ProcessPrng@8
PUBLIC __imp__GetSystemTimePreciseAsFileTime@4
PUBLIC __imp__CoCreateFreeThreadedMarshaler@8
PUBLIC __imp__CoTaskMemAlloc@4
PUBLIC __imp__CoTaskMemFree@4
PUBLIC __imp__RoOriginateErrorW@12
PUBLIC __imp__EventSetInformation@20
PUBLIC __imp__CertGetCertificateChain@32
PUBLIC __imp__CertCreateCertificateChainEngine@8

.const
__imp__WaitOnAddress@16                    DD _WaitOnAddress@16
__imp__WakeByAddressSingle@4               DD _WakeByAddressSingle@4
__imp__WakeByAddressAll@4                  DD _WakeByAddressAll@4
__imp__ProcessPrng@8                       DD _ProcessPrng@8
__imp__GetSystemTimePreciseAsFileTime@4    DD _GetSystemTimePreciseAsFileTime@4
__imp__CoCreateFreeThreadedMarshaler@8     DD _CoCreateFreeThreadedMarshaler@8
__imp__CoTaskMemAlloc@4                    DD _CoTaskMemAlloc@4
__imp__CoTaskMemFree@4                     DD _CoTaskMemFree@4
__imp__RoOriginateErrorW@12                DD _RoOriginateErrorW@12
__imp__EventSetInformation@20              DD _EventSetInformation@20
__imp__CertGetCertificateChain@32          DD _CertGetCertificateChain@32
__imp__CertCreateCertificateChainEngine@8  DD _CertCreateCertificateChainEngine@8

END
