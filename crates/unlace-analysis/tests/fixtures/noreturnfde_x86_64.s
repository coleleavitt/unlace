.intel_syntax noprefix
.text
# fatal's FDE ends right after the call, as a compiler's does after a call it
# knows does not return; unlace cannot know `mydie` never returns.
.globl fatal
.hidden fatal
.type fatal,@function
fatal:
  .cfi_startproc
  call mydie@PLT
  .cfi_endproc
.size fatal, .-fatal
  .p2align 4
.globl g
.type g,@function
g:
  .cfi_startproc
  test edi, edi
  jne 1f
  call fatal
1:
  lea eax, [rdi+1]
  ret
  .cfi_endproc
.size g, .-g
  .p2align 4
# keeps also ends at a call to mydie, but returns on its other path.
.globl keeps
.hidden keeps
.type keeps,@function
keeps:
  .cfi_startproc
  test edi, edi
  je 2f
  mov eax, 1
  ret
2:
  call mydie@PLT
  .cfi_endproc
.size keeps, .-keeps
  .p2align 4
.globl h
.type h,@function
h:
  .cfi_startproc
  test edi, edi
  jne 3f
  call keeps
3:
  lea eax, [rdi+2]
  ret
  .cfi_endproc
.size h, .-h
