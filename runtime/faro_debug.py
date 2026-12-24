"""What `faro_lldb.py` and `faro_gdb.py` share: Faro values shown with the names and types of the source.

Each of them gives a value as an object `v` with
    v.child(name)       a field, or None             v.number(signed)   as an integer
    v.is_pointer()      v.deref()                    v.shown()          as the debugger prints it
    v.c_type()          the name of its C type       v.read(at, size)   bytes of the program, or None
    v.size_of(c_type)   in bytes, or None            v.at(at, c_type)   the value at an address
"""
import json

MAX_ITEMS = 20
MAX_TEXT = 200
MAX_DEPTH = 5
OCCUPIED = 1  # FARO_MAP_OCCUPIED


class Info:
    """The rows of `faro_debug_info`, which the compiler puts into the program."""

    def __init__(self, raw):
        self.vars, self.fields, self.payload, self.elems = {}, {}, {}, {}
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


def type_name(info, ty):
    """`(bool, f64)` for the struct that the compiler makes of a tuple."""
    fields = info.fields.get(ty, {}) if ty.startswith("Tuple") else {}
    return "(" + ", ".join(type_name(info, t) for t in fields.values()) + ")" if fields else ty


def number(v, name):
    of = v.child(name)
    return of.number() if of else 0


def text(v):
    size = number(v, "len")
    if size == 0:
        return '""'
    raw = v.read(number(v, "data"), min(size, MAX_TEXT))
    if raw is None:
        return "<unreadable>"
    return json.dumps(raw.decode("utf-8", "replace"), ensure_ascii=False) + ("..." if size > MAX_TEXT else "")


def items(info, v, at, count, ty, c_type, depth):
    """The first values of an array at the address `at`."""
    size = v.size_of(c_type)
    if not size:
        return ["..."] if count else []
    out = [show(info, v.at(at + i * size, c_type), ty, depth) for i in range(min(count, MAX_ITEMS))]
    return out + ([f"... {count - MAX_ITEMS} more"] if count > MAX_ITEMS else [])


def pairs(info, v, m, a, a_c, b, b_c, depth):
    """The entries of a map."""
    sizes = v.size_of(a_c), v.size_of(b_c)
    if not all(sizes):
        return [f"{number(m, 'len')} entries"]
    cap = number(m, "cap")
    states = (v.read(number(m, "states"), cap) if cap else None) or b""
    slots = [i for i, s in enumerate(states) if s == OCCUPIED]
    out = [": ".join(show(info, v.at(number(m, part) + i * size, c), ty, depth)
                     for part, size, c, ty in (("keys", sizes[0], a_c, a), ("vals", sizes[1], b_c, b))) for i in slots[:MAX_ITEMS]]
    return out + ([f"... {len(slots) - MAX_ITEMS} more"] if len(slots) > MAX_ITEMS else [])


def show(info, v, ty, depth=0):
    if v is None:
        return "<unavailable>"
    if v.is_pointer() and ty not in ("Ptr", "MutPtr"):
        v = v.deref()  # `inout`, or a recursive enum
    name = v.c_type().replace("struct ", "")
    if ty in ("str", "String", "static str"):
        return text(v)
    if ty == "()":
        return "()"
    if ty == "bool":
        return "true" if v.number() else "false"
    if ty == "char":
        return repr(chr(v.number()))
    if ty in ("u8", "i8"):
        return str(v.number(ty == "i8"))
    if depth > MAX_DEPTH:
        return "..."
    if ty in info.elems:
        a, a_c, b, b_c = info.elems[ty]
        if name.startswith("FaroOpt_"):
            return f"Some({show(info, v.child('val'), a, depth + 1)})" if number(v, "is_some") else "None"
        if name.startswith("FaroRes_"):
            is_ok = number(v, "is_ok")
            return ("Ok(" if is_ok else "Err(") + show(info, v.child("ok" if is_ok else "err"), a if is_ok else b, depth + 1) + ")"
        if name in ("FaroMap", "FaroVec"):
            inner = v.child("inner").deref() if number(v, "inner") else None
            if name == "FaroMap":
                return "{" + (", ".join(pairs(info, v, inner, a, a_c, b, b_c, depth + 1)) if inner else "") + "}"
            return "[" + (", ".join(items(info, v, number(inner, "data"), number(inner, "len"), a, a_c, depth + 1)) if inner else "") + "]"
        if name == "FaroSlice":
            return "[" + ", ".join(items(info, v, number(v, "ptr"), number(v, "len"), a, a_c, depth + 1)) + "]"
    if name.startswith("Faro_"):
        me = name[len("Faro_"):]
        tag = v.child("tag")
        if tag and tag.c_type().endswith("_Tag"):
            variant = tag.shown().replace(f"Faro_{me}_Tag_", "")
            types = info.payload.get((me, variant), [])
            held = v.child("u").child("v_" + variant) if types else None
            return f"{me}.{variant}" + (f"({', '.join(show(info, held.child(f'f{i}'), t, depth + 1) for i, t in enumerate(types))})" if types else "")
        # C may hold the fields in another order.
        parts = [(f, show(info, v.child("f_" + f), t, depth + 1)) for f, t in info.fields.get(me, {}).items()]
        if me.startswith("Tuple"):
            return "(" + ", ".join(x for _, x in parts) + ")"
        return me + "(" + ", ".join(f"{n}: {x}" for n, x in parts) + ")"
    return v.shown() or "..."


def rows(info, fn, line, found, want):
    """The lines of `locals [name]`. `found` has (name in C, is a parameter, its line, value), inner scopes last."""
    seen = {}
    for c_name, is_param, at, value in found:
        row = info.vars.get((fn, c_name))
        # A variable of this line or a later one has no value yet.
        if row and (is_param or at < line) and want in ("", row[0]):
            seen[row[0]] = f"{row[0]}: {type_name(info, row[1])} = {show(info, value, row[1])}"
    return list(seen.values()) or [f"no variable '{want}' here" if want else "no variables here"]
