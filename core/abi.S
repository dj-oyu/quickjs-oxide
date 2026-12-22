// Relocation-free A53 caller fragment. x9 points to an aligned Site, x10 to
// the JS function + arguments, x11 to the invalidation epoch, x4 to C poll.
// State in x19. x0 = 0 miss / -1 interrupt / positive unboxed result.
.text
    ldr x6,[x11]
    ldr x7,[x9]
    cmp x6,x7
    b.ne miss
    .irp off,0,8,16,24,32
        ldr x6,[x10,#\off]
        ldr x7,[x9,#(8+\off)]
        cmp x6,x7
        b.ne miss
    .endr
    ldr x12,[x19,#16]
    ldr w6,[x12]
    cmp w6,#1
    b.ls miss
    sub w6,w6,#1
    str w6,[x12]
    ldr w0,[x10,#8]
    ldp x1,x2,[x9,#48]
    ldp x3,x5,[x9,#64]
    ldr x6,[x9,#80]
    add x6,x6,#1
    str x6,[x9,#80]
    bl add_leaf
    b done
miss:
    mov x0,#0
    b done
done:

// Native signature (n, dst, lhs, rhs, poll, stride) -> n.
// Save LR and used nonvolatile registers. No VM frame, no JS/GC re-entry.
add_leaf:
    stp x29,x30,[sp,#-64]!
    mov x29,sp
    stp x20,x21,[sp,#16]
    stp x22,x23,[sp,#32]
    stp x24,x25,[sp,#48]
    mov x20,x0
    mov x21,x1
    mov x22,x2
    mov x23,x3
    mov x24,x4
    mov x25,x0
    cmp x5,#8
    b.eq doubles
.macro fix reg
    cmhs v0.2d,v\reg\().2d,v6.2d
    bit v\reg\().16b,v7.16b,v0.16b
.endm
.macro work fp,lanes
chunk\@:
    mov x8,#256
    cmp x20,x8
    csel x8,x20,x8,lo
    sub x20,x20,x8
.if \fp
    movz x7,#0xfff9,lsl #48
    dup v6.2d,x7
    movz x7,#0x7ff8,lsl #48
    dup v7.2d,x7
.endif
    subs x8,x8,#\lanes
    b.lo tail\@
loop\@:
    ld1 {v16.16b-v19.16b},[x22],#64
    ld1 {v20.16b-v23.16b},[x23],#64
    .irp i,16,17,18,19
        .if \fp
            fix \i
        .endif
    .endr
.if \fp
    fix 20
    fix 21
    fix 22
    fix 23
    fadd v16.2d,v16.2d,v20.2d
    fadd v17.2d,v17.2d,v21.2d
    fadd v18.2d,v18.2d,v22.2d
    fadd v19.2d,v19.2d,v23.2d
    fix 16
    fix 17
    fix 18
    fix 19
.else
    add v16.4s,v16.4s,v20.4s
    add v17.4s,v17.4s,v21.4s
    add v18.4s,v18.4s,v22.4s
    add v19.4s,v19.4s,v23.4s
.endif
    st1 {v16.16b-v19.16b},[x21],#64
    subs x8,x8,#\lanes
    b.hs loop\@
tail\@:
    add x8,x8,#\lanes
    cbz x8,next\@
scalar\@:
.if \fp
    ldr d16,[x22],#8
    ldr d20,[x23],#8
    fix 16
    fix 20
    fadd d16,d16,d20
    fix 16
    str d16,[x21],#8
.else
    ldr w6,[x22],#4
    ldr w7,[x23],#4
    add w6,w6,w7
    str w6,[x21],#4
.endif
    subs x8,x8,#1
    b.ne scalar\@
next\@:
    cbz x20,success
    blr x24
    cbz w0,chunk\@
    mov x0,#-1
    b finish
.endm
    work 0,16
doubles:
    work 1,8
success:
    mov x0,x25
finish:
    ldp x24,x25,[sp,#48]
    ldp x22,x23,[sp,#32]
    ldp x20,x21,[sp,#16]
    ldp x29,x30,[sp],#64
    ret
