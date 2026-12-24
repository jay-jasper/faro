"""GDB for Faro programs: `locals [name]` shows variables with their names, types and values of the source.

`faroc debug` loads this. In another program built with `--debug`:
    (gdb) source <runtime>/faro_gdb.py
"""
import os
import sys

import gdb

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import faro_debug  # noqa: E402


class Value:
    def __init__(self, v):
        self.v = v

    def child(self, name):
        try:
            return Value(self.v[name])
        except gdb.error:
            return None

    def number(self, signed=False):
        n = int(self.v)
        return n if signed or n >= 0 else n + (1 << (8 * self.v.type.sizeof))

    def is_pointer(self):
        return self.v.type.strip_typedefs().code == gdb.TYPE_CODE_PTR

    def deref(self):
        return Value(self.v.dereference())

    def shown(self):
        return str(self.v)

    def c_type(self):
        return str(self.v.type.unqualified())

    def read(self, at, size):
        try:
            return bytes(gdb.selected_inferior().read_memory(at, size))
        except gdb.MemoryError:
            return None

    def size_of(self, c_type):
        try:
            return gdb.lookup_type(c_type).sizeof
        except gdb.error:
            return None

    def at(self, at, c_type):
        return Value(gdb.Value(at).cast(gdb.lookup_type(c_type).pointer()).dereference())


def variables(frame):
    """The variables of a frame, those of inner scopes last."""
    blocks, block = [], frame.block()
    while block:
        blocks.insert(0, block)
        block = None if block.function else block.superblock
    for block in blocks:
        for s in block:
            if s.is_variable or s.is_argument:
                v = s.value(frame)
                yield s.name, s.is_argument, s.line, None if v.is_optimized_out else Value(v)


class Locals(gdb.Command):
    """Shows the Faro variables of the selected frame: locals [name]"""

    def __init__(self):
        super().__init__("locals", gdb.COMMAND_DATA)

    def invoke(self, arg, _):
        frame = gdb.selected_frame()
        try:
            raw = gdb.parse_and_eval("faro_debug_info")
            info = faro_debug.Info(bytes(gdb.selected_inferior().read_memory(int(raw.address), raw.type.sizeof)))
        except gdb.error:
            info = faro_debug.Info(b"")
        for row in faro_debug.rows(info, frame.name(), frame.find_sal().line, variables(frame), arg.strip()):
            print(row)


Locals()
print("Faro: `locals` shows the variables of the source.")
