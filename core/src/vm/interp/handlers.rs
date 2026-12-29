// One ABI entry per opcode. Specialize the shared body with constant operands.
macro_rules! opcode_handlers {
 ($($name:ident,$func:ident,$jump:literal;)+) =>{
 fn select(op:Opcode)->Helper{match op{$(Opcode::$name=>$func,)+}}
 $(extern "C" fn $func(st:&mut State,index:usize,args:u64)->u32{
 if $jump || specialize(Opcode::$name) {
     execute_opcode::<true>(st,index,args,Opcode::$name,$jump)
 } else {
     shared(st,index,args,Opcode::$name,$jump)
 }
 })+
 }}
opcode_handlers! {
Nop,op_Nop,false;
Mov,op_Mov,false;
Swap,op_Swap,false;
LoadWide,op_LoadWide,false;
StoreWide,op_StoreWide,false;
LoadInt,op_LoadInt,false;
LoadConst,op_LoadConst,false;
LoadUndefined,op_LoadUndefined,false;
LoadNull,op_LoadNull,false;
LoadTrue,op_LoadTrue,false;
LoadFalse,op_LoadFalse,false;
LoadEmpty,op_LoadEmpty,false;
LoadFunction,op_LoadFunction,false;
CheckInit,op_CheckInit,false;
ThrowConstAssign,op_ThrowConstAssign,false;
Inc,op_Inc,false;
IncGetElem,op_IncGetElem,false;
Dec,op_Dec,false;
Neg,op_Neg,false;
Plus,op_Plus,false;
ToNumeric,op_ToNumeric,false;
BitNot,op_BitNot,false;
Not,op_Not,false;
TypeOf,op_TypeOf,false;
ToPropertyKey,op_ToPropertyKey,false;
ToPropertyKeyOf,op_ToPropertyKeyOf,false;
IsUndefinedOrNull,op_IsUndefinedOrNull,false;
IsUndefined,op_IsUndefined,false;
TypeOfIsUndefined,op_TypeOfIsUndefined,false;
IsNull,op_IsNull,false;
TypeOfIsFunction,op_TypeOfIsFunction,false;
Add,op_Add,false;
AddI,op_AddI,false;
Sub,op_Sub,false;
SubI,op_SubI,false;
Mul,op_Mul,false;
MulI,op_MulI,false;
Div,op_Div,false;
Mod,op_Mod,false;
Pow,op_Pow,false;
Shl,op_Shl,false;
ShlI,op_ShlI,false;
Sar,op_Sar,false;
SarI,op_SarI,false;
Shr,op_Shr,false;
ShrI,op_ShrI,false;
BitAnd,op_BitAnd,false;
BitAndI,op_BitAndI,false;
BitOr,op_BitOr,false;
BitOrI,op_BitOrI,false;
BitXor,op_BitXor,false;
BitXorI,op_BitXorI,false;
Lt,op_Lt,false;
Lte,op_Lte,false;
Gt,op_Gt,false;
Gte,op_Gte,false;
Eq,op_Eq,false;
Neq,op_Neq,false;
StrictEq,op_StrictEq,false;
StrictNeq,op_StrictNeq,false;
InstanceOf,op_InstanceOf,false;
In,op_In,false;
Jmp,op_Jmp,true;
JmpBack,op_JmpBack,true;
JTrue,op_JTrue,true;
JFalse,op_JFalse,true;
JUndefinedOrNull,op_JUndefinedOrNull,true;
Gosub,op_Gosub,true;
Ret,op_Ret,false;
JLt,op_JLt,true;
JLte,op_JLte,true;
JGt,op_JGt,true;
JGte,op_JGte,true;
JNlt,op_JNlt,true;
JNlte,op_JNlte,true;
JNgt,op_JNgt,true;
JNgte,op_JNgte,true;
JEq,op_JEq,true;
JNeq,op_JNeq,true;
JStrictEq,op_JStrictEq,true;
JStrictNeq,op_JStrictNeq,true;
JLtI,op_JLtI,true;
JLteI,op_JLteI,true;
JGtI,op_JGtI,true;
JGteI,op_JGteI,true;
JNltI,op_JNltI,true;
JNlteI,op_JNlteI,true;
JNgtI,op_JNgtI,true;
JNgteI,op_JNgteI,true;
JEqI,op_JEqI,true;
JNeqI,op_JNeqI,true;
JStrictEqI,op_JStrictEqI,true;
JStrictNeqI,op_JStrictNeqI,true;
GetField,op_GetField,false;
SetField,op_SetField,false;
DefineField,op_DefineField,false;
DeleteField,op_DeleteField,false;
GetElem,op_GetElem,false;
SetElem,op_SetElem,false;
DefineElem,op_DefineElem,false;
DeleteElem,op_DeleteElem,false;
GetGlobal,op_GetGlobal,false;
GetGlobalOrUndefined,op_GetGlobalOrUndefined,false;
SetGlobal,op_SetGlobal,false;
DefineGlobal,op_DefineGlobal,false;
DeclareGlobal,op_DeclareGlobal,false;
DeclareGlobalLet,op_DeclareGlobalLet,false;
DeclareGlobalConst,op_DeclareGlobalConst,false;
CheckGlobalVar,op_CheckGlobalVar,false;
CheckGlobalLexical,op_CheckGlobalLexical,false;
DeleteGlobal,op_DeleteGlobal,false;
NewCell,op_NewCell,false;
NewCellEmpty,op_NewCellEmpty,false;
CloseCell,op_CloseCell,false;
LoadCell,op_LoadCell,false;
StoreCell,op_StoreCell,false;
CheckCellInit,op_CheckCellInit,false;
LoadCaptured,op_LoadCaptured,false;
StoreCaptured,op_StoreCaptured,false;
DefineGetter,op_DefineGetter,false;
DefineSetter,op_DefineSetter,false;
NewSpill,op_NewSpill,false;
ClearCell,op_ClearCell,false;
LoadSlot,op_LoadSlot,false;
StoreSlot,op_StoreSlot,false;
NewArguments,op_NewArguments,false;
Rest,op_Rest,false;
LoadNewTarget,op_LoadNewTarget,false;
NewRegExp,op_NewRegExp,false;
NewArrayK,op_NewArrayK,false;
NewObjectLit,op_NewObjectLit,false;
InitField,op_InitField,false;
FinishObjectLit,op_FinishObjectLit,false;
ForInStart,op_ForInStart,false;
AppendSpread,op_AppendSpread,false;
ThrowInternal,op_ThrowInternal,false;
CheckCtor,op_CheckCtor,false;
LoadHomeObject,op_LoadHomeObject,false;
ToObject,op_ToObject,false;
SetProto,op_SetProto,false;
DefineMethod,op_DefineMethod,false;
DefineMethodComputed,op_DefineMethodComputed,false;
SetFunctionName,op_SetFunctionName,false;
ThrowType,op_ThrowType,false;
ThrowReference,op_ThrowReference,false;
ImportCall,op_ImportCall,false;
ConcatN,op_ConcatN,false;
IterStart,op_IterStart,false;
IterNext,op_IterNext,false;
IterClose,op_IterClose,false;
IterCloseThrow,op_IterCloseThrow,false;
IterCallNext,op_IterCallNext,false;
IterCall,op_IterCall,false;
IterCheckObject,op_IterCheckObject,false;
IterStartAsync,op_IterStartAsync,false;
IterNextRaw,op_IterNextRaw,false;
IterResult,op_IterResult,false;
MakeClass,op_MakeClass,false;
InstallFields,op_InstallFields,false;
InitFields,op_InitFields,false;
RunStaticInit,op_RunStaticInit,false;
CallStaticBlock,op_CallStaticBlock,false;
GetSuper,op_GetSuper,false;
GetSuperValue,op_GetSuperValue,false;
PutSuperValue,op_PutSuperValue,false;
InitDerived,op_InitDerived,false;
InitThis,op_InitThis,false;
InitThisCell,op_InitThisCell,false;
InitThisCaptured,op_InitThisCaptured,false;
CheckDerivedReturn,op_CheckDerivedReturn,false;
NewPrivateName,op_NewPrivateName,false;
SetHomeObject,op_SetHomeObject,false;
NamePrivateMethod,op_NamePrivateMethod,false;
GetPrivate,op_GetPrivate,false;
PutPrivate,op_PutPrivate,false;
DefinePrivate,op_DefinePrivate,false;
PrivateIn,op_PrivateIn,false;
GetPrivateMethod,op_GetPrivateMethod,false;
CallPrivateGetter,op_CallPrivateGetter,false;
CallPrivateSetter,op_CallPrivateSetter,false;
PrivateBrandIn,op_PrivateBrandIn,false;
CopyData,op_CopyData,false;
CopyDataExcluded,op_CopyDataExcluded,false;
GlobalRef,op_GlobalRef,false;
GetRef,op_GetRef,false;
PutRef,op_PutRef,false;
ForInNext,op_ForInNext,true;
NewObject,op_NewObject,false;
NewArray,op_NewArray,false;
MakeClosure,op_MakeClosure,false;
Call,op_Call,false;
CallMethod,op_CallMethod,false;
TailCall,op_TailCall,false;
TailCallMethod,op_TailCallMethod,false;
New,op_New,false;
CallSpread,op_CallSpread,false;
NewSpread,op_NewSpread,false;
Return,op_Return,false;
ReturnUndefined,op_ReturnUndefined,false;
Throw,op_Throw,false;
InitialYield,op_InitialYield,false;
AsyncStart,op_AsyncStart,false;
Yield,op_Yield,false;
YieldStar,op_YieldStar,false;
Await,op_Await,false;
}
// Resolve this policy at compile time. Keep less frequent operations on one
// shared path instead of cloning the whole interpreter into each ABI entry.
const fn specialize(op: Opcode) -> bool {
    use Opcode::*;
    matches!(op,
        LoadConst | LoadFunction | LoadCaptured | StoreCaptured
        | NewCell | NewCellEmpty | ClearCell | LoadCell | StoreCell | CheckCellInit
        | Inc | IncGetElem | Dec | Add | AddI | Sub | SubI | Mul | MulI
        | StrictEq | StrictNeq | Not | IsUndefinedOrNull | InstanceOf
        | GetField | SetField | DefineField | GetElem | SetElem | GetGlobal
        | GetPrivate | PutPrivate | DefinePrivate | GetPrivateMethod
        | NewObject | NewArray | NewObjectLit | InitField | FinishObjectLit
        | IterStart | IterNext | IterClose | InitFields | CheckCtor | Rest
        | MakeClosure | Call | CallMethod | New | Return | ReturnUndefined
    )
}

#[inline(never)]
fn shared(st: &mut State, index: usize, args: u64, opcode: Opcode, jump: bool) -> u32 {
    execute_opcode::<false>(st, index, args, opcode, jump)
}

#[inline(always)]
fn execute_opcode<const FAST: bool>(
    st: &mut State, index: usize, args: u64, opcode: Opcode, jump: bool,
) -> u32 {
    let insn = &Insn::new(
        opcode,
        args as u8,
        (args >> 8) as u8,
        (args >> 16) as u8,
        (args >> 32) as u32,
    );
    let base = top_frame(&st.cx.heap.vm.frames).base as usize;
    // Keep the opcode constant through the match. An outlined closure forces
    // every ABI entry to build a capture and dispatch the same opcode again.
    let flow = 'run: {
        let cx = &mut *st.cx;
        let unit = &*st.unit;

        let ic_base = unit.active_ic_base();
        let mut pc = index + 1;
        macro_rules! window {
            () => {
                window(&mut cx.heap.vm.registers, base)
            };
        }
        let mut regs: &mut Window = window!();
        macro_rules! reg {
            ($register:expr) => {
                regs[$register as usize]
            };
        }
        // Frames remain published for GC and backtraces. Read their fields when
        // needed instead of keeping a second full activation live across dispatch.
        macro_rules! current_frame {
            () => {
                top_frame(&cx.heap.vm.frames)
            };
        }
        // Writes a value computed from the heap, then continues.
        macro_rules! set {
            ($label:lifetime, $register:expr, $value:expr) => {{
                let value: Value = $value;
                regs = window!();
                regs[$register as usize] = value;
                break $label;
            }};
        }
        // Writes a slow path's result and continues, or evaluates to its throw.
        macro_rules! write {
            ($label:lifetime, $register:expr, $result:expr) => {
                match $result {
                    Ok(value) => set!($label, $register, value),
                    Err(throw) => Err(throw),
                }
            };
        }
        // Carry the operation from the opcode arm as a constant. A shared arm
        // first mapping Opcode to Arith leaves another hot jump-table dispatch.
        macro_rules! arith {
            ($label:lifetime, $insn:ident, $op:ident, $immediate:expr) => {{
                let $insn = *$insn;
                let x = reg!($insn.b);
                let y = if $immediate {
                    Value::int32($insn.int())
                } else {
                    reg!($insn.c)
                };
                if let Some(value) = arith_fast(Arith::$op, x, y) {
                    reg!($insn.a) = value;
                    break $label;
                }
                write!($label, $insn.a, arith_slow(cx, $insn.op, x, y))
            }};
        }

        // Every taken conditional back-edge polls too. Conversions finish before
        // polling, and an interrupt is attributed to the original branch PC.
        macro_rules! branch {
        ($failure:lifetime, $target:expr) => {{
            let target: usize = $target;
            if target < pc {
                let poll = &mut cx.heap.vm.poll;
                *poll -= 1;
                if *poll == 0 {
                    if let Err(throw) = error::poll_interrupts(cx) {
                        break $failure Err(throw);
                    }
                    pc = target;
                    break $failure Ok(());
                }
            }
            pc = target;
        }};
    }

        // Uncommon calls materialize the caller only for the helper's duration.
        macro_rules! called {
        ($dispatch:lifetime, $restore:lifetime, $insn:ident => $result:expr) => {{
            match $result {
                Called::Entered(next) => {
                    // The JIT resumes from the frame, unlike the oracle which reuses this owner.
                    drop(next);
                    break 'run Flow::Next(0);
                }
                Called::Value(value) => set!($dispatch, $insn.a, value),
                Called::Threw(throw) => Err(throw),
                Called::Exit(value) => break 'run Flow::End(Ok(value)),
                Called::Resume(resume) => break $restore resume,
            }
        }};
    }

        'dispatch: {
            let resume = 'restore: {
                let outcome: Result<(), Throw> = 'op: {
                    match opcode {
                        Opcode::Nop => break 'dispatch,
                        Opcode::Mov => {
                            reg!(insn.a) = reg!(insn.b);
                            break 'dispatch;
                        }
                        Opcode::Swap => {
                            regs.swap(insn.a as usize, insn.b as usize);
                            break 'dispatch;
                        }
                        Opcode::LoadWide => {
                            let value = cx.heap.vm.registers[base + insn.imm as usize];
                            set!('dispatch, insn.a, value)
                        }
                        Opcode::StoreWide => {
                            let value = reg!(insn.a);
                            cx.heap.vm.registers[base + insn.imm as usize] = value;
                            regs = window!();
                            break 'dispatch;
                        }
                        Opcode::LoadInt => {
                            reg!(insn.a) = Value::int32(insn.int());
                            break 'dispatch;
                        }
                        Opcode::LoadConst => {
                            let bytecode = current_frame!().bytecode;
                            let constants = cx.heap.payloads.bytecode.get(bytecode.index());
                            debug_assert!(insn.imm < constants.constant_count);
                            reg!(insn.a) = cx.heap.values.get(constants.constants, insn.imm);
                            break 'dispatch;
                        }
                        Opcode::LoadUndefined => {
                            reg!(insn.a) = Value::UNDEFINED;
                            break 'dispatch;
                        }
                        Opcode::LoadNull => {
                            reg!(insn.a) = Value::NULL;
                            break 'dispatch;
                        }
                        Opcode::LoadTrue => {
                            reg!(insn.a) = Value::TRUE;
                            break 'dispatch;
                        }
                        Opcode::LoadFalse => {
                            reg!(insn.a) = Value::FALSE;
                            break 'dispatch;
                        }
                        Opcode::LoadEmpty => {
                            reg!(insn.a) = Value::EMPTY;
                            break 'dispatch;
                        }
                        Opcode::LoadFunction => {
                            reg!(insn.a) = Value::object(current_frame!().function);
                            break 'dispatch;
                        }
                        Opcode::CheckInit => {
                            if !reg!(insn.a).is_empty() {
                                break 'dispatch;
                            }
                            Err(local_binding_error(cx, unit.resolve(*insn)))
                        }
                        Opcode::ThrowConstAssign => {
                            Err(local_binding_error(cx, unit.resolve(*insn)))
                        }
                        Opcode::Inc | Opcode::IncGetElem | Opcode::Dec => {
                            let x = reg!(insn.b);
                            let dec = opcode == Opcode::Dec;
                            if let Some(i) = x.as_int32()
                                && let Some(v) = i.checked_add(if dec { -1 } else { 1 })
                            {
                                reg!(insn.a) = Value::int32(v);
                                break 'dispatch;
                            }
                            if FAST {
                                return shared(st, index, args, opcode, jump);
                            }
                            let op = if dec { Unary::Dec } else { Unary::Inc };
                            write!('dispatch, insn.a, ops::unary(cx, op, x))
                        }
                        Opcode::Neg | Opcode::Plus | Opcode::ToNumeric | Opcode::BitNot => {
                            let x = reg!(insn.b);
                            if let Some(value) = unary_fast(insn.op, x) {
                                reg!(insn.a) = value;
                                break 'dispatch;
                            }
                            let op = match insn.op {
                                Opcode::Neg => Unary::Neg,
                                Opcode::Plus => Unary::Plus,
                                Opcode::ToNumeric => Unary::ToNumeric,
                                _ => Unary::BitNot,
                            };
                            write!('dispatch, insn.a, ops::unary(cx, op, x))
                        }
                        Opcode::Not => {
                            let x = reg!(insn.b);
                            if let Some(value) = x.as_bool() {
                                reg!(insn.a) = Value::bool(!value);
                                break 'dispatch;
                            }
                            set!('dispatch, insn.a, Value::bool(!ops::to_boolean(cx.heap, x)))
                        }
                        Opcode::TypeOf => {
                            let x = reg!(insn.b);
                            set!('dispatch, insn.a, ops::type_of(cx, x))
                        }
                        Opcode::ToPropertyKey | Opcode::ToPropertyKeyOf => {
                            let x = reg!(insn.b);
                            if x.is_int32() || x.as_string().is_some() || x.as_symbol().is_some() {
                                reg!(insn.a) = x;
                                break 'dispatch;
                            }
                            let result = if insn.op == Opcode::ToPropertyKey {
                                ops::to_property_key(cx, x)
                            } else {
                                let base = reg!(insn.c);
                                to_property_key_of(cx, x, base)
                            };
                            write!('dispatch, insn.a, result.map(PropertyKey::to_value))
                        }
                        Opcode::IsUndefinedOrNull => {
                            let x = reg!(insn.b);
                            reg!(insn.a) = Value::bool(x.is_undefined() || x.is_null());
                            break 'dispatch;
                        }
                        Opcode::IsUndefined | Opcode::TypeOfIsUndefined => {
                            reg!(insn.a) = Value::bool(reg!(insn.b).is_undefined());
                            break 'dispatch;
                        }
                        Opcode::IsNull => {
                            reg!(insn.a) = Value::bool(reg!(insn.b).is_null());
                            break 'dispatch;
                        }
                        Opcode::TypeOfIsFunction => {
                            let x = reg!(insn.b);
                            set!('dispatch, insn.a, Value::bool(ops::is_callable(cx.heap, x)))
                        }
                        Opcode::Add | Opcode::AddI => {
                            let x = reg!(insn.b);
                            let y = if insn.op == Opcode::Add {
                                reg!(insn.c)
                            } else {
                                Value::int32(insn.int())
                            };
                            if let (Some(i), Some(j)) = (x.as_int32(), y.as_int32())
                                && let Some(sum) = i.checked_add(j)
                            {
                                reg!(insn.a) = Value::int32(sum);
                                break 'dispatch;
                            }
                            if let (Some(f), Some(g)) = (x.as_f64(), y.as_f64()) {
                                reg!(insn.a) = Value::number(f + g);
                                break 'dispatch;
                            }
                            write!('dispatch, insn.a, ops::add(cx, x, y))
                        }
                        Opcode::Sub | Opcode::SubI => {
                            let x = reg!(insn.b);
                            let y = if insn.op == Opcode::Sub {
                                reg!(insn.c)
                            } else {
                                Value::int32(insn.int())
                            };
                            if let (Some(i), Some(j)) = (x.as_int32(), y.as_int32())
                                && let Some(difference) = i.checked_sub(j)
                            {
                                reg!(insn.a) = Value::int32(difference);
                                break 'dispatch;
                            }
                            if let (Some(f), Some(g)) = (x.as_f64(), y.as_f64()) {
                                reg!(insn.a) = Value::number(f - g);
                                break 'dispatch;
                            }
                            write!('dispatch, insn.a, ops::arith(cx, Arith::Sub, x, y))
                        }
                        Opcode::Mul | Opcode::MulI => {
                            arith!('dispatch, insn, Mul, insn.op == Opcode::MulI)
                        }
                        Opcode::Div => {
                            arith!('dispatch, insn, Div, false)
                        }
                        Opcode::Mod => {
                            arith!('dispatch, insn, Mod, false)
                        }
                        Opcode::Pow => {
                            arith!('dispatch, insn, Pow, false)
                        }
                        Opcode::Shl | Opcode::ShlI => {
                            arith!('dispatch, insn, Shl, insn.op == Opcode::ShlI)
                        }
                        Opcode::Sar | Opcode::SarI => {
                            arith!('dispatch, insn, Sar, insn.op == Opcode::SarI)
                        }
                        Opcode::Shr | Opcode::ShrI => {
                            arith!('dispatch, insn, Shr, insn.op == Opcode::ShrI)
                        }
                        Opcode::BitAnd | Opcode::BitAndI => {
                            arith!('dispatch, insn, BitAnd, insn.op == Opcode::BitAndI)
                        }
                        Opcode::BitOr | Opcode::BitOrI => {
                            arith!('dispatch, insn, BitOr, insn.op == Opcode::BitOrI)
                        }
                        Opcode::BitXor | Opcode::BitXorI => {
                            arith!('dispatch, insn, BitXor, insn.op == Opcode::BitXorI)
                        }
                        Opcode::Lt
                        | Opcode::Lte
                        | Opcode::Gt
                        | Opcode::Gte
                        | Opcode::Eq
                        | Opcode::Neq
                        | Opcode::StrictEq
                        | Opcode::StrictNeq => {
                            let (x, y) = (reg!(insn.b), reg!(insn.c));
                            if let Some(order) = order(x, y) {
                                reg!(insn.a) =
                                    Value::bool(JUMP_MASKS[insn.op as usize] & order != 0);
                                break 'dispatch;
                            }
                            let (test, when) = test_of(insn.op);
                            write!('dispatch,
                                insn.a,
                                test.slow(cx, x, y).map(|holds| Value::bool(holds == when))
                            )
                        }
                        Opcode::InstanceOf => {
                            let (x, y) = (reg!(insn.b), reg!(insn.c));
                            write!('dispatch, insn.a, ops::instance_of(cx, x, y).map(Value::bool))
                        }
                        Opcode::In => {
                            let (x, y) = (reg!(insn.b), reg!(insn.c));
                            write!('dispatch, insn.a, ops::has_property(cx, x, y).map(Value::bool))
                        }
                        Opcode::Jmp => {
                            pc = insn.imm as usize;
                            break 'dispatch;
                        }
                        Opcode::JmpBack => {
                            let poll = &mut cx.heap.vm.poll;
                            *poll -= 1;
                            if *poll == 0 {
                                if let Err(throw) = error::poll_interrupts(cx) {
                                    break 'op Err(throw);
                                }
                                pc = insn.imm as usize;
                                break 'op Ok(());
                            }
                            pc = insn.imm as usize;
                            break 'dispatch;
                        }
                        Opcode::JTrue | Opcode::JFalse => {
                            let x = reg!(insn.a);
                            let truthy = match x.as_bool() {
                                Some(value) => value,
                                None => {
                                    let truthy = ops::to_boolean(cx.heap, x);
                                    regs = window!();
                                    truthy
                                }
                            };
                            if truthy == (insn.op == Opcode::JTrue) {
                                branch!('op, insn.imm as usize);
                            }
                            break 'dispatch;
                        }
                        Opcode::JUndefinedOrNull => {
                            let x = reg!(insn.a);
                            if x.is_undefined() || x.is_null() {
                                branch!('op, insn.imm as usize);
                            }
                            break 'dispatch;
                        }
                        Opcode::Gosub => {
                            reg!(insn.a) = Value::int32(pc as i32);
                            pc = insn.imm as usize;
                            break 'dispatch;
                        }
                        Opcode::Ret => {
                            pc = reg!(insn.a).as_int32().expect("a gosub return index") as usize;
                            break 'dispatch;
                        }
                        Opcode::JLt
                        | Opcode::JLte
                        | Opcode::JGt
                        | Opcode::JGte
                        | Opcode::JNlt
                        | Opcode::JNlte
                        | Opcode::JNgt
                        | Opcode::JNgte
                        | Opcode::JEq
                        | Opcode::JNeq
                        | Opcode::JStrictEq
                        | Opcode::JStrictNeq
                        | Opcode::JLtI
                        | Opcode::JLteI
                        | Opcode::JGtI
                        | Opcode::JGteI
                        | Opcode::JNltI
                        | Opcode::JNlteI
                        | Opcode::JNgtI
                        | Opcode::JNgteI
                        | Opcode::JEqI
                        | Opcode::JNeqI
                        | Opcode::JStrictEqI
                        | Opcode::JStrictNeqI => {
                            let insn = *insn;
                            let mask = JUMP_MASKS[insn.op as usize];
                            let x = reg!(insn.a);
                            let y = if mask & IMMEDIATE != 0 {
                                Value::int32(insn.short().into())
                            } else {
                                reg!(insn.b)
                            };
                            let taken = match order(x, y) {
                                Some(order) => mask & order != 0,
                                None if FAST => return shared(st, index, args, opcode, jump),
                                None => {
                                    let (test, when) = jump_of(insn.op);
                                    match test.slow(cx, x, y) {
                                        Ok(holds) => {
                                            regs = window!();
                                            holds == when
                                        }
                                        Err(throw) => break 'op Err(throw),
                                    }
                                }
                            };
                            if taken {
                                // Retry numeric back edges before polling. Coercions only
                                // happen in shared(), so side effects cannot be replayed.
                                if FAST && (insn.imm as usize) < pc {
                                    return shared(st, index, args, opcode, jump);
                                }
                                branch!('op, insn.imm as usize);
                            }
                            break 'dispatch;
                        }
                        Opcode::GetField => {
                            {
                                let insn = *insn;
                                // The hit reads the heap's arenas as fields, disjoint from
                                // the register file, so the window stays.
                                let object = reg!(insn.b);
                                let site = ic_base + insn.c as usize;
                                let entry = cx.heap.ics.entries[site];
                                let heap = &cx.heap.objects;
                                if let Some(value) = ic::get_hit(
                                    heap,
                                    &cx.heap.cells,
                                    &cx.heap.values,
                                    &cx.heap.strings,
                                    entry,
                                    object,
                                ) {
                                    reg!(insn.a) = value;
                                    cx.heap.ics.count_hit(IcKind::Get);
                                    break 'dispatch;
                                }
                                let fill = insn.c != FIELD_NO_SITE;
                                write!('dispatch, insn.a, property::get_cached(cx, object, unit.resolve(insn).key(), IcSite::before(site, pc), fill))
                            }
                        }
                        Opcode::SetField => {
                            {
                                let insn = *insn;
                                // The arenas are borrowed as in `GetField`.
                                let (object, value) = (reg!(insn.a), reg!(insn.b));
                                let site = ic_base + insn.c as usize;
                                let entry = cx.heap.ics.entries[site];
                                if ic::set_hit(
                                    &mut cx.heap.objects,
                                    &cx.heap.cells,
                                    &mut cx.heap.values,
                                    entry,
                                    object,
                                    value,
                                ) {
                                    cx.heap.ics.count_hit(IcKind::Set);
                                    break 'dispatch;
                                }
                                let fill = insn.c != FIELD_NO_SITE;
                                property::set_cached(
                                    cx,
                                    object,
                                    unit.resolve(insn).key(),
                                    value,
                                    unit.has(flags::STRICT),
                                    IcSite::before(site, pc),
                                    fill,
                                )
                            }
                        }
                        Opcode::DefineField => {
                            let (object, value) = (reg!(insn.a), reg!(insn.b));
                            let object = object.as_object().expect("an object");
                            property::define(cx, object, unit.resolve(*insn).key(), value)
                        }
                        Opcode::DeleteField => {
                            let object = reg!(insn.b);
                            write!('dispatch, insn.a,
                                property::delete(cx, object, unit.resolve(*insn).key(), unit.has(flags::STRICT)).map(Value::bool)
                            )
                        }
                        Opcode::GetElem => {
                            {
                                let insn = *insn;
                                let (object, key) = (reg!(insn.b), reg!(insn.c));
                                if let (Some(target), Some(index)) =
                                    (object.as_object(), key.as_int32())
                                    && index >= 0
                                {
                                    let header = cx.heap.objects.get(target.index());
                                    let elements = header.elements();
                                    if (index as u32) < elements.len
                                        && (header.kind != ObjectKind::Array
                                            || (index as u32) < header.payload)
                                    {
                                        let element = cx.heap.values.get(elements, index as u32);
                                        if !element.is_empty() {
                                            reg!(insn.a) = element;
                                            break 'dispatch;
                                        }
                                    }
                                    // A typed array's element.
                                    if header.kind == ObjectKind::TypedArray
                                        && let Some(element) = typed::fast_get(
                                            &cx.heap.objects,
                                            &cx.heap.payloads.internals,
                                            target,
                                            index as u32,
                                        )
                                    {
                                        reg!(insn.a) = element;
                                        break 'dispatch;
                                    }
                                }
                                if FAST {
                                    return shared(st, index, args, opcode, jump);
                                }
                                let result = property::get_computed(cx, object, key);
                                write!('dispatch, insn.a, result)
                            }
                        }
                        Opcode::SetElem => {
                            {
                                let insn = *insn;
                                let (object, key, value) =
                                    (reg!(insn.a), reg!(insn.b), reg!(insn.c));
                                if let (Some(target), Some(index)) =
                                    (object.as_object(), key.as_int32())
                                    && index >= 0
                                {
                                    let header = cx.heap.objects.get(target.index());
                                    let elements = header.elements();
                                    // An `arguments` object's mapped indices go through
                                    // its cells: only arrays and ordinary objects take the
                                    // dense write.
                                    if header.kind == ObjectKind::TypedArray {
                                        if typed::fast_set(
                                            &cx.heap.objects,
                                            &mut cx.heap.payloads.internals,
                                            target,
                                            index as u32,
                                            value,
                                        ) {
                                            break 'dispatch;
                                        }
                                    } else {
                                        let length = match header.kind {
                                            ObjectKind::Array => header.payload,
                                            ObjectKind::Ordinary => elements.len,
                                            _ => 0,
                                        };
                                        // A hole defers to the chain unless no prototype
                                        // can intercept it.
                                        if (index as u32) < elements.len.min(length)
                                            && (cx.heap.holes_writable
                                                || !cx
                                                    .heap
                                                    .values
                                                    .get(elements, index as u32)
                                                    .is_empty())
                                        {
                                            cx.heap.values.set(elements, index as u32, value);
                                            break 'dispatch;
                                        }
                                    }
                                }
                                if FAST {
                                    return shared(st, index, args, opcode, jump);
                                }
                                ops::to_property_key(cx, key).and_then(|key| {
                                    property::set(cx, object, key, value, unit.has(flags::STRICT))
                                })
                            }
                        }
                        Opcode::DefineElem => {
                            let (object, key, value) = (reg!(insn.a), reg!(insn.b), reg!(insn.c));
                            let object = object.as_object().expect("an object");
                            ops::to_property_key(cx, key)
                                .and_then(|key| property::define(cx, object, key, value))
                        }
                        Opcode::DeleteElem => {
                            let (object, key) = (reg!(insn.b), reg!(insn.c));
                            let result = ops::to_property_key(cx, key).and_then(|key| {
                                property::delete(cx, object, key, unit.has(flags::STRICT))
                            });
                            write!('dispatch, insn.a, result.map(Value::bool))
                        }
                        Opcode::GetGlobal | Opcode::GetGlobalOrUndefined => {
                            {
                                // One generation compare and a load.
                                let site = ic_base + global_site(*insn);
                                let entry = cx.heap.ics.entries[site];
                                if entry.w0 == cx.heap.global_generation {
                                    let start = cx.heap.objects.get(entry.w3).slots_start;
                                    reg!(insn.a) = cx.heap.values.get_at(start + entry.w1);
                                    cx.heap.ics.count_hit(IcKind::Global);
                                    break 'dispatch;
                                }
                                write!('dispatch, insn.a, get_global(cx, unit.resolve(*insn), IcSite::before(site, pc)))
                            }
                        }
                        Opcode::SetGlobal => {
                            let value = reg!(insn.a);
                            let site = ic_base + global_site(*insn);
                            let entry = cx.heap.ics.entries[site];
                            if entry.w0 == cx.heap.global_generation
                                && entry.w2 & u32::from(PropertyFlags::WRITABLE) != 0
                            {
                                let start = cx.heap.objects.get(entry.w3).slots_start;
                                cx.heap.values.set_at(start + entry.w1, value);
                                cx.heap.ics.count_hit(IcKind::Global);
                                break 'dispatch;
                            }
                            set_global(
                                cx,
                                unit.resolve(*insn),
                                value,
                                unit.has(flags::STRICT),
                                IcSite::before(site, pc),
                            )
                        }
                        Opcode::DefineGlobal => {
                            let value = reg!(insn.a);
                            let configurable = insn.b & global_flags::EVAL != 0;
                            define_global(cx, unit.resolve(*insn).key(), value, true, configurable)
                        }
                        Opcode::DeclareGlobal
                        | Opcode::DeclareGlobalLet
                        | Opcode::DeclareGlobalConst
                        | Opcode::CheckGlobalVar
                        | Opcode::CheckGlobalLexical => declare_global(cx, unit.resolve(*insn)),
                        Opcode::DeleteGlobal => {
                            write!('dispatch, insn.a, delete_global(cx, unit.resolve(*insn).key()))
                        }
                        Opcode::NewCell => {
                            let value = reg!(insn.b);
                            write!('dispatch, insn.a, new_cell(cx, value))
                        }
                        Opcode::NewCellEmpty => {
                            write!('dispatch, insn.a, new_cell(cx, Value::EMPTY))
                        }
                        Opcode::CloseCell => {
                            let old = cell(reg!(insn.a));
                            let value = cx.heap.scope_get(old, 0, 0);
                            write!('dispatch, insn.a, new_cell(cx, value))
                        }
                        Opcode::LoadCell => {
                            let cell = cell(reg!(insn.b));
                            let slots = cx.heap.objects.get(cell.index()).slots();
                            reg!(insn.a) = cx.heap.values.get(slots, 0);
                            break 'dispatch;
                        }
                        Opcode::StoreCell => {
                            let (cell, value) = (cell(reg!(insn.a)), reg!(insn.b));
                            let slots = cx.heap.objects.get(cell.index()).slots();
                            cx.heap.values.set(slots, 0, value);
                            break 'dispatch;
                        }
                        Opcode::CheckCellInit => {
                            let cell = cell(reg!(insn.a));
                            let slots = cx.heap.objects.get(cell.index()).slots();
                            if !cx.heap.values.get(slots, 0).is_empty() {
                                break 'dispatch;
                            }
                            Err(local_binding_error(cx, unit.resolve(*insn)))
                        }
                        Opcode::LoadCaptured => {
                            let cell = captured_cell(
                                &cx.heap.objects,
                                &cx.heap.payloads.functions,
                                &cx.heap.values,
                                current_frame!().function,
                                insn.imm,
                            );
                            let slots = cx.heap.objects.get(cell.index()).slots();
                            reg!(insn.a) = cx.heap.values.get(slots, 0);
                            break 'dispatch;
                        }
                        Opcode::StoreCaptured => {
                            let value = reg!(insn.a);
                            let cell = captured_cell(
                                &cx.heap.objects,
                                &cx.heap.payloads.functions,
                                &cx.heap.values,
                                current_frame!().function,
                                insn.imm,
                            );
                            let slots = cx.heap.objects.get(cell.index()).slots();
                            cx.heap.values.set(slots, 0, value);
                            break 'dispatch;
                        }
                        Opcode::DefineGetter
                        | Opcode::DefineSetter
                        | Opcode::NewSpill
                        | Opcode::ClearCell
                        | Opcode::LoadSlot
                        | Opcode::StoreSlot
                        | Opcode::NewArguments
                        | Opcode::Rest
                        | Opcode::LoadNewTarget
                        | Opcode::NewRegExp
                        | Opcode::NewArrayK
                        | Opcode::NewObjectLit
                        | Opcode::InitField
                        | Opcode::FinishObjectLit
                        | Opcode::ForInStart
                        | Opcode::AppendSpread
                        | Opcode::ThrowInternal
                        | Opcode::CheckCtor
                        | Opcode::LoadHomeObject
                        | Opcode::ToObject
                        | Opcode::SetProto
                        | Opcode::DefineMethod
                        | Opcode::DefineMethodComputed
                        | Opcode::SetFunctionName
                        | Opcode::ThrowType
                        | Opcode::ThrowReference
                        | Opcode::ImportCall
                        | Opcode::ConcatN => {
                            let frame = current_frame!();
                            rare_op(cx, &frame, unit, *insn)
                        }
                        Opcode::IterStart
                        | Opcode::IterNext
                        | Opcode::IterClose
                        | Opcode::IterCloseThrow
                        | Opcode::IterCallNext
                        | Opcode::IterCall
                        | Opcode::IterCheckObject
                        | Opcode::IterStartAsync
                        | Opcode::IterNextRaw
                        | Opcode::IterResult => {
                            let frame = current_frame!();
                            super::super::iter::iter_op(cx, &frame, *insn)
                        }
                        Opcode::MakeClass
                        | Opcode::InstallFields
                        | Opcode::InitFields
                        | Opcode::RunStaticInit
                        | Opcode::CallStaticBlock
                        | Opcode::GetSuper
                        | Opcode::GetSuperValue
                        | Opcode::PutSuperValue
                        | Opcode::InitDerived
                        | Opcode::InitThis
                        | Opcode::InitThisCell
                        | Opcode::InitThisCaptured
                        | Opcode::CheckDerivedReturn
                        | Opcode::NewPrivateName
                        | Opcode::SetHomeObject
                        | Opcode::NamePrivateMethod
                        | Opcode::GetPrivate
                        | Opcode::PutPrivate
                        | Opcode::DefinePrivate
                        | Opcode::PrivateIn
                        | Opcode::GetPrivateMethod
                        | Opcode::CallPrivateGetter
                        | Opcode::CallPrivateSetter
                        | Opcode::PrivateBrandIn
                        | Opcode::CopyData
                        | Opcode::CopyDataExcluded
                        | Opcode::GlobalRef
                        | Opcode::GetRef
                        | Opcode::PutRef => {
                            let frame = current_frame!();
                            super::super::class::class_op(cx, &frame, unit, *insn)
                        }
                        Opcode::ForInNext => {
                            let iterator = reg!(insn.b);
                            match property::for_in_next(cx, iterator) {
                                Ok(Some(key)) => {
                                    pc = insn.imm as usize;
                                    set!('dispatch, insn.a, key)
                                }
                                Ok(None) => Ok(()),
                                Err(throw) => Err(throw),
                            }
                        }
                        Opcode::NewObject => {
                            let prototype = cx.realm.intrinsic(Intrinsic::ObjectPrototype);
                            let slots = if insn.imm == 0 {
                                MIN_OPEN_SLOTS
                            } else {
                                insn.imm
                            };
                            let object =
                                cx.heap
                                    .alloc_object(ObjectKind::Ordinary, Some(prototype), slots);
                            write!('dispatch, insn.a, object.map(Value::object).map_err(|error| error::heap_error(cx, error)))
                        }
                        Opcode::NewArray => {
                            write!('dispatch, insn.a, new_array(cx, base, *insn))
                        }
                        Opcode::MakeClosure => {
                            let frame = current_frame!();
                            write!('dispatch, insn.a, make_closure(cx, &frame, unit, insn.imm))
                        }
                        Opcode::Call
                        | Opcode::CallMethod
                        | Opcode::TailCall
                        | Opcode::TailCallMethod
                        | Opcode::New
                        | Opcode::CallSpread
                        | Opcode::NewSpread => {
                            let result = if matches!(insn.op, Opcode::Call | Opcode::CallMethod) {
                                let b = insn.b as usize;
                                let method = insn.op == Opcode::CallMethod;
                                let at = b + usize::from(method);
                                let function = reg!(at);
                                let this = if method { reg!(b) } else { Value::UNDEFINED };
                                let target = if let Some(object) = function.as_object()
                                    && cx.heap.object_kind(object) == ObjectKind::Function
                                {
                                    let record = cx.heap.function_record(object);
                                    if record.bytecode != NONE {
                                        let bytecode = BytecodeId(record.bytecode);
                                        let id = cx.heap.bytecode_unit(bytecode);
                                        if !id.is_dynamic() {
                                            let next = cx.static_code.get(id);
                                            let next_base = base + at;
                                            match prepare_frame(
                                                cx,
                                                next,
                                                next_base,
                                                insn.c as usize,
                                                this,
                                                object,
                                            ) {
                                                Ok(end) => {
                                                    let next_frame = Frame {
                                                        unit: id,
                                                        function: object,
                                                        bytecode,
                                                        base: (base + at) as u32,
                                                        return_pc: pc as u32,
                                                        return_dst: (base + insn.a as usize) as u32,
                                                        argc: u32::from(insn.c),
                                                        flags: 0,
                                                    };
                                                    cx.heap.vm.frames.push(next_frame);
                                                    cx.heap.vm.top = end;
                                                    break 'run Flow::Next(0);
                                                }
                                                Err(throw) => {
                                                    match entry_failed(cx, next, throw, false) {
                                                        Ok(value) => set!('dispatch, insn.a, value),
                                                        Err(throw) => break 'op Err(throw),
                                                    }
                                                }
                                            }
                                        }
                                        Callee::Bytecode(object, bytecode)
                                    } else {
                                        match Native::from_index(record.native) {
                                            Some(native) => Callee::Native(native),
                                            None => Callee::NotCallable,
                                        }
                                    }
                                } else {
                                    Callee::NotCallable
                                };
                                // The property read has already resolved the actual function.
                                // Only primitive operands can skip the native call and its roots.
                                if method && insn.c == 1
                                    && matches!(target, Callee::Native(Native::StringCharCodeAt))
                                    && let Some(s) = this.as_string()
                                    && let Some(index) = cx.heap.vm.registers[base + at + 1].as_int32()
                                {
                                    let value = crate::builtins::code_unit_at(cx, s, f64::from(index));
                                    cx.heap.vm.registers[base + at] = this;
                                    set!('dispatch, insn.a, value);
                                }
                                invoke::<false, false>(
                                    cx,
                                    unit,
                                    function,
                                    target,
                                    at,
                                    this,
                                    insn.c as usize,
                                    pc,
                                    insn.a,
                                    None,
                                )
                            } else {
                                special_call(cx, unit, *insn, pc)
                            };
                            called!('dispatch, 'restore, insn => result)
                        }
                        Opcode::Return | Opcode::ReturnUndefined => {
                            {
                                let value = if insn.op == Opcode::Return {
                                    reg!(insn.a)
                                } else {
                                    Value::UNDEFINED
                                };
                                let frame = cx.heap.vm.frames.pop().expect("a returning frame");
                                // A plain call's frame (not an entry, a construction or
                                // a tail call) returns to the frame below, loaded once;
                                // the backtrace's `VIA_*` marks do not matter here.
                                if frame.flags
                                    & (frame_flags::ENTRY
                                        | frame_flags::CONSTRUCT
                                        | frame_flags::TAIL)
                                    == 0
                                {
                                    break 'restore Resume {
                                        pc: frame.return_pc,
                                        dst: frame.return_dst,
                                        value,
                                    };
                                }
                                match finish_popped_return(cx, frame, value) {
                                    Returned::Exit(value) => break 'run Flow::End(Ok(value)),
                                    Returned::Resume(resume) => break 'restore resume,
                                }
                            }
                        }
                        Opcode::Throw => Err(Throw(reg!(insn.a))),
                        Opcode::InitialYield
                        | Opcode::AsyncStart
                        | Opcode::Yield
                        | Opcode::YieldStar
                        | Opcode::Await => {
                            let frame = current_frame!();
                            match suspend_op(cx, &frame, unit, *insn, pc) {
                                Ok(Returned::Exit(value)) => break 'run Flow::End(Ok(value)),
                                Ok(Returned::Resume(resume)) => break 'restore resume,
                                Err(throw) => Err(throw),
                            }
                        }
                    }
                };
                if let Err(Throw(thrown)) = outcome {
                    break 'run fault(cx, unit, pc - 1, thrown);
                }
                break 'dispatch;
            };
            break 'run Flow::Restore(resume);
        }
        Flow::Next(pc)
    };
    match flow {
        Flow::Next(pc) if pc == index + 1 => {
            if st.image.inline {
                st.regs = st.cx.heap.vm.registers.as_mut_ptr().wrapping_add(base);
            }
            0
        }
        Flow::Next(pc) if jump && pc == insn.imm as usize => {
            if st.image.inline {
                st.regs = st.cx.heap.vm.registers.as_mut_ptr().wrapping_add(base);
            }
            1
        }
        other => {
            st.flow = other;
            2
        }
    }
}
