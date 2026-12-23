#!/usr/bin/env python3
"""Checks a CycloneDX 1.5 JSON document against the official schema in tools/schema.

The part of JSON Schema draft-07 that the schema uses, without a package to install.
"""
import json
import re
import sys
from pathlib import Path

SCHEMAS = Path(__file__).resolve().parent / "schema"
KNOWN = {
    "$schema", "$id", "$comment", "$ref", "title", "description", "examples", "default", "definitions", "deprecated", "meta:enum",
    "type", "enum", "required", "properties", "additionalProperties", "items", "additionalItems", "uniqueItems", "minItems", "maxItems",
    "minLength", "maxLength", "minimum", "maximum", "pattern", "format", "allOf", "anyOf", "oneOf", "dependencies",
}
TYPES = {
    "object": lambda v: isinstance(v, dict),
    "array": lambda v: isinstance(v, list),
    "string": lambda v: isinstance(v, str),
    "boolean": lambda v: isinstance(v, bool),
    "null": lambda v: v is None,
    "number": lambda v: isinstance(v, (int, float)) and not isinstance(v, bool),
    "integer": lambda v: isinstance(v, int) and not isinstance(v, bool),
}
files = {}


def load(name):
    if name not in files:
        files[name] = json.loads((SCHEMAS / name).read_text())
    return files[name]


def errors(value, schema, base, at="$"):
    """The violations, as text. `base` is the file that `#/...` is relative to."""
    if schema is True:
        return []
    if schema is False:
        return [f"{at}: not allowed"]
    if unknown := schema.keys() - KNOWN:
        raise NotImplementedError(f"{base}: {unknown}")
    if "$ref" in schema:
        name, _, path = schema["$ref"].partition("#")
        base = name.rsplit("/", 1)[-1] or base
        target = load(base)
        for part in path.strip("/").split("/") if path.strip("/") else []:
            target = target[part.replace("~1", "/").replace("~0", "~")]
        return errors(value, target, base, at)
    out = []
    kinds = schema.get("type", [])
    kinds = [kinds] if isinstance(kinds, str) else kinds
    if kinds and not any(TYPES[k](value) for k in kinds):
        return [f"{at}: expected {' or '.join(kinds)}"]
    if "enum" in schema and value not in schema["enum"]:
        out.append(f"{at}: {value!r} is not one of the {len(schema['enum'])} known values")
    for sub in schema.get("allOf", []):
        out += errors(value, sub, base, at)
    for word in ("anyOf", "oneOf"):
        if word in schema:
            fits = sum(not errors(value, sub, base, at) for sub in schema[word])
            if fits == 0 or (word == "oneOf" and fits > 1):
                out.append(f"{at}: fits {fits} of the {word} schemas")
    if isinstance(value, str):
        if len(value) < schema.get("minLength", 0) or len(value) > schema.get("maxLength", len(value)):
            out.append(f"{at}: wrong length")
        if "pattern" in schema and not re.search(schema["pattern"], value):
            out.append(f"{at}: {value!r} does not match {schema['pattern']}")
    elif TYPES["number"](value):
        if value < schema.get("minimum", value) or value > schema.get("maximum", value):
            out.append(f"{at}: out of range")
    elif isinstance(value, list):
        if len(value) < schema.get("minItems", 0):
            out.append(f"{at}: too few items")
        if len(value) > schema.get("maxItems", len(value)):
            out.append(f"{at}: too many items")
        if schema.get("uniqueItems") and len({json.dumps(v, sort_keys=True) for v in value}) < len(value):
            out.append(f"{at}: repeated items")
        items = schema.get("items", True)
        for i, v in enumerate(value):
            # A list of schemas is one for each place.
            sub = items if not isinstance(items, list) else items[i] if i < len(items) else schema.get("additionalItems", True)
            out += errors(v, sub, base, f"{at}[{i}]")
    elif isinstance(value, dict):
        out += [f"{at}: no '{k}'" for k in schema.get("required", []) if k not in value]
        for k, need in schema.get("dependencies", {}).items():
            if k in value:
                out += [f"{at}: '{k}' needs '{n}'" for n in need if n not in value] if isinstance(need, list) else errors(value, need, base, at)
        known = schema.get("properties", {})
        for k, v in value.items():
            out += errors(v, known.get(k, schema.get("additionalProperties", True)), base, f"{at}.{k}")
    return out


def check(doc):
    out = errors(doc, load("bom-1.5.schema.json"), "bom-1.5.schema.json")
    # What the schema says only in words: references are unique, and lead somewhere.
    refs = [c.get("bom-ref") for c in [doc.get("metadata", {}).get("component", {}), *doc.get("components", [])]]
    if len(set(refs)) < len(refs):
        out.append("$: repeated bom-ref")
    for dep in doc.get("dependencies", []):
        out += [f"$.dependencies: unknown reference {r!r}" for r in [dep.get("ref"), *dep.get("dependsOn", [])] if r not in refs]
    return out


def self_test(good):
    """Every change below breaks a rule."""
    def broken(change):
        doc = json.loads(json.dumps(good))
        change(doc)
        return check(doc)

    part = lambda d: d["metadata"]["component"]
    for i, change in enumerate([
        lambda d: d.pop("bomFormat"),
        lambda d: d.update(extra=1),
        lambda d: d.update(version=0),
        lambda d: d.update(serialNumber="1"),
        lambda d: part(d).update(type="program"),
        lambda d: part(d).pop("name"),
        lambda d: part(d)["hashes"][0].update(alg="SHA256"),
        lambda d: part(d)["hashes"][0].update(content="xyz"),
        lambda d: part(d).update(licenses=[{"license": {"id": "NoSuchLicense"}}]),
        lambda d: d["dependencies"].append(d["dependencies"][0]),
        lambda d: d["dependencies"][0].update(dependsOn=["nobody"]),
        lambda d: d["components"].append(part(d)),
    ]):
        assert broken(change), f"change {i} was accepted"
    assert not broken(lambda d: part(d).update(licenses=[{"license": {"id": "MIT"}}]))


if __name__ == "__main__":
    for path in sys.argv[1:]:
        doc = json.loads(Path(path).read_text())
        if found := check(doc):
            sys.exit(f"{path}: not CycloneDX 1.5:\n" + "\n".join(found[:20]))
        self_test(doc)
        print(f"{path}: CycloneDX 1.5, {len(doc['components']) + 1} components")
