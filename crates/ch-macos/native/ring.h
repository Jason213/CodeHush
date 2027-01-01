// 单写单读的无锁环形缓冲：网络一侧写入，CoreAudio 的实时回调读出。

#ifndef CH_RING_H
#define CH_RING_H

#include <stdatomic.h>
#include <stdint.h>

// 槽数取 2 的幂，下标用位运算取模；逻辑容量是 1 秒，多出来的槽给“已写入、等回调丢弃”的旧样本周转。
#define CH_RING_SLOTS 65536u
#define CH_RING_CAPACITY 48000u

struct ChRing {
    int16_t *slots;
    // 累计写入和累计读走的样本数。只有写入方改 written，只有读出方改 consumed。
    _Atomic uint32_t written;
    _Atomic uint32_t consumed;
    // 写入方给出的读取下限：缓冲超过容量时，读出方下次从这里读起，更旧的样本作废。
    _Atomic uint32_t floor;
};

/// 分配并清零。失败返回 0。
int ch_ring_init(struct ChRing *ring);
void ch_ring_free(struct ChRing *ring);
/// 写入样本并返回写入的个数。超过容量时保留最新的样本、作废最旧的；读出方长时间不读导致槽位用尽时整批不写，返回 0。
uint32_t ch_ring_write(struct ChRing *ring, const int16_t *samples, uint32_t count);
/// 读出至多 count 个样本，返回实际读到的个数。不分配、不等锁，可以在实时线程里调用。
uint32_t ch_ring_read(struct ChRing *ring, int16_t *output, uint32_t count);
/// 待播的样本数，不超过容量。
uint32_t ch_ring_buffered(const struct ChRing *ring);
/// 丢掉全部待播的样本。由写入方调用，读出方在运行时也可以。
void ch_ring_clear(struct ChRing *ring);

#endif
