// Common ARMv5 context switch for every priority executor. No application roles.
.syntax unified
.arch armv5te
.arm
.section .text.executor_context,"ax",%progbits
.balign 4
.equ CONTEXT_STACK_TOP,0
.equ CONTEXT_RETURN_PC,4
.equ SAVED_FRAME_PC,56
.equ SAVED_FRAME_BYTES,64
.global platform_executor_trampoline
.type platform_executor_trampoline,%function
platform_executor_trampoline:
    // IRQ return enters here with I=1. Save all SVC registers before using them.
    // The padding keeps the old stack 8-byte aligned for the first Rust call.
    sub sp,sp,#SAVED_FRAME_BYTES
    stmia sp,{r0-r12,lr}
    mov r4,sp
    // An IRQ can interrupt a prologue with SP only 4-byte aligned. Align the
    // temporary call stack without losing the exact original SP held by r4.
    bic sp,sp,#7
    bl platform_executor_context
    ldr r1,[r0,#CONTEXT_RETURN_PC]
    str r1,[r4,#SAVED_FRAME_PC]
    ldr sp,[r0,#CONTEXT_STACK_TOP]
    // Only now may a higher priority interrupt this executor on its own stack.
    mrs r0,cpsr
    bic r0,r0,#0x80
    msr cpsr_c,r0
    bl platform_executor_poll
    // Release admission and restore context as one IRQ-masked transition.
    mrs r0,cpsr
    orr r0,r0,#0x80
    msr cpsr_c,r0
    bl platform_executor_finish
    msr spsr_cxsf,r0
    add sp,r4,#SAVED_FRAME_BYTES
    // No writeback: r4 itself is restored, and SP already points above padding.
    ldmia r4,{r0-r12,lr,pc}^
.size platform_executor_trampoline,.-platform_executor_trampoline
.ltorg
.section .note.GNU-stack,"",%progbits
