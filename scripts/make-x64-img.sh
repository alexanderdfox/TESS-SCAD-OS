#!/usr/bin/env bash
set -euo pipefail

TARGET="x86_64-unknown-uefi"
PROFILE="release"
EFI_BIN="target/${TARGET}/${PROFILE}/tess-os-uefi.efi"

IMG_OUT="target/tess-os-x64.img"
DMG_BASE="target/tess-os-x64-tmp"
RAW_BASE="/tmp/tess-os-x64-raw"
MNT_DIR="/tmp/tess-esp"

# Optional: pass SHELL_EFI=/path/to/Shell.efi to stage a UEFI Shell instead of BOOTX64.EFI
PAYLOAD_EFI="${SHELL_EFI:-$EFI_BIN}"

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "This script requires macOS (hdiutil)." >&2
    exit 1
fi

for tool in cargo hdiutil diskutil; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "Missing required tool: $tool" >&2
        exit 1
    fi
done

# 1. Build x64 UEFI binary unless testing an external shell
if [[ -z "${SHELL_EFI:-}" ]]; then
    cargo build --target "$TARGET" --"$PROFILE"
fi

if [[ ! -f "$PAYLOAD_EFI" ]]; then
    echo "EFI binary not found at: $PAYLOAD_EFI" >&2
    exit 1
fi

cleanup() {
    set +e
    if mount | grep -q " on ${MNT_DIR} "; then
        umount "$MNT_DIR" >/dev/null 2>&1
    fi
    if [[ -n "${DISK_DEV:-}" ]]; then
        hdiutil detach "$DISK_DEV" >/dev/null 2>&1
    fi
    rm -f "${DMG_BASE}.dmg" "${RAW_BASE}.cdr"
}
trap cleanup EXIT

# 2. Create a 64 MiB GPT + FAT32 disk image with macOS
rm -f "$IMG_OUT" "${DMG_BASE}.dmg" "${RAW_BASE}.cdr"
mkdir -p "$(dirname "$IMG_OUT")" "$MNT_DIR"

hdiutil create \
    -size 64m \
    -fs "MS-DOS FAT32" \
    -layout GPTSPUD \
    -volname "TESS_ESP" \
    -o "$DMG_BASE" >/dev/null

# Convert UDIF (.dmg) to flat raw image (.cdr -> .img)
hdiutil convert "${DMG_BASE}.dmg" -format UDTO -o "$RAW_BASE" >/dev/null
mv "${RAW_BASE}.cdr" "$IMG_OUT"

# 3. Attach without auto-mounting, mount the FAT32 slice, and copy BOOTX64.EFI
ATTACH_OUT="$(hdiutil attach -nomount "$IMG_OUT")"
DISK_DEV="$(echo "$ATTACH_OUT" | awk 'NR==1 {print $1}')"
PART_DEV="$(echo "$ATTACH_OUT" | awk '/DOS_FAT_32|FAT32|Microsoft Basic Data|EFI/ {print $1; exit}')"

if [[ -z "$PART_DEV" ]]; then
    # Fallback to slice 2 (GPTSPUD typically puts FAT32 on diskNs2)
    PART_DEV="${DISK_DEV}s2"
fi

mount -t msdos "$PART_DEV" "$MNT_DIR"
mkdir -p "${MNT_DIR}/EFI/BOOT"
cp "$PAYLOAD_EFI" "${MNT_DIR}/EFI/BOOT/BOOTX64.EFI"

umount "$MNT_DIR"
hdiutil detach "$DISK_DEV" >/dev/null
DISK_DEV=""

echo "Built macOS GPT image: $IMG_OUT"
echo "Staged EFI binary: $PAYLOAD_EFI -> /EFI/BOOT/BOOTX64.EFI"
