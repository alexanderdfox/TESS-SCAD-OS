#!/usr/bin/env bash
set -euo pipefail

TARGET="x86_64-unknown-uefi"
PROFILE="release"
EFI_BIN="target/${TARGET}/${PROFILE}/tess-os-uefi.efi"

WORK_DIR="target/iso-x64"
ISO_ROOT="${WORK_DIR}/iso_root"
ESP_IMG="${WORK_DIR}/efiboot.img"
ISO_OUT="target/tess-os-x64.iso"
IMG_OUT="target/tess-os-x64.img"

PAYLOAD_EFI="${SHELL_EFI:-$EFI_BIN}"

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "This script requires macOS." >&2
    exit 1
fi

for tool in cargo xorriso mformat mmd mcopy; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "Missing required tool: $tool (install with: brew install xorriso mtools)" >&2
        exit 1
    fi
done

# 1. Build x64 UEFI binary (unless testing an external UEFI shell)
if [[ -z "${SHELL_EFI:-}" ]]; then
    cargo build --target "$TARGET" --"$PROFILE"
fi

if [[ ! -f "$PAYLOAD_EFI" ]]; then
    echo "EFI binary not found at: $PAYLOAD_EFI" >&2
    exit 1
fi

# 2. Build a 64 MiB FAT32 EFI System Partition image in user space
rm -rf "$WORK_DIR"
mkdir -p "${ISO_ROOT}/EFI/BOOT" "$(dirname "$ISO_OUT")"

dd if=/dev/zero of="$ESP_IMG" bs=1m count=64 2>/dev/null || dd if=/dev/zero of="$ESP_IMG" bs=1048576 count=64 2>/dev/null
mformat -i "$ESP_IMG" -F ::
mmd -i "$ESP_IMG" ::/EFI ::/EFI/BOOT
mcopy -i "$ESP_IMG" "$PAYLOAD_EFI" ::/EFI/BOOT/BOOTX64.EFI

# Stage efiboot.img and a visible copy of BOOTX64.EFI in the ISO tree
cp "$ESP_IMG" "${ISO_ROOT}/efiboot.img"
cp "$PAYLOAD_EFI" "${ISO_ROOT}/EFI/BOOT/BOOTX64.EFI"
cp "$ESP_IMG" "$IMG_OUT"

# 3. Package UEFI-bootable ISO with explicit El Torito EFI no-emulation entry
if xorriso -as mkisofs \
    -R -J \
    -V "TESS_OS_X64" \
    -eltorito-platform efi \
    -b efiboot.img \
    -no-emul-boot \
    -o "$ISO_OUT" \
    "$ISO_ROOT" 2>/dev/null; then
    :
else
    xorriso -as mkisofs \
        -R -J \
        -V "TESS_OS_X64" \
        -e efiboot.img \
        -no-emul-boot \
        -o "$ISO_OUT" \
        "$ISO_ROOT"
fi

echo "Built ESP/disk image: $IMG_OUT"
echo "Built ISO:            $ISO_OUT"
xorriso -indev "$ISO_OUT" -report_el_torito plain
