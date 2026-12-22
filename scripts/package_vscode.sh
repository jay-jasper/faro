#!/bin/sh
set -eu

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
EXT_DIR="$ROOT_DIR/editors/vscode-faro"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/build}"

if [ ! -f "$EXT_DIR/package.json" ]; then
    echo "error: could not find $EXT_DIR/package.json" >&2
    exit 1
fi

PYTHON_BIN="${PYTHON:-python3}"
if ! command -v "$PYTHON_BIN" >/dev/null 2>&1; then
    echo "error: python3 is required to package .vsix without npm/vsce" >&2
    exit 1
fi

mkdir -p "$OUT_DIR"

"$PYTHON_BIN" - "$EXT_DIR" "$OUT_DIR" <<'PYEOF'
import json
import os
import sys
import xml.sax.saxutils as xmlutils
import zipfile

ext_dir = os.path.abspath(sys.argv[1])
out_dir = os.path.abspath(sys.argv[2])

with open(os.path.join(ext_dir, "package.json"), "r", encoding="utf-8") as f:
    pkg = json.load(f)

name = pkg.get("name", "vscode-faro")
display_name = pkg.get("displayName", name)
description = pkg.get("description", "")
version = pkg.get("version", "1.0.0")
publisher = pkg.get("publisher", "faro-lang")
categories = ",".join(pkg.get("categories", ["Other"]))

out_name = f"faro-vscode-{version}.vsix"
out_path = os.path.join(out_dir, out_name)

skip_dirs = {".git", "node_modules", "__pycache__"}
skip_files = {".DS_Store"}

files = []
exts = set(["vsixmanifest"])
for root, dirnames, filenames in os.walk(ext_dir):
    dirnames[:] = sorted(d for d in dirnames if d not in skip_dirs)
    for fname in sorted(filenames):
        if fname in skip_files or fname.endswith(".vsix"):
            continue
        full_path = os.path.join(root, fname)
        rel_path = os.path.relpath(full_path, ext_dir).replace(os.sep, "/")
        files.append((full_path, f"extension/{rel_path}"))
        _, ext = os.path.splitext(fname)
        ext = ext.lstrip(".").lower()
        if ext:
            exts.add(ext)

mime_map = {
    "json": "application/json",
    "js": "application/javascript",
    "md": "text/markdown",
    "txt": "text/plain",
    "vsixmanifest": "text/xml",
    "xml": "text/xml",
    "png": "image/png",
    "svg": "image/svg+xml",
}

ct_lines = [
    '<?xml version="1.0" encoding="utf-8"?>',
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">',
]
for ext in sorted(exts):
    ctype = mime_map.get(ext, "application/octet-stream")
    ct_lines.append(f'  <Default Extension="{xmlutils.escape(ext)}" ContentType="{ctype}"/>')
ct_lines.append("</Types>")
content_types_xml = "\n".join(ct_lines) + "\n"

manifest_xml = f"""<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011" xmlns:d="http://schemas.microsoft.com/developer/vsx-schema-design/2011">
  <Metadata>
    <Identity Language="en-US" Id="{xmlutils.escape(name)}" Version="{xmlutils.escape(version)}" Publisher="{xmlutils.escape(publisher)}"/>
    <DisplayName>{xmlutils.escape(display_name)}</DisplayName>
    <Description xml:space="preserve">{xmlutils.escape(description)}</Description>
    <Categories>{xmlutils.escape(categories)}</Categories>
  </Metadata>
  <Installation>
    <InstallationTarget Id="Microsoft.VisualStudio.Code"/>
  </Installation>
  <Dependencies/>
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/>
  </Assets>
</PackageManifest>
"""

with zipfile.ZipFile(out_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
    zf.writestr("[Content_Types].xml", content_types_xml.encode("utf-8"))
    zf.writestr("extension.vsixmanifest", manifest_xml.encode("utf-8"))
    for full_path, arc_name in files:
        zf.write(full_path, arc_name)

print(f"Packaged {out_path} ({len(files)} extension files)")
PYEOF
