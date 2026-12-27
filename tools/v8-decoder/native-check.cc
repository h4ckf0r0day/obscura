// Standalone check of the actual inline V8 decoder with the GN release defines.
// Keep all assertions active when the engine builds with NDEBUG.
#include "src/snapshot/snapshot-source-sink.h"

#include <cstdint>
#include <cstdio>

namespace {
using v8::internal::SnapshotByteSource;

bool Check(uint32_t word, int start) {
  alignas(8) uint8_t raw[12] = {};
  for (int i = 0; i < 4; ++i) {
    raw[start + i] = static_cast<uint8_t>(word >> (8 * i));
  }
  SnapshotByteSource source(reinterpret_cast<const char*>(raw), start + 4);
  source.Advance(start);
  const uint32_t actual = source.GetUint30();
  const unsigned width = 1 + (word & 3);
  const uint32_t expected = (word >> 2) & ((1u << (8 * width - 2)) - 1);
  if (actual != expected || source.position() != start + width) return false;
  if (width == 4) return !source.HasMore();
  return source.HasMore() && source.Get() == raw[start + width];
}
}  // namespace

int main() {
  unsigned total = 0;
  for (int start = 0; start < 8; ++start) {
    for (uint32_t low = 0; low < 65536; ++low) {
      // Exercise every one- and two-byte payload. Vary bytes beyond the
      // meaningful payload, including a high sign bit and arbitrary padding.
      const uint32_t high[] = {0, 0xffff0000u, 0x80000000u,
                               (low * 2654435761u) & 0xffff0000u};
      for (uint32_t upper : high) {
        if (!Check(upper | low, start)) {
          std::fprintf(stderr, "Mismatch at offset %d for %08x\n", start,
                       upper | low);
          return 1;
        }
        ++total;
      }
    }
  }
  std::printf("GetUint30 native cases passed %u\n", total);
}
