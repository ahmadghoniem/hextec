#!/bin/bash
# Builds hextec's hex.exe for Windows x64 on Debian 13 (docs/hextec.md).
# Usage: scripts/build-hextec-windows.sh [version]
# Tools and caches go to $HEXTEC_TOOLS (default ~/hextec-tools).
set -euo pipefail
cd "$(dirname "$0")/.."
tools=${HEXTEC_TOOLS:-$HOME/hextec-tools}
sdk=$tools/vulkan
mkdir -p "$tools/bin" "$sdk/Include" "$sdk/Lib" "$sdk/cmake"

sudo apt-get install -y -qq clang lld llvm cmake ninja-build glslc spirv-headers libvulkan-dev >/dev/null
rustup target add x86_64-pc-windows-msvc
command -v cargo-xwin >/dev/null || cargo install cargo-xwin --locked

llvm=$(ls -d /usr/lib/llvm-*/bin | sort -V | tail -1)
for tool in clang-cl lld-link llvm-lib llvm-rc llvm-mt; do
  ln -sf "$llvm/$tool" "$tools/bin/$tool"
done

# A stand-in for the Windows Vulkan SDK: headers, and an import library made
# from the names the Linux loader exports. The DLL comes with the GPU driver.
cp -r /usr/include/vulkan /usr/include/vk_video /usr/include/spirv "$sdk/Include/"
{
  printf 'LIBRARY vulkan-1.dll\nEXPORTS\n'
  nm -D --defined-only /usr/lib/x86_64-linux-gnu/libvulkan.so.1 |
    awk '$3 ~ /^vk/ {sub(/@.*/, "", $3); print "  " $3}' | sort -u
} >"$sdk/vulkan-1.def"
"$llvm/llvm-dlltool" -m i386:x86-64 -d "$sdk/vulkan-1.def" -l "$sdk/Lib/vulkan-1.lib"
cat >"$sdk/cmake/SPIRV-HeadersConfig.cmake" <<EOF
if(NOT TARGET SPIRV-Headers::SPIRV-Headers)
  add_library(SPIRV-Headers::SPIRV-Headers INTERFACE IMPORTED)
  set_target_properties(SPIRV-Headers::SPIRV-Headers PROPERTIES
    INTERFACE_INCLUDE_DIRECTORIES "$sdk/Include")
endif()
EOF

export PATH="$tools/bin:$PATH" VULKAN_SDK="$sdk" XWIN_ACCEPT_LICENSE=1
# clang-cl reads CL. libwebp's SSE4.1 files don't ask for it themselves.
export CL=-msse4.1
export HEX_VERSION=${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)-hextec}
export TRANSCRIBE_CMAKE_ARGS="-DGGML_NATIVE=OFF -DVulkan_LIBRARY=$sdk/Lib/vulkan-1.lib -DVulkan_INCLUDE_DIR=$sdk/Include -DVulkan_GLSLC_EXECUTABLE=$(command -v glslc) -DSPIRV-Headers_DIR=$sdk/cmake"
cargo xwin build --locked --release --target x86_64-pc-windows-msvc --bin hex
ls -l target/x86_64-pc-windows-msvc/release/hex.exe
