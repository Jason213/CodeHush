#include "ring.h"

#include <stdlib.h>

#define CH_RING_MASK (CH_RING_SLOTS - 1u)

int ch_ring_init(struct ChRing *ring) {
    ring->slots = calloc(CH_RING_SLOTS, sizeof(int16_t));
    atomic_store(&ring->written, 0);
    atomic_store(&ring->consumed, 0);
    atomic_store(&ring->floor, 0);
    return ring->slots != NULL;
}

void ch_ring_free(struct ChRing *ring) {
    free(ring->slots);
    ring->slots = NULL;
}

uint32_t ch_ring_write(struct ChRing *ring, const int16_t *samples, uint32_t count) {
    uint32_t accepted = count;
    // 一次写入就超过容量：只有最新的一段留得下。
    if (count > CH_RING_CAPACITY) {
        samples += count - CH_RING_CAPACITY;
        count = CH_RING_CAPACITY;
    }
    uint32_t written = atomic_load_explicit(&ring->written, memory_order_relaxed);
    uint32_t occupied = written - atomic_load_explicit(&ring->consumed, memory_order_acquire);
    // 这里看到的读位置不会比实际的新，所以只要不超过槽数，就不会盖住读出方还可能读到的样本。
    if (count > CH_RING_SLOTS - occupied) {
        return 0;
    }
    for (uint32_t index = 0; index < count; index++) {
        ring->slots[(written + index) & CH_RING_MASK] = samples[index];
    }
    written += count;
    atomic_store_explicit(&ring->written, written, memory_order_release);
    if (occupied + count > CH_RING_CAPACITY) {
        // 写入总数只增不减，这个下限也只会前进。
        atomic_store_explicit(&ring->floor, written - CH_RING_CAPACITY, memory_order_release);
    }
    return accepted;
}

// 读位置与下限里较新的一个。两者都是会回绕的累计数，用有符号差比较。
static uint32_t ch_ring_start(const struct ChRing *ring) {
    uint32_t consumed = atomic_load_explicit(&ring->consumed, memory_order_acquire);
    uint32_t floor = atomic_load_explicit(&ring->floor, memory_order_acquire);
    return (int32_t)(floor - consumed) > 0 ? floor : consumed;
}

uint32_t ch_ring_read(struct ChRing *ring, int16_t *output, uint32_t count) {
    uint32_t start = ch_ring_start(ring);
    uint32_t available = atomic_load_explicit(&ring->written, memory_order_acquire) - start;
    uint32_t taken = count < available ? count : available;
    for (uint32_t index = 0; index < taken; index++) {
        output[index] = ring->slots[(start + index) & CH_RING_MASK];
    }
    atomic_store_explicit(&ring->consumed, start + taken, memory_order_release);
    return taken;
}

uint32_t ch_ring_buffered(const struct ChRing *ring) {
    return atomic_load_explicit(&ring->written, memory_order_acquire) - ch_ring_start(ring);
}

void ch_ring_clear(struct ChRing *ring) {
    // 只动写入方自己的下限：读出方下一次从这里读起，之前的样本作废。
    atomic_store_explicit(&ring->floor,
                          atomic_load_explicit(&ring->written, memory_order_relaxed),
                          memory_order_release);
}

// 以下两个函数只给 Rust 的单元测试用：在堆上建一个环，不需要音频设备。
struct ChRing *ch_ring_new(void) {
    struct ChRing *ring = calloc(1, sizeof(*ring));
    if (ring != NULL && !ch_ring_init(ring)) {
        free(ring);
        ring = NULL;
    }
    return ring;
}

void ch_ring_delete(struct ChRing *ring) {
    if (ring != NULL) {
        ch_ring_free(ring);
        free(ring);
    }
}
