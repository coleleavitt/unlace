# API-hash fixtures for option apihash (crates/unlace-cli/tests/apihash_cli.rs).
# Build: as hashes.s -o hashes.o && ld -e f -o hashes_x86_64 hashes.o
#   f: DJB2 loop (imul by 33), then compares with djb2("LoadLibraryA") and djb2("NtQueryInformationProcess")
#   g: ROR13 loop, then a compare with ror13("GetProcAddress")
#   h: bitwise CRC-32 (and with 0xEDB88320), then a compare with crc32("CreateThread")
.intel_syntax noprefix
.text
.globl f
.type f,@function
f:
 mov eax, 5381
 movzx edx, byte ptr [rdi]
 test dl, dl
 je 2f
1:
 imul eax, eax, 33
 add eax, edx
 inc rdi
 movzx edx, byte ptr [rdi]
 test dl, dl
 jne 1b
2:
 cmp eax, 0x5fbff0fb
 je 3f
 cmp eax, 0xd034fc62
 je 3f
 xor eax, eax
 ret
3:
 mov eax, 1
 ret
.globl g
.type g,@function
g:
 xor eax, eax
 movzx edx, byte ptr [rdi]
 test dl, dl
 je 2f
1:
 ror eax, 13
 add eax, edx
 inc rdi
 movzx edx, byte ptr [rdi]
 test dl, dl
 jne 1b
2:
 cmp eax, 0x7c0dfcaa
 sete al
 movzx eax, al
 ret
.globl h
.type h,@function
h:
 mov eax, 0xffffffff
 mov ecx, 8
 xor eax, edi
1:
 mov edx, eax
 shr eax, 1
 and edx, 1
 neg edx
 and edx, 0xEDB88320
 xor eax, edx
 dec ecx
 jnz 1b
 not eax
 cmp eax, 0x906a06b0
 sete al
 movzx eax, al
 ret
.globl NtQueryInformationProcess
.type NtQueryInformationProcess,@function
NtQueryInformationProcess:
 ret
