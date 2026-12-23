"""LLDB for Faro programs: `locals [name]` shows variables with their names, types and values of the source.

`faroc debug` loads this. In another program built with `--debug`:
    (lldb) command script import <runtime>/faro_lldb.py
"""
import json

import lldb

MAX_ITEMS = 20
MAX_TEXT = 200
MAX_DEPTH = 5
OCCUPIED = 1  # FARO_MAP_OCCUPIED


class Info:
    """The rows of `faro_debug_info`, which the compiler puts into the program."""

    def __init__(self, target):
        self.vars, self.fields, self.payload, self.elems = {}, {}, {}, {}
        found = target.FindFirstGlobalVariable("faro_debug_info")
        data = found.GetData()
        raw = data.ReadRawData(lldb.SBError(), 0, data.GetByteSize()) if data.GetByteSize() else b""
        for row in raw.rstrip(b"\0").decode("utf-8", "replace").split("\n"):
            kind, *cols = row.split("\t")
            if kind == "V":
                self.vars[cols[0], cols[1]] = cols[2:]
            elif kind == "F":
                self.fields.setdefault(cols[0], {})[cols[1]] = cols[2]
            elif kind == "P":
                self.payload.setdefault((cols[0], cols[1]), []).append(cols[3])
            elif kind == "E":
                self.elems[cols[0]] = cols[1:]


def child(v, name):
    return v.GetChildMemberWithName(name)


def type_name(info, ty):
    """`(bool, f64)` for the struct that the compiler makes of a tuple."""
    fields = info.fields.get(ty, {}) if ty.startswith("Tuple") else {}
    return "(" + ", ".join(type_name(info, t) for t in fields.values()) + ")" if fields else ty


def number(v, name):
    return child(v, name).GetValueAsUnsigned(0)


def text(v):
    size, at = number(v, "len"), number(v, "data")
    if size == 0:
        return '""'
    err = lldb.SBError()
    raw = v.GetProcess().ReadMemory(at, min(size, MAX_TEXT), err)
    if err.Fail():
        return "<unreadable>"
    return json.dumps(raw.decode("utf-8", "replace"), ensure_ascii=False) + ("..." if size > MAX_TEXT else "")


def items(info, v, at, count, ty, c_type, depth):
    """The first values of an array at the address `at`."""
    c = v.GetTarget().FindFirstType(c_type)
    if not c.IsValid():
        return ["..."] if count else []
    size = c.GetByteSize()
    out = [show(info, v.CreateValueFromAddress("item", at + i * size, c), ty, depth) for i in range(min(count, MAX_ITEMS))]
    return out + ([f"... {count - MAX_ITEMS} more"] if count > MAX_ITEMS else [])


def show(info, v, ty, depth=0):
    if not v.IsValid() or v.GetError().Fail():
        return "<unavailable>"
    if v.GetType().IsPointerType() and ty not in ("Ptr", "MutPtr"):
        v = v.Dereference()  # `inout`, or a recursive enum
    name = v.GetType().GetUnqualifiedType().GetName().replace("struct ", "")
    if ty in ("str", "String", "static str"):
        return text(v)
    if ty == "()":
        return "()"
    if ty == "bool":
        return "true" if v.GetValueAsUnsigned(0) else "false"
    if ty == "char":
        return repr(chr(v.GetValueAsUnsigned(0)))
    if ty in ("u8", "i8"):
        return str(v.GetValueAsUnsigned(0) if ty == "u8" else v.GetValueAsSigned(0))
    if depth > MAX_DEPTH:
        return "..."
    if ty in info.elems:
        a, a_c, b, b_c = info.elems[ty]
        if name.startswith("FaroOpt_"):
            return f"Some({show(info, child(v, 'val'), a, depth + 1)})" if number(v, "is_some") else "None"
        if name.startswith("FaroRes_"):
            is_ok = number(v, "is_ok")
            return ("Ok(" if is_ok else "Err(") + show(info, child(v, "ok" if is_ok else "err"), a if is_ok else b, depth + 1) + ")"
        if name == "FaroMap":
            m = child(v, "inner").Dereference()
            if number(v, "inner") == 0:
                return "{}"
            cap, err = number(m, "cap"), lldb.SBError()
            states = v.GetProcess().ReadMemory(number(m, "states"), cap, err) if cap else b""
            slots = [i for i, s in enumerate(states or b"") if s == OCCUPIED]
            kt, vt = (v.GetTarget().FindFirstType(t) for t in (a_c, b_c))
            if not (kt.IsValid() and vt.IsValid()):
                return f"{{{number(m, 'len')} entries}}"
            pairs = [": ".join(show(info, v.CreateValueFromAddress("item", number(m, part) + i * t.GetByteSize(), t), ty2, depth + 1)
                               for part, t, ty2 in (("keys", kt, a), ("vals", vt, b))) for i in slots[:MAX_ITEMS]]
            return "{" + ", ".join(pairs + ([f"... {len(slots) - MAX_ITEMS} more"] if len(slots) > MAX_ITEMS else [])) + "}"
        if name == "FaroVec":
            inner = child(v, "inner").Dereference()
            if number(v, "inner") == 0:
                return "[]"
            return "[" + ", ".join(items(info, v, number(inner, "data"), number(inner, "len"), a, a_c, depth + 1)) + "]"
        if name == "FaroSlice":
            return "[" + ", ".join(items(info, v, number(v, "ptr"), number(v, "len"), a, a_c, depth + 1)) + "]"
    if name.startswith("Faro_"):
        me = name[len("Faro_"):]
        tag = child(v, "tag")
        if tag.IsValid() and tag.GetType().GetName().endswith("_Tag"):
            variant = (tag.GetValue() or "").replace(f"Faro_{me}_Tag_", "")
            held = child(child(v, "u"), "v_" + variant)
            vals = [show(info, child(held, f"f{i}"), t, depth + 1) for i, t in enumerate(info.payload.get((me, variant), []))]
            return f"{me}.{variant}" + (f"({', '.join(vals)})" if vals else "")
        # C may hold the fields in another order.
        parts = [(f, show(info, child(v, "f_" + f), t, depth + 1)) for f, t in info.fields.get(me, {}).items()]
        if me.startswith("Tuple"):
            return "(" + ", ".join(x for _, x in parts) + ")"
        return me + "(" + ", ".join(f"{n}: {x}" for n, x in parts) + ")"
    return v.GetValue() or v.GetSummary() or "..."


def faro_locals(debugger, command, ctx, result, _):
    """Shows the Faro variables of the selected frame: locals [name]"""
    frame, want = ctx.GetFrame(), command.strip()
    info = Info(ctx.GetTarget())
    fn, line = frame.GetFunctionName(), frame.GetLineEntry().GetLine()
    seen = {}
    for v in frame.GetVariables(True, True, False, True):
        row = info.vars.get((fn, v.GetName()))
        # A variable of this line or a later one has no value yet.
        is_set = v.GetValueType() == lldb.eValueTypeVariableArgument or v.GetDeclaration().GetLine() < line
        if row and is_set and want in ("", row[0]):
            seen[row[0]] = f"{row[0]}: {type_name(info, row[1])} = {show(info, v, row[1])}"
    for row in seen.values():
        result.AppendMessage(row)
    if not seen:
        result.AppendMessage(f"no variable '{want}' here" if want else "no variables here")


def __lldb_init_module(debugger, _):
    debugger.HandleCommand(f"command script add -o -f {__name__}.faro_locals locals")
    print("Faro: `locals` shows the variables of the source.")
