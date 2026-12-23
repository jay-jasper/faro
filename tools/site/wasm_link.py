#!/usr/bin/env python3
"""Makes a module that a browser can load from one WebAssembly object file of clang.

An object is a valid module already: with only one, the addresses in its code are the final ones, and it
imports memory, table and stack pointer. What is missing is exports. So there is no need for wasm-ld.

usage: wasm_link.py in.o out.wasm name...
"""
import sys


def leb(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        at += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if byte < 0x80:
            return value, at


def sleb(data, at):
    value, end = leb(data, at)
    bits = 7 * (end - at)
    return (value - (1 << bits) if data[end - 1] & 0x40 else value), end


def to_leb(n):
    out = bytearray()
    while True:
        out.append((n & 0x7F) | (0x80 if n > 0x7F else 0))
        n >>= 7
        if n == 0:
            return bytes(out)


def sections(data):
    assert data[:8] == b"\0asm\1\0\0\0", "not a WebAssembly object"
    at = 8
    while at < len(data):
        kind = data[at]
        size, body = leb(data, at + 1)
        yield kind, data[body:body + size]
        at = body + size


def functions(linking):
    """The names of the functions the object defines, and their numbers."""
    names = {}
    version, at = leb(linking, 0)
    assert version == 2, f"linking section of version {version}"
    while at < len(linking):
        kind = linking[at]
        size, at = leb(linking, at + 1)
        end = at + size
        if kind == 8:  # the symbol table
            count, at = leb(linking, at)
            for _ in range(count):
                what = linking[at]
                flags, at = leb(linking, at + 1)
                is_undefined = flags & 0x10
                if what in (0, 2, 4, 5):  # function, global, event, table
                    index, at = leb(linking, at)
                    if is_undefined and not flags & 0x40:
                        continue
                    size, at = leb(linking, at)
                    name = linking[at:at + size].decode()
                    at += size
                    if what == 0 and not is_undefined:
                        names[name] = index
                elif what == 1:  # data
                    size, at = leb(linking, at)
                    at += size
                    if not is_undefined:
                        for _ in range(3):
                            _, at = leb(linking, at)
                else:  # a section
                    _, at = leb(linking, at)
        at = end
    return names


def data_end(body):
    """The address after the last data. All of it is at fixed addresses."""
    count, at = leb(body, 0)
    end = 0
    for _ in range(count):
        assert body[at] == 0 and body[at + 1] == 0x41, "data without a fixed address"
        start, at = sleb(body, at + 2)
        size, at = leb(body, at + 1)
        at += size
        end = max(end, start + size)
    return end


def main():
    source, target, wanted = sys.argv[1], sys.argv[2], sys.argv[3:]
    parts = list(sections(open(source, "rb").read()))
    names = {}
    for kind, body in parts:
        if kind == 0:
            size, at = leb(body, 0)
            if body[at:at + size] == b"linking":
                names = functions(body[at + size:])
    exports = to_leb(len(wanted)) + b"".join(to_leb(len(n)) + n.encode() + b"\0" + to_leb(names[n]) for n in wanted)
    out = bytearray(b"\0asm\1\0\0\0")
    is_done = False
    # Sections come in the order 1 2 3 4 5 6 7 8 9 12 10 11.
    for kind, body in parts:
        if kind == 0:
            continue
        if kind > 7 and not is_done:
            out += b"\7" + to_leb(len(exports)) + exports
            is_done = True
        if kind == 11:
            end = data_end(body)
            assert end < 8 << 20, f"{end} bytes of data leave too little for the stack"
        out += bytes([kind]) + to_leb(len(body)) + body
    with open(target, "wb") as f:
        f.write(out)


if __name__ == "__main__":
    main()
