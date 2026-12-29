#if defined(V8_TARGET_ARCH_X64) && !defined(V8_COMPRESS_POINTERS) && !defined(V8_ENABLE_SANDBOX) && !defined(V8_ENABLE_DIRECT_HANDLE)
  if constexpr (std::is_same_v<IsolateT, Isolate>) {
    if (source_.position() == 0 && attached_objects_.size() == 2 &&
        back_refs_.empty() && !v8_flags.trace_deserialization &&
        !deserializing_user_code() && !v8_flags.shared_string_table &&
        !isolate()->serializer_enabled() &&
        !isolate()->heap()->read_only_space()->writable() &&
        isolate()->heap()->deserialization_complete()) {
#include "PLAN_DATA"
      // The compact plans currently span two contiguous read-only pages.
      // Reject a new shape at compile time. Derive bounds from every operand.
      static constexpr uint32_t kFirstROPage = kReadOnlyCells[0].page;
      struct PageLimits {
        uint32_t lower[2];
        uint32_t upper[2];
        bool valid;
      };
      static constexpr PageLimits kPageLimits = [] {
        PageLimits result{{UINT32_MAX, UINT32_MAX}, {0, 0}, true};
        for (const auto& cell : kReadOnlyCells) {
          uint32_t i = cell.page - kFirstROPage;
          if (i >= 2 || cell.offset % kTaggedSize != 0) {
            result.valid = false;
            break;
          }
          if (cell.offset < result.lower[i]) result.lower[i] = cell.offset;
          if (cell.offset > result.upper[i]) result.upper[i] = cell.offset;
        }
        return result;
      }();
      static_assert(kPageLimits.valid && kPageLimits.lower[0] != UINT32_MAX &&
                    kPageLimits.lower[1] != UINT32_MAX);
      static_assert(!COMPRESS_POINTERS_IN_MULTIPLE_CAGES_BOOL);
      auto* ro = isolate()->heap()->read_only_space();
      Address live_bases[2];
      auto validate_pages = [&] {
        const auto& pages = ro->pages();
        if (pages.size() < static_cast<size_t>(kFirstROPage) + 2) return false;
        for (size_t i = 0; i < 2; ++i) {
          auto* page = pages[kFirstROPage + i];
          if (page == nullptr) return false;
          Address base = page->ChunkAddress();
          if (base > page->area_start() || page->area_start() >= page->area_end() ||
              kPageLimits.lower[i] < page->area_start() - base ||
              kPageLimits.upper[i] >= page->area_end() - base) {
            return false;
          }
          live_bases[i] = base;
        }
        return true;
      };
      // Cache only the address of a fully checked, immutable section of
      // the main executable. Never cache dynamic or caller-owned buffers.
      auto matches = [&] {
        if (source_.length() != sizeof(kMatch)) return false;
        const uint8_t* data = source_.data();
        static constinit std::atomic<const uint8_t*> immutable{nullptr};
        if (immutable.load(std::memory_order_acquire) == data) return true;
        if (memcmp(data, kMatch, sizeof(kMatch)) != 0) return false;
        const auto* headers = reinterpret_cast<const Elf64_Phdr*>(getauxval(AT_PHDR));
        const size_t count = getauxval(AT_PHNUM);
        if (!headers || count > 1024 || getauxval(AT_PHENT) != sizeof(Elf64_Phdr)) {
          return true;
        }
        for (size_t i = 0; i < count; ++i) {
          if (headers[i].p_type != PT_PHDR) continue;
          const uintptr_t bias = reinterpret_cast<uintptr_t>(headers) - headers[i].p_vaddr;
          for (size_t j = 0; j < count; ++j) {
            const auto& seg = headers[j];
            if (seg.p_type != PT_LOAD || seg.p_flags != PF_R ||
                seg.p_filesz < sizeof(kMatch)) continue;
            const uintptr_t offset = reinterpret_cast<uintptr_t>(data) - (bias + seg.p_vaddr);
            if (offset <= seg.p_filesz - sizeof(kMatch)) {
              immutable.store(data, std::memory_order_release);
              break;
            }
          }
          break;
        }
        return true;
      };
      if (matches() && validate_pages()) {
        // Rebuild every potentially movable reference from this isolate.
        static_assert(kTaggedSize == 8);
        // The verified plan consumes every backreference and contains
        // no following embedder fields. Keep only the indirect handles
        // already rooted in the active handle scope. No resizable vector.
        struct Slots {
          std::unique_ptr<Address*[]> cells{new Address*[kRefCount]};
          Handle<HeapObject> operator[](int id) const {
            return Handle<HeapObject>(cells[id]);
          }
        } refs;
        js_dispatch_entries_.reserve(kDispatchCount);
        auto* slots = refs.cells.get();
        auto* cursor = slots + kObjectCount;
        for (auto id : kRoots) {
          *cursor++ = Cast<HeapObject>(isolate()->root_handle(static_cast<RootIndex>(id))).location();
        }
        auto* startup = isolate()->startup_object_cache();
        for (auto id : kStartup) {
          *cursor++ = FullObjectSlot(&startup->at(id)).location();
        }
        auto* shared = isolate()->shared_heap_object_cache();
        for (auto id : kShared) {
          *cursor++ = FullObjectSlot(&shared->at(id)).location();
        }
        for (auto id : kAttached) {
          *cursor++ = indirect_handle(attached_objects_[id], isolate()).location();
        }
        CHECK_EQ(cursor, slots + kRefCount);
        // Share only raw bits, immutable root bits, and sealed read-only page
        // references. No prior isolate or page pointer is ever dereferenced.
        static constexpr size_t kRawCount = sizeof(kRaw) / sizeof(Address);
        static constexpr size_t kConstantCount =
            sizeof(kConstants) / sizeof(kConstants[0]);
        static_assert(kRawCount + kConstantCount +
                          sizeof(kReadOnlyCells) / sizeof(kReadOnlyCells[0]) ==
                      kLiteralCount);
        Address live_roots[kConstantCount];
        for (size_t i = 0; i < kConstantCount; ++i) {
          RootIndex root = static_cast<RootIndex>(kConstants[i]);
          CHECK(RootsTable::IsReadOnly(root));
          live_roots[i] = isolate()->root(root).ptr();
        }
        auto populate = [&](Address* values) {
          memcpy(values, kRaw, sizeof(kRaw));
          memcpy(values + kRawCount, live_roots, sizeof(live_roots));
          auto* next = values + kRawCount + kConstantCount;
          for (const auto& cell : kReadOnlyCells) {
            auto address = ro->pages()[cell.page]->OffsetToAddress(cell.offset);
            *next++ = HeapObject::FromAddress(address).ptr();
          }
          CHECK_EQ(next, values + kLiteralCount);
        };

        // Exactly one writer. No wait, retry, eviction or mutation after
        // publication. A contender or a nonmatching isolate uses local storage.
        struct alignas(64) LiteralPool {
          Address bases[2];
          alignas(64) Address values[kLiteralCount];
        };
        static_assert(std::atomic<unsigned>::is_always_lock_free);
        alignas(64) static constinit std::atomic<unsigned> pool_state{0};
        static constinit LiteralPool pool{};
        std::unique_ptr<Address[]> local_values;
        const Address* literals;
        unsigned state = pool_state.load(std::memory_order_acquire);
        if (state == 2 &&
            memcmp(pool.bases, live_bases, sizeof(live_bases)) == 0 &&
            memcmp(pool.values + kRawCount, live_roots, sizeof(live_roots)) == 0) {
          literals = pool.values;
#ifdef DEBUG
          local_values.reset(new Address[kLiteralCount]);
          populate(local_values.get());
          CHECK_EQ(memcmp(literals, local_values.get(), sizeof(pool.values)), 0);
#endif
        } else if (state == 0 && pool_state.compare_exchange_strong(
                                    state, 1u, std::memory_order_relaxed)) {
          memcpy(pool.bases, live_bases, sizeof(live_bases));
          populate(pool.values);
          pool_state.store(2, std::memory_order_release);
          literals = pool.values;
        } else {
          local_values.reset(new Address[kLiteralCount]);
          populate(local_values.get());
          literals = local_values.get();
        }

        struct RestoreFrame {
          int host;
          int offset;
          int size;
          int map;
          SnapshotSpace space;
        };
        RestoreFrame frames[kDepth + 1];
        RestoreFrame* top = frames;
        const uint16_t* ip = kPlan;
        int next_object = 0;
        for (;;) {
          unsigned instruction = *ip++;
          unsigned action = instruction >> 12;
          int operand = instruction & 4095;
          switch (action) {
            case 0:
              CHECK_EQ(top, frames);
              CHECK_EQ(next_object, kObjectCount);
              CHECK_EQ(js_dispatch_entries_.size(), kDispatchCount);
              source_.set_position(kFinalPosition);
              CHECK_EQ(source_.Peek(), kSynchronize);
              CHECK_EQ(num_unresolved_forward_refs_, 0);
              CHECK(unresolved_forward_refs_.empty());
              return refs[kResult];
            case 1: {
              int count = operand != 0 ? operand : *ip++;
              auto obj = refs[top->host];
              int offset = top->offset;
              for (int j = 0; j < count; j++) {
                unsigned id = ip[j];
                if (id < 32768) {
                  SlotAccessorForHeapObject::ForSlotIndex(obj, offset+j).Write(
                      *refs[id], HeapObjectReferenceType::STRONG, 0, UPDATE_WRITE_BARRIER);
                } else {
                  base::Relaxed_Store(reinterpret_cast<base::AtomicWord*>(
                      obj->RawField((offset+j)*kTaggedSize).location()), literals[id-32768]);
                }
              }
              ip += count;
              top->offset += count;
              break;
            }
            case 2:
            case 4: {
              int size = operand != 0 ? operand : *ip++;
              int map_index = *ip++;
              auto map = Cast<Map>(refs[map_index]);
              auto alloc = action == 2 ? AllocationType::kOld : AllocationType::kTrusted;
              Tagged<HeapObject> raw = Allocate(alloc, size*kTaggedSize,
                  HeapObject::RequiredAlignment(kNotInSharedSpace, *map));
              raw->set_map_after_allocation(isolate_, *map);
              MemsetTagged(raw->RawField(kTaggedSize), Smi::uninitialized_deserialization_value(), size-1);
              auto type = raw->map()->instance_type();
              if (InstanceTypeChecker::IsSharedFunctionInfo(type)) {
                Cast<SharedFunctionInfo>(raw)->set_age(0);
              } else if (type == EPHEMERON_HASH_TABLE_TYPE) {
                auto table = Cast<EphemeronHashTable>(raw);
                MemsetTagged(raw->RawField(table->kElementsStartOffset),
                           ReadOnlyRoots(isolate()).undefined_value(),
                           size - table->kElementsStartOffset/kTaggedSize);
              }
              *++top = {next_object, 1, size, map_index,
                        action == 2 ? SnapshotSpace::kOld : SnapshotSpace::kTrusted};
              slots[next_object++] = handle(raw, isolate()).location();
              break;
            }
            case 3: {
              int size = operand != 0 ? operand : *ip++;
              InstanceType type = static_cast<InstanceType>(*ip++);
              Tagged<HeapObject> raw = Allocate(AllocationType::kOld, size*kTaggedSize, kTaggedAligned);
              raw->set_map_after_allocation(isolate_, UncheckedCast<Map>(raw));
              MemsetTagged(raw->RawField(kTaggedSize), Smi::uninitialized_deserialization_value(), size-1);
              *++top = {next_object, 1, size, next_object, SnapshotSpace::kOld};
              slots[next_object++] = handle(raw, isolate()).location();
              UncheckedCast<Map>(raw)->set_instance_type(type);
              break;
            }
            case 6:
            case 7:
            case 8: {
              auto slot = SlotAccessorForHeapObject::ForSlotIndex(refs[top->host], top->offset);
              source_.set_position((operand << 16) | *ip++);
              if (action == 7) {
                top->offset += ReadAllocateJSDispatchEntry(kAllocateJSDispatchEntry, slot);
              } else if (action == 8) {
                top->offset += ReadJSDispatchEntry(kJSDispatchEntry, slot);
              } else {
                top->offset += ReadSingleBytecodeData(source_.Get(), slot);
              }
              break;
            }
            case 9:
              SlotAccessorForHeapObject::ForSlotIndex(refs[top->host], top->offset++).Write(
                  *refs[*ip++], HeapObjectReferenceType::WEAK, 0, UPDATE_WRITE_BARRIER);
              break;
            case 10:
              next_reference_is_weak_ = true;
              ReadRegisterPendingForwardRef(kRegisterPendingForwardRef,
                  SlotAccessorForHeapObject::ForSlotIndex(refs[top->host], top->offset++));
              break;
            default: UNREACHABLE();
          }
          if (top->offset == top->size) {
            PostProcessNewObject(Cast<Map>(refs[top->map]), refs[top->host], top->space);
            --top;
          }
        }
      }
    }
  }
#endif
