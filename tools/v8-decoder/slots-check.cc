// Exercise the actual inline SnapshotByteSource using the V8 GN release flags.
// Explicit checks also run with NDEBUG. Keep named entry points for disassembly.
#include "src/snapshot/snapshot-source-sink.h"

#include <cstdint>
#include <cstdio>
#include <cstring>

using v8::internal::Address;
using v8::internal::SnapshotByteSource;

extern "C" V8_NOINLINE void CopyAddress(SnapshotByteSource* src, Address* dst,
                                        int count) {
  src->CopySlots(dst, count);
}

#ifdef V8_COMPRESS_POINTERS
using v8::internal::Tagged_t;
extern "C" V8_NOINLINE void CopyTagged(SnapshotByteSource* src, Tagged_t* dst,
                                       int count) {
  src->CopySlots(dst, count);
}
#endif

namespace {
constexpr int kMaxSlots = 4097;
constexpr int kOffsets = 64;

template <typename Slot>
bool TestWidth(void (*copy)(SnapshotByteSource*, Slot*, int)) {
  alignas(64) uint8_t payload[kOffsets + kMaxSlots * sizeof(Slot)];
  alignas(64) Slot dest[kMaxSlots + 2];
  Slot canary;
  std::memset(&canary, 0xa5, sizeof(canary));
  uint32_t state = 0x73516a81u;
  unsigned total = 0;
  for (unsigned pattern = 0; pattern < 20; ++pattern) {
    for (size_t i = 0; i < sizeof(payload); ++i) {
      state ^= state << 13;
      state ^= state >> 17;
      state ^= state << 5;
      switch (pattern) {
        case 0: payload[i] = 0; break;
        case 1: payload[i] = 0xff; break;
        case 2: payload[i] = (i & 1) ? 0xaa : 0x55; break;
        case 3: payload[i] = static_cast<uint8_t>(i); break;
        default: payload[i] = static_cast<uint8_t>(state >> 24);
      }
    }
    for (int shift = 0; shift < kOffsets; ++shift) {
      auto check = [&](int count, bool split) {
        const size_t bytes = count * sizeof(Slot);
        const size_t end = shift + bytes;
        const int size = static_cast<int>(end) + (split ? 1 : 0);
        SnapshotByteSource src(reinterpret_cast<const char*>(payload), size);
        src.Advance(shift);
        std::memset(dest, 0xa5, bytes + 2 * sizeof(Slot));
        const int prefix = split ? count / 3 : count;
        copy(&src, dest + 1, prefix);
        if (src.position() != shift + prefix * sizeof(Slot) ||
            dest[0] != canary || dest[prefix + 1] != canary ||
            std::memcmp(dest + 1, payload + shift, prefix * sizeof(Slot))) {
          return false;
        }
        if (split) copy(&src, dest + 1 + prefix, count - prefix);
        if (src.position() != end || dest[0] != canary ||
            dest[count + 1] != canary ||
            std::memcmp(dest + 1, payload + shift, bytes)) {
          return false;
        }
        if (split && (!src.HasMore() || src.Get() != payload[end])) return false;
        return !src.HasMore() && src.position() == static_cast<size_t>(size);
      };
      // Every fixed raw count, the zero-length edge, and variable-length runs.
      constexpr int extra[] = {63, 64, 65, 127, 128, 129, 255, 256, 257,
                               511, 512, 513, 1024, 4095, 4096, kMaxSlots};
      for (int index = 0; index < 50; ++index) {
        const int count = index < 34 ? index : extra[index - 34];
        if (!check(count, false) || !check(count, true)) {
          std::fprintf(stderr,
                       "slot=%zu offset=%d count=%d pattern=%u failed\n",
                       sizeof(Slot), shift, count, pattern);
          return false;
        }
        total += 2;
      }
    }
  }
  std::printf("CopySlots width=%zu bytes, %u cases passed\n", sizeof(Slot),
              total);
  return true;
}
}  // namespace

int main() {
  if (!TestWidth(CopyAddress)) return 1;
#ifdef V8_COMPRESS_POINTERS
  if (!TestWidth(CopyTagged)) return 1;
#endif
  return 0;
}
