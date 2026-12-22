#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage:
  ./make_pi5_efi_img_macos.sh -e /path/to/app.efi [-f /path/to/rpi5-uefi-dir] [-o pi5-efi.img] [-s 256]

Options:
  -e   Path to AArch64 UEFI application (.efi) -> installed as /EFI/BOOT/BOOTAA64.EFI
  -f   Optional directory containing extracted rpi5-uefi firmware files (config.txt, RPI5_EFI.fd, etc.)
  -o   Output raw image path (default: pi5-efi.img)
  -s   Image size in MiB (default: 256)
EOF
  exit 1
}

EFI_SRC=""
FW_DIR=""
OUT_IMG="pi5-efi.img"
SIZE_MIB=256

while getopts ":e:f:o:s:h" opt; do
  case "$opt" in
	e) EFI_SRC="$OPTARG" ;;
	f) FW_DIR="$OPTARG" ;;
	o) OUT_IMG="$OPTARG" ;;
	s) SIZE_MIB="$OPTARG" ;;
	h|*) usage ;;
  esac
done

[[ -n "$EFI_SRC" && -f "$EFI_SRC" ]] || { echo "Error: valid -e <file.efi> is required." >&2; usage; }
[[ "$(uname -s)" == "Darwin" ]] || { echo "Error: this script targets macOS." >&2; exit 1; }

WORK_DIR="$(mktemp -d)"
DMG_PATH="$WORK_DIR/esp.dmg"
MOUNT_DIR="$WORK_DIR/mnt"
mkdir -p "$MOUNT_DIR"

cleanup() {
  set +e
  mount | grep -q " on $MOUNT_DIR " && hdiutil detach "$MOUNT_DIR" >/dev/null 2>&1
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

# 1. Create a FAT32 sparse disk image using macOS hdiutil
hdiutil create -size "${SIZE_MIB}m" -fs "MS-DOS FAT32" -volname "PI5EFI" -type SPARSE "$DMG_PATH" >/dev/null

# 2. Attach without Finder auto-open
ATTACH_OUT="$(hdiutil attach -nobrowse -mountpoint "$MOUNT_DIR" "${DMG_PATH}.sparseimage")"
DEV_NODE="$(echo "$ATTACH_OUT" | awk '/\/dev\/disk/ {print $1; exit}')"

# 3. Optional: copy Raspberry Pi 5 UEFI firmware files to root of FAT32 volume
if [[ -n "$FW_DIR" ]]; then
  [[ -d "$FW_DIR" ]] || { echo "Error: firmware directory '$FW_DIR' not found." >&2; exit 1; }
  ditto "$FW_DIR" "$MOUNT_DIR"
fi

# 4. Install default AArch64 UEFI boot binary
mkdir -p "$MOUNT_DIR/EFI/BOOT"
cp -f "$EFI_SRC" "$MOUNT_DIR/EFI/BOOT/BOOTAA64.EFI"

# 5. Detach cleanly before converting to a flat raw image
hdiutil detach "$DEV_NODE" >/dev/null
DEV_NODE=""

hdiutil convert "${DMG_PATH}.sparseimage" -format UDTO -o "$WORK_DIR/raw" >/dev/null
mv "$WORK_DIR/raw.cdr" "$OUT_IMG"

# 6. Optional: wrap in a GPT partition table with an EFI System Partition if sgdisk is installed
if command -v sgdisk >/dev/null 2>&1; then
  GPT_IMG="$WORK_DIR/gpt.img"
  truncate -s "$((SIZE_MIB + 2))m" "$GPT_IMG"
  sgdisk -Z "$GPT_IMG" >/dev/null
  sgdisk -n 1:2048:0 -t 1:EF00 -c 1:"EFI System" "$GPT_IMG" >/dev/null
  dd if="$OUT_IMG" of="$GPT_IMG" bs=1m seek=1 conv=notrunc 2>/dev/null
  mv "$GPT_IMG" "$OUT_IMG"
fi

echo "Created $OUT_IMG with /EFI/BOOT/BOOTAA64.EFI"
