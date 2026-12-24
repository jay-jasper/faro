"""LLDB for Faro programs: `locals [name]` shows variables with their names, types and values of the source.

`faroc debug` loads this. In another program built with `--debug`:
    (lldb) command script import <runtime>/faro_lldb.py
"""
import os
import sys

import lldb

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import faro_debug  # noqa: E402


class Value:
    def __init__(self, v):
        self.v = v

    @staticmethod
    def of(v):
        return Value(v) if v.IsValid() and not v.GetError().Fail() else None

    def child(self, name):
        return Value.of(self.v.GetChildMemberWithName(name))

    def number(self, signed=False):
        return self.v.GetValueAsSigned(0) if signed else self.v.GetValueAsUnsigned(0)

    def is_pointer(self):
        return self.v.GetType().IsPointerType()

    def deref(self):
        return Value(self.v.Dereference())

    def shown(self):
        return self.v.GetValue() or self.v.GetSummary() or ""

    def c_type(self):
        return self.v.GetType().GetUnqualifiedType().GetName()

    def read(self, at, size):
        err = lldb.SBError()
        raw = self.v.GetProcess().ReadMemory(at, size, err)
        return None if err.Fail() else raw

    def size_of(self, c_type):
        t = self.v.GetTarget().FindFirstType(c_type)
        return t.GetByteSize() if t.IsValid() else None

    def at(self, at, c_type):
        return Value.of(self.v.CreateValueFromAddress("item", at, self.v.GetTarget().FindFirstType(c_type)))


def faro_locals(debugger, command, ctx, result, _):
    """Shows the Faro variables of the selected frame: locals [name]"""
    frame = ctx.GetFrame()
    data = ctx.GetTarget().FindFirstGlobalVariable("faro_debug_info").GetData()
    info = faro_debug.Info(data.ReadRawData(lldb.SBError(), 0, data.GetByteSize()) if data.GetByteSize() else b"")
    found = [(v.GetName(), v.GetValueType() == lldb.eValueTypeVariableArgument, v.GetDeclaration().GetLine(), Value.of(v))
             for v in frame.GetVariables(True, True, False, True)]
    for row in faro_debug.rows(info, frame.GetFunctionName(), frame.GetLineEntry().GetLine(), found, command.strip()):
        result.AppendMessage(row)


def __lldb_init_module(debugger, _):
    debugger.HandleCommand(f"command script add -o -f {__name__}.faro_locals locals")
    print("Faro: `locals` shows the variables of the source.")
